use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};

use super::{load_file, save_file};

pub(super) type OriginMap = BTreeMap<String, BTreeMap<String, String>>;

/// Per-origin Web Storage quota (5 MiB of UTF-8 key + value bytes).
pub(crate) const MAX_ORIGIN_STORAGE_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StorageError {
    QuotaExceeded,
}

fn origin_byte_len(map: &BTreeMap<String, String>) -> usize {
    map.iter().map(|(k, v)| k.len() + v.len()).sum()
}

pub(super) fn check_quota(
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
            let mut state = self
                .persist
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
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
                            state = persist
                                .1
                                .wait(state)
                                .unwrap_or_else(PoisonError::into_inner);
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
        let mut state = self
            .persist
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.dirty_gen = state.dirty_gen.saturating_add(1);
        self.persist.1.notify_all();
    }

    /// Wait until all mutations queued before this call have been written out.
    pub(crate) fn flush(&self) {
        if !self.has_persist.load(Ordering::Acquire) {
            return;
        }
        let mut state = self
            .persist
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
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
    pub(super) fn disk_write_count(&self) -> u64 {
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

    pub(super) fn get_item(&self, origin: &str, key: &str) -> Option<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins.get(origin).and_then(|map| map.get(key)).cloned()
    }

    pub(super) fn set_item(
        &self,
        origin: &str,
        key: String,
        value: String,
    ) -> Result<(), StorageError> {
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

    pub(super) fn remove_item(&self, origin: &str, key: &str) {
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

    pub(super) fn clear(&self, origin: &str) {
        let changed = {
            let mut origins = self.origins.write().unwrap_or_else(PoisonError::into_inner);
            origins.remove(origin).is_some()
        };
        if changed {
            self.schedule_save();
        }
    }

    pub(super) fn key(&self, origin: &str, index: usize) -> Option<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins
            .get(origin)
            .and_then(|map| map.keys().nth(index))
            .cloned()
    }

    pub(super) fn keys(&self, origin: &str) -> Vec<String> {
        let origins = self.origins.read().unwrap_or_else(PoisonError::into_inner);
        origins
            .get(origin)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub(super) fn len(&self, origin: &str) -> usize {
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
                let mut state = self
                    .persist
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.shutdown = true;
                self.persist.1.notify_all();
            }
            let _ = handle.join();
        }
    }
}
