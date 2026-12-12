//! Native Web Storage (`Storage`, `window.localStorage`, `window.sessionStorage`).
//!
//! `localStorage` is partitioned by the document's tuple origin (`http(s)`) in
//! a process-wide store, so navigating between pages on the same origin keeps
//! keys while other origins stay isolated. An interactive session persists that
//! store in the identity's profile (`local_storage.json`), matching the cookie
//! jar's atomic 0600 save and automated-run isolation. Opaque origins (such as
//! `about:blank`) and `sessionStorage` stay in memory per runtime.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError, RwLock};

use url::Url;

use super::node_create::v8_str;
use super::registry::NodeRegistry;

type OriginMap = BTreeMap<String, BTreeMap<String, String>>;

/// Per-origin Web Storage quota (5 MiB of UTF-8 key + value bytes).
pub(crate) const MAX_ORIGIN_STORAGE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StorageError {
    QuotaExceeded,
}

fn origin_byte_len(map: &BTreeMap<String, String>) -> usize {
    map.iter().map(|(k, v)| k.len() + v.len()).sum()
}

fn check_quota(
    map: &BTreeMap<String, String>,
    key: &str,
    value: &str,
    quota: usize,
) -> Result<(), StorageError> {
    let current = origin_byte_len(map);
    let old_entry = map.get(key).map_or(0, |old| key.len() + old.len());
    let new_entry = key.len().saturating_add(value.len());
    let projected = current.saturating_sub(old_entry).saturating_add(new_entry);
    if projected > quota {
        Err(StorageError::QuotaExceeded)
    } else {
        Ok(())
    }
}

struct PersistState {
    path: Option<PathBuf>,
    dirty_gen: u64,
    saved_gen: u64,
    #[cfg(test)]
    write_count: u64,
    shutdown: bool,
}

pub(crate) struct StorageStore {
    origins: Arc<RwLock<OriginMap>>,
    max_origin_bytes: usize,
    persist: Arc<(Mutex<PersistState>, Condvar)>,
    has_persist: AtomicBool,
    writer_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl StorageStore {
    pub(crate) fn new() -> Self {
        Self::with_quota(MAX_ORIGIN_STORAGE_BYTES)
    }

    pub(crate) fn with_quota(max_origin_bytes: usize) -> Self {
        Self {
            origins: Arc::new(RwLock::new(BTreeMap::new())),
            max_origin_bytes,
            persist: Arc::new((
                Mutex::new(PersistState {
                    path: None,
                    dirty_gen: 0,
                    saved_gen: 0,
                    #[cfg(test)]
                    write_count: 0,
                    shutdown: false,
                }),
                Condvar::new(),
            )),
            has_persist: AtomicBool::new(false),
            writer_thread: Mutex::new(None),
        }
    }

    /// Loads previously saved origins from `path` (if present) and spawns a
    /// coalescing background writer that persists later mutations outside the
    /// write lock. Only the first call takes effect.
    pub(crate) fn persist_to(&self, path: PathBuf) {
        if self.has_persist.swap(true, Ordering::AcqRel) {
            return;
        }
        match load_file(&path) {
            Ok(Some(saved)) => {
                *self.origins.write().unwrap_or_else(PoisonError::into_inner) = saved;
            }
            Ok(None) => {}
            Err(error) => log::warn!(
                "Aurora: localStorage in {} could not be loaded, starting empty: {error}",
                path.display()
            ),
        }
        {
            let mut state = self.persist.0.lock().unwrap_or_else(PoisonError::into_inner);
            state.path = Some(path.clone());
        }
        let origins = Arc::clone(&self.origins);
        let persist = Arc::clone(&self.persist);
        let handle = std::thread::Builder::new()
            .name("aurora-storage-writer".to_string())
            .spawn(move || {
                loop {
                    let target_gen = {
                        let mut state = persist.0.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            if state.dirty_gen > state.saved_gen {
                                break state.dirty_gen;
                            }
                            if state.shutdown {
                                return;
                            }
                            state = persist.1.wait(state).unwrap_or_else(PoisonError::into_inner);
                        }
                    };
                    let snapshot = origins
                        .read()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    if let Err(error) = save_file(&snapshot, &path) {
                        log::warn!(
                            "Aurora: localStorage could not be saved to {}: {error}",
                            path.display()
                        );
                    }
                    let mut state = persist.0.lock().unwrap_or_else(PoisonError::into_inner);
                    state.saved_gen = state.saved_gen.max(target_gen);
                    #[cfg(test)]
                    {
                        state.write_count = state.write_count.saturating_add(1);
                    }
                    persist.1.notify_all();
                }
            })
            .ok();
        *self
            .writer_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = handle;
    }

    fn schedule_save(&self) {
        if !self.has_persist.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.persist.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.dirty_gen = state.dirty_gen.saturating_add(1);
        self.persist.1.notify_all();
    }

    /// Wait until all mutations queued before this call have been written out.
    pub(crate) fn flush(&self) {
        if !self.has_persist.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.persist.0.lock().unwrap_or_else(PoisonError::into_inner);
        let target = state.dirty_gen;
        while state.saved_gen < target && state.path.is_some() {
            state = self
                .persist
                .1
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    #[cfg(test)]
    fn disk_write_count(&self) -> u64 {
        self.persist
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_count
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn get_item_pub(&self, origin: &str, key: &str) -> Option<String> {
        self.get_item(origin, key)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_item_pub(
        &self,
        origin: &str,
        key: String,
        value: String,
    ) -> Result<(), StorageError> {
        self.set_item(origin, key, value)
    }

    fn get_item(&self, origin: &str, key: &str) -> Option<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins.get(origin).and_then(|map| map.get(key)).cloned()
    }

    fn set_item(&self, origin: &str, key: String, value: String) -> Result<(), StorageError> {
        let changed = {
            let mut origins = self.origins.write().unwrap_or_else(PoisonError::into_inner);
            let map = origins.entry(origin.to_owned()).or_default();
            if map.get(&key).is_some_and(|existing| existing == &value) {
                false
            } else {
                check_quota(map, &key, &value, self.max_origin_bytes)?;
                map.insert(key, value);
                true
            }
        };
        if changed {
            self.schedule_save();
        }
        Ok(())
    }

    fn remove_item(&self, origin: &str, key: &str) {
        let changed = {
            let mut origins = self.origins.write().unwrap_or_else(PoisonError::into_inner);
            let Some(map) = origins.get_mut(origin) else {
                return;
            };
            if map.remove(key).is_none() {
                return;
            }
            if map.is_empty() {
                origins.remove(origin);
            }
            true
        };
        if changed {
            self.schedule_save();
        }
    }

    fn clear(&self, origin: &str) {
        let changed = {
            let mut origins = self.origins.write().unwrap_or_else(PoisonError::into_inner);
            origins.remove(origin).is_some()
        };
        if changed {
            self.schedule_save();
        }
    }

    fn key(&self, origin: &str, index: usize) -> Option<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins
            .get(origin)
            .and_then(|map| map.keys().nth(index))
            .cloned()
    }

    fn keys(&self, origin: &str) -> Vec<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins
            .get(origin)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn len(&self, origin: &str) -> usize {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins.get(origin).map_or(0, BTreeMap::len)
    }
}

impl Drop for StorageStore {
    fn drop(&mut self) {
        let handle = self
            .writer_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = handle {
            {
                let mut state = self.persist.0.lock().unwrap_or_else(PoisonError::into_inner);
                state.shutdown = true;
                self.persist.1.notify_all();
            }
            let _ = handle.join();
        }
    }
}

pub(crate) static LOCAL_STORAGE: LazyLock<Arc<StorageStore>> =
    LazyLock::new(|| Arc::new(StorageStore::new()));

/// Persists `localStorage` in `did`'s profile across runs, except during
/// recorded, replayed, headless, or screenshot runs.
#[allow(dead_code)]
pub(crate) fn persist_for_identity(did: &str) {
    if crate::fetch::cookies::is_automated_run() {
        return;
    }
    if let Some(path) = crate::fetch::cookies::profile_file(did, "local_storage.json") {
        log::info!("Aurora: localStorage persists in {}", path.display());
        LOCAL_STORAGE.persist_to(path);
    }
}

/// Flush any pending coalesced `localStorage` writes before profile shutdown.
#[allow(dead_code)]
pub(crate) fn flush_local_storage() {
    LOCAL_STORAGE.flush();
}

fn origin_key(url: &Url) -> Option<String> {
    if matches!(url.scheme(), "http" | "https") && url.origin().is_tuple() {
        Some(url.origin().ascii_serialization())
    } else {
        None
    }
}

fn load_file(path: &Path) -> Result<Option<OriginMap>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn save_file(origins: &OriginMap, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp).map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut file, origins).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())?;
    fs::rename(&tmp, path).map_err(|error| error.to_string())
}

#[derive(Clone)]
enum StorageBacking {
    Local {
        registry: Rc<NodeRegistry>,
        fallback: Rc<RefCell<BTreeMap<String, String>>>,
        store: Arc<StorageStore>,
    },
    Session(Rc<RefCell<BTreeMap<String, String>>>),
}

impl StorageBacking {
    fn current_origin(&self) -> Option<String> {
        match self {
            Self::Local { registry, .. } => origin_key(&registry.url.borrow()),
            Self::Session(_) => None,
        }
    }

    fn get_item(&self, key: &str) -> Option<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.get_item(&origin, key),
                None => fallback.borrow().get(key).cloned(),
            },
            Self::Session(map) => map.borrow().get(key).cloned(),
        }
    }

    fn set_item(&self, key: String, value: String) -> Result<(), StorageError> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.set_item(&origin, key, value),
                None => {
                    let mut map = fallback.borrow_mut();
                    check_quota(&map, &key, &value, MAX_ORIGIN_STORAGE_BYTES)?;
                    map.insert(key, value);
                    Ok(())
                }
            },
            Self::Session(map) => {
                let mut map = map.borrow_mut();
                check_quota(&map, &key, &value, MAX_ORIGIN_STORAGE_BYTES)?;
                map.insert(key, value);
                Ok(())
            }
        }
    }

    fn remove_item(&self, key: &str) {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.remove_item(&origin, key),
                None => {
                    fallback.borrow_mut().remove(key);
                }
            },
            Self::Session(map) => {
                map.borrow_mut().remove(key);
            }
        }
    }

    fn clear(&self) {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.clear(&origin),
                None => fallback.borrow_mut().clear(),
            },
            Self::Session(map) => map.borrow_mut().clear(),
        }
    }

    fn key(&self, index: usize) -> Option<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.key(&origin, index),
                None => fallback.borrow().keys().nth(index).cloned(),
            },
            Self::Session(map) => map.borrow().keys().nth(index).cloned(),
        }
    }

    fn keys(&self) -> Vec<String> {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.keys(&origin),
                None => fallback.borrow().keys().cloned().collect(),
            },
            Self::Session(map) => map.borrow().keys().cloned().collect(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Local {
                fallback, store, ..
            } => match self.current_origin() {
                Some(origin) => store.len(&origin),
                None => fallback.borrow().len(),
            },
            Self::Session(map) => map.borrow().len(),
        }
    }
}

struct IntrinsicStorage {
    local_instance: v8::Global<v8::Object>,
    local_backing: StorageBacking,
    session_instance: v8::Global<v8::Object>,
    session_backing: StorageBacking,
}

/// Install `Storage`, `globalThis.localStorage`, and `globalThis.sessionStorage`.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    registry: &Rc<NodeRegistry>,
    local_fallback: Rc<RefCell<BTreeMap<String, String>>>,
    session_map: Rc<RefCell<BTreeMap<String, String>>>,
) {
    let ctor_template = v8::FunctionTemplate::new(scope, illegal_constructor);
    let class_name = v8_str(scope, "Storage");
    ctor_template.set_class_name(class_name);
    ctor_template.read_only_prototype();

    let proto = ctor_template.prototype_template(scope);
    let length_getter = v8::FunctionTemplate::builder(get_length)
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set_accessor_property(
        v8_str(scope, "length").into(),
        Some(length_getter),
        None,
        v8::PropertyAttribute::NONE,
    );
    install_proto_method(scope, &proto, "key", 1, method_key);
    install_proto_method(scope, &proto, "getItem", 1, method_get_item);
    install_proto_method(scope, &proto, "setItem", 2, method_set_item);
    install_proto_method(scope, &proto, "removeItem", 1, method_remove_item);
    install_proto_method(scope, &proto, "clear", 0, method_clear);
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );

    let ctor_fn = ctor_template.get_function(scope).expect("Storage constructor");
    global.set(scope, class_name.into(), ctor_fn.into());

    let proto_val = ctor_fn.get(scope, v8_str(scope, "prototype").into());
    let inst_template = v8::ObjectTemplate::new(scope);
    inst_template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_getter)
            .setter(named_setter)
            .deleter(named_deleter)
            .query(named_query)
            .enumerator(named_enumerator)
            .flags(
                v8::PropertyHandlerFlags::NON_MASKING
                    | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
            ),
    );

    let local_obj = inst_template
        .new_instance(scope)
        .expect("localStorage instance");
    let session_obj = inst_template
        .new_instance(scope)
        .expect("sessionStorage instance");
    if let Some(proto_val) = proto_val {
        let _ = local_obj.set_prototype(scope, proto_val);
        let _ = session_obj.set_prototype(scope, proto_val);
    }

    global.set(scope, v8_str(scope, "localStorage").into(), local_obj.into());
    global.set(
        scope,
        v8_str(scope, "sessionStorage").into(),
        session_obj.into(),
    );

    scope.get_current_context().set_slot(Rc::new(IntrinsicStorage {
        local_instance: v8::Global::new(scope, local_obj),
        local_backing: StorageBacking::Local {
            registry: registry.clone(),
            fallback: local_fallback,
            store: LOCAL_STORAGE.clone(),
        },
        session_instance: v8::Global::new(scope, session_obj),
        session_backing: StorageBacking::Session(session_map),
    }));
}

fn install_proto_method(
    scope: &mut v8::PinScope<'_, '_>,
    proto: &v8::Local<'_, v8::ObjectTemplate>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let func = v8::FunctionTemplate::builder(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set(v8_str(scope, name).into(), func.into());
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let msg = v8_str(scope, "Illegal constructor");
    let err = v8::Exception::type_error(scope, msg);
    scope.throw_exception(err);
}

fn resolve_storage(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<StorageBacking> {
    let context = scope.get_current_context();
    let slot = context.get_slot::<IntrinsicStorage>()?.clone();
    if v8::Local::new(scope, &slot.local_instance) == obj {
        Some(slot.local_backing.clone())
    } else if v8::Local::new(scope, &slot.session_instance) == obj {
        Some(slot.session_backing.clone())
    } else {
        None
    }
}

fn require_storage(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<v8::Object>,
) -> Option<StorageBacking> {
    let backing = resolve_storage(scope, this);
    if backing.is_none() {
        let msg = v8_str(scope, "Illegal invocation");
        let err = v8::Exception::type_error(scope, msg);
        scope.throw_exception(err);
    }
    backing
}

fn get_length(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    retval.set(v8::Integer::new_from_unsigned(scope, backing.len() as u32).into());
}

fn method_key(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let idx = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    match backing.key(idx) {
        Some(key) => retval.set(v8_str(scope, &key).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn method_get_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    match backing.get_item(&key) {
        Some(val) => retval.set(v8_str(scope, &val).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn throw_quota_exceeded(scope: &mut v8::PinScope<'_, '_>) {
    let msg = v8_str(scope, "QuotaExceededError: storage quota exceeded");
    let err = v8::Exception::error(scope, msg);
    if let Ok(obj) = v8::Local::<v8::Object>::try_from(err) {
        let name_key = v8_str(scope, "name");
        let name_val = v8_str(scope, "QuotaExceededError");
        let _ = obj.set(scope, name_key.into(), name_val.into());
    }
    scope.throw_exception(err);
}

fn method_set_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    let val = args.get(1).to_rust_string_lossy(scope);
    if backing.set_item(key, val).is_err() {
        throw_quota_exceeded(scope);
    }
}

fn method_remove_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    backing.remove_item(&key);
}

fn method_clear(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    backing.clear();
}

fn named_getter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let Some(val) = backing.get_item(&key) else {
        return v8::Intercepted::kNo;
    };
    retval.set(v8_str(scope, &val).into());
    v8::Intercepted::kYes
}

fn named_setter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let val = value.to_rust_string_lossy(scope);
    if backing.set_item(key, val).is_err() {
        throw_quota_exceeded(scope);
    }
    v8::Intercepted::kYes
}

fn named_deleter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    backing.remove_item(&key);
    retval.set(v8::Boolean::new(scope, true));
    v8::Intercepted::kYes
}

fn named_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    if backing.get_item(&key).is_some() {
        retval.set(v8::Integer::new(scope, 0));
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn named_enumerator(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return;
    };
    let keys: Vec<v8::Local<v8::Value>> = backing
        .keys()
        .iter()
        .map(|k| v8_str(scope, k).into())
        .collect();
    retval.set(v8::Array::new_with_elements(scope, &keys));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_temp_path(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!("aurora-storage-test-{}-{n}", std::process::id()))
            .join(format!("{label}.json"))
    }

    #[test]
    fn persists_origin_partitioned_keys_across_restarts() {
        let path = unique_temp_path("restart");
        let _ = fs::remove_file(&path);

        {
            let store = StorageStore::new();
            store.persist_to(path.clone());
            store
                .set_item("https://www.youtube.com", "theme".into(), "dark".into())
                .unwrap();
            store
                .set_item("https://www.youtube.com", "temp".into(), "gone".into())
                .unwrap();
            store.remove_item("https://www.youtube.com", "temp");
            store
                .set_item("https://example.com", "theme".into(), "light".into())
                .unwrap();
        }

        let reloaded = StorageStore::new();
        reloaded.persist_to(path.clone());
        assert_eq!(
            reloaded.get_item("https://www.youtube.com", "theme").as_deref(),
            Some("dark")
        );
        assert_eq!(reloaded.get_item("https://www.youtube.com", "temp"), None);
        assert_eq!(reloaded.len("https://www.youtube.com"), 1);
        assert_eq!(
            reloaded.get_item("https://example.com", "theme").as_deref(),
            Some("light")
        );
        assert_eq!(reloaded.get_item("https://other.test", "theme"), None);

        reloaded.clear("https://example.com");
        reloaded.flush();
        let after_clear = StorageStore::new();
        after_clear.persist_to(path.clone());
        assert_eq!(after_clear.len("https://example.com"), 0);
        assert_eq!(
            after_clear.get_item("https://www.youtube.com", "theme").as_deref(),
            Some("dark")
        );

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn corrupt_storage_file_starts_empty_and_recovers_on_write() {
        let path = unique_temp_path("corrupt");
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, b"{not valid json").expect("write corrupt");

        let store = StorageStore::new();
        store.persist_to(path.clone());
        assert_eq!(store.len("https://www.youtube.com"), 0);

        store
            .set_item("https://www.youtube.com", "k".into(), "v".into())
            .unwrap();
        store.flush();
        let reloaded = StorageStore::new();
        reloaded.persist_to(path.clone());
        assert_eq!(
            reloaded.get_item("https://www.youtube.com", "k").as_deref(),
            Some("v")
        );

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn rapid_overwrites_coalesce_and_persist_final_value_after_flush() {
        let path = unique_temp_path("coalesce");
        let _ = fs::remove_file(&path);

        let store = StorageStore::new();
        store.persist_to(path.clone());
        for i in 0..250u32 {
            store
                .set_item("https://example.test", "counter".into(), i.to_string())
                .unwrap();
        }
        store.flush();
        assert!(
            store.disk_write_count() < 250,
            "expected rapid overwrites to coalesce, saw {} writes",
            store.disk_write_count()
        );
        drop(store);

        let reloaded = StorageStore::new();
        reloaded.persist_to(path.clone());
        assert_eq!(
            reloaded.get_item("https://example.test", "counter").as_deref(),
            Some("249")
        );
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn enforces_per_origin_quota_without_corrupting_existing_entries() {
        let store = StorageStore::with_quota(32);
        store
            .set_item("https://a.test", "k1".into(), "0123456789".into())
            .unwrap();
        // 2 + 10 = 12 bytes used; adding 25 bytes (total 37 > 32) must fail.
        let err = store.set_item("https://a.test", "k2".into(), "x".repeat(23));
        assert_eq!(err, Err(StorageError::QuotaExceeded));
        assert_eq!(store.len("https://a.test"), 1);
        assert_eq!(
            store.get_item("https://a.test", "k1").as_deref(),
            Some("0123456789")
        );

        // Replacing an existing key accounts for its previous size.
        store
            .set_item("https://a.test", "k1".into(), "y".repeat(30))
            .unwrap();

        // A second origin has its own independent 32-byte quota.
        store
            .set_item("https://b.test", "k1".into(), "z".repeat(30))
            .unwrap();
    }
}
