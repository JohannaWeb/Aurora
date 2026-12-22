//! A real `MutationObserver` for the V8 backend.
//!
//! `observe()` registrations accumulate
//! `MutationRecord`s as the DOM is mutated (childList / attributes, optionally
//! over a subtree), and the records are delivered to each observer's callback
//! when the event loop is pumped (`deliver`). Polymer/ShadyDOM rely on this
//! firing to react to DOM changes during hydration.

mod records;

use std::rc::Rc;

use super::registry::NodeRegistry;

pub(super) use records::{
    deliver, has_pending, queue_attribute, queue_character_data, queue_childlist,
};

/// A constructed `MutationObserver`: its callback and the observer object itself
/// (passed as the 2nd argument to the callback on delivery).
pub(super) struct MoObserver {
    pub(super) callback: v8::Global<v8::Function>,
    pub(super) observer: v8::Global<v8::Object>,
}

/// One `observe(target, options)` registration plus its pending records.
pub(super) struct MoEntry {
    observer_id: u32,
    target_id: u32,
    child_list: bool,
    attributes: bool,
    character_data: bool,
    attribute_old_value: bool,
    character_data_old_value: bool,
    subtree: bool,
    pending: Vec<MutationRecordData>,
}

#[derive(Clone)]
pub(super) enum MutationRecordData {
    ChildList {
        target: u32,
        added: Vec<u32>,
        removed: Vec<u32>,
    },
    Attributes {
        target: u32,
        name: String,
        namespace: Option<String>,
        old_value: Option<String>,
    },
    CharacterData {
        target: u32,
        old_value: Option<String>,
    },
}

fn v8_str<'s>(scope: &v8::PinScope<'s, '_, ()>, s: &str) -> v8::Local<'s, v8::String> {
    // `String::new` only returns `None` for strings past V8's length limit or
    // while the isolate is terminating; our callers pass short internal keys.
    v8::String::new(scope, s).expect("v8 string allocation failed")
}

// ── Install ───────────────────────────────────────────────────────────────────

/// Define `globalThis.MutationObserver` backed by the context's `NodeRegistry`.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let ctor = v8::FunctionTemplate::new(scope, mutation_observer_ctor);
    let ctor_fn = ctor
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    global.set(
        scope,
        v8_str(scope, "MutationObserver").into(),
        ctor_fn.into(),
    );
}

fn registry_from_context(scope: &v8::PinScope<'_, '_>) -> Option<Rc<NodeRegistry>> {
    scope.get_current_context().get_slot::<NodeRegistry>()
}

// ── Constructor + methods ───────────────────────────────────────────────────────

fn mutation_observer_ctor(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };

    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return;
    };

    let observer_id = registry.alloc_observer_id();
    let observer_obj = v8::Object::new(scope);
    let id_val = v8::Integer::new_from_unsigned(scope, observer_id);
    let id_key = v8_str(scope, "__mo_id__");
    observer_obj.set(scope, id_key.into(), id_val.into());

    install_method(scope, observer_obj, "observe", mutation_observer_observe);
    install_method(
        scope,
        observer_obj,
        "disconnect",
        mutation_observer_disconnect,
    );
    install_method(
        scope,
        observer_obj,
        "takeRecords",
        mutation_observer_take_records,
    );

    registry.mo_observers.borrow_mut().insert(
        observer_id,
        MoObserver {
            callback: v8::Global::new(scope, callback),
            observer: v8::Global::new(scope, observer_obj),
        },
    );

    retval.set(observer_obj.into());
}

fn install_method(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let t = v8::FunctionTemplate::new(scope, callback);
    let f = t
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    let key = v8_str(scope, name);
    obj.set(scope, key.into(), f.into());
}

fn observer_id_of(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<u32> {
    let this = args.this();
    let key = v8_str(scope, "__mo_id__");
    this.get(scope, key.into())?.uint32_value(scope)
}

fn mutation_observer_observe(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let Some(observer_id) = observer_id_of(scope, &args) else {
        return;
    };

    // Resolve the target node id from its internal native field.
    let target = args.get(0);
    if !target.is_object() {
        return;
    }
    let Some(obj) = target.to_object(scope) else {
        return;
    };
    let Some(target_id) = super::templates::node_id(scope, obj) else {
        return;
    };

    let (
        mut child_list,
        mut attributes,
        mut character_data,
        mut attribute_old_value,
        mut character_data_old_value,
        mut subtree,
    ) = (false, false, false, false, false, false);
    let mut attributes_set = false;
    let mut character_data_set = false;
    let opts = args.get(1);
    if let Some(opts) = opts.is_object().then(|| opts.to_object(scope)).flatten() {
        let read_bool = |scope: &mut v8::PinScope<'_, '_>, name: &str| -> Option<bool> {
            let key = v8_str(scope, name);
            let val = opts.get(scope, key.into())?;
            (!val.is_undefined()).then(|| val.boolean_value(scope))
        };
        child_list = read_bool(scope, "childList").unwrap_or(false);
        if let Some(v) = read_bool(scope, "attributes") {
            attributes = v;
            attributes_set = true;
        }
        if let Some(v) = read_bool(scope, "characterData") {
            character_data = v;
            character_data_set = true;
        }
        attribute_old_value = read_bool(scope, "attributeOldValue").unwrap_or(false);
        character_data_old_value = read_bool(scope, "characterDataOldValue").unwrap_or(false);
        subtree = read_bool(scope, "subtree").unwrap_or(false);
        if attribute_old_value && !attributes_set {
            attributes = true;
        }
        if character_data_old_value && !character_data_set {
            character_data = true;
        }
    }

    let mut entries = registry.mo_entries.borrow_mut();
    entries.retain(|e| !(e.observer_id == observer_id && e.target_id == target_id));
    entries.push(MoEntry {
        observer_id,
        target_id,
        child_list,
        attributes,
        character_data,
        attribute_old_value,
        character_data_old_value,
        subtree,
        pending: Vec::new(),
    });
}

fn mutation_observer_disconnect(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    if let Some(observer_id) = observer_id_of(scope, &args) {
        registry
            .mo_entries
            .borrow_mut()
            .retain(|e| e.observer_id != observer_id);
    }
}

fn mutation_observer_take_records(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = registry_from_context(scope) else {
        return;
    };
    let mut records = Vec::new();
    if let Some(observer_id) = observer_id_of(scope, &args) {
        for entry in registry.mo_entries.borrow_mut().iter_mut() {
            if entry.observer_id == observer_id {
                records.append(&mut entry.pending);
            }
        }
    }
    let arr = records::build_records_array(scope, &registry, &records);
    retval.set(arr.into());
}
