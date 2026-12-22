use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::node_create::create_js_node;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::script_errors;

use super::{MoEntry, MutationRecordData, v8_str};

// ── Mutation hooks (called from the js_v8 mutation callbacks) ───────────────────

/// Whether any observer has undelivered records.
pub(in crate::js_v8) fn has_pending(registry: &Rc<NodeRegistry>) -> bool {
    registry
        .mo_entries
        .borrow()
        .iter()
        .any(|e| !e.pending.is_empty())
}

/// Record a childList mutation (nodes added/removed under `target_id`).
pub(in crate::js_v8) fn queue_childlist(
    registry: &Rc<NodeRegistry>,
    target_id: u32,
    added: Vec<u32>,
    removed: Vec<u32>,
) {
    if added.is_empty() && removed.is_empty() {
        return;
    }
    queue_record(
        registry,
        target_id,
        |e| e.child_list,
        |_| MutationRecordData::ChildList {
            target: target_id,
            added: added.clone(),
            removed: removed.clone(),
        },
    );
}

/// Record an attribute mutation on `target_id`.
pub(in crate::js_v8) fn queue_attribute(
    registry: &Rc<NodeRegistry>,
    target_id: u32,
    (namespace, name): (Option<&str>, &str),
    old_value: Option<&str>,
) {
    queue_record(
        registry,
        target_id,
        |e| e.attributes,
        |e| MutationRecordData::Attributes {
            target: target_id,
            name: name.to_string(),
            namespace: namespace.map(str::to_string),
            old_value: e
                .attribute_old_value
                .then(|| old_value.map(str::to_string))
                .flatten(),
        },
    );
}

/// Record a `characterData` mutation on `target_id`.
pub(in crate::js_v8) fn queue_character_data(
    registry: &Rc<NodeRegistry>,
    target_id: u32,
    old_value: &str,
) {
    queue_record(
        registry,
        target_id,
        |e| e.character_data,
        |e| MutationRecordData::CharacterData {
            target: target_id,
            old_value: e.character_data_old_value.then(|| old_value.to_string()),
        },
    );
}

fn queue_record(
    registry: &Rc<NodeRegistry>,
    target_id: u32,
    kind_matches: impl Fn(&MoEntry) -> bool,
    make_record: impl Fn(&MoEntry) -> MutationRecordData,
) {
    if registry.mo_entries.borrow().is_empty() {
        return;
    }
    let target_node = registry.lookup(target_id);
    let mut entries = registry.mo_entries.borrow_mut();
    for entry in entries.iter_mut() {
        if !kind_matches(entry) {
            continue;
        }
        let matches = if entry.target_id == target_id {
            true
        } else if entry.subtree {
            match (registry.lookup(entry.target_id), &target_node) {
                (Some(root), Some(target)) => is_descendant_of(target, &root),
                _ => false,
            }
        } else {
            false
        };
        if matches {
            let record = make_record(entry);
            entry.pending.push(record);
        }
    }
}

/// Whether `node` is `root` or a descendant of it, walking up via parent pointers.
fn is_descendant_of(node: &NodePtr, root: &NodePtr) -> bool {
    let mut current = node.clone();
    for _ in 0..4096 {
        if Rc::ptr_eq(&current, root) {
            return true;
        }
        match crate::dom::parent_ptr(&current) {
            Some(parent) => current = parent,
            None => return false,
        }
    }
    false
}

// ── Delivery ────────────────────────────────────────────────────────────────────

/// Deliver accumulated records to observer callbacks. Returns true if any were
/// delivered. Loops a bounded number of times so callbacks that themselves
/// mutate the DOM get their follow-up records too.
pub(in crate::js_v8) fn deliver(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
) -> bool {
    let mut delivered_any = false;
    for _ in 0..100 {
        let mut work: Vec<(u32, Vec<MutationRecordData>)> = Vec::new();
        {
            let mut entries = registry.mo_entries.borrow_mut();
            for entry in entries.iter_mut() {
                if entry.pending.is_empty() {
                    continue;
                }
                let records = std::mem::take(&mut entry.pending);
                match work.iter_mut().find(|(id, _)| *id == entry.observer_id) {
                    Some((_, acc)) => acc.extend(records),
                    None => work.push((entry.observer_id, records)),
                }
            }
        }
        if work.is_empty() {
            break;
        }
        delivered_any = true;

        for (observer_id, records) in work {
            let (callback, observer) = {
                let observers = registry.mo_observers.borrow();
                match observers.get(&observer_id) {
                    Some(o) => (
                        v8::Local::new(scope, &o.callback),
                        v8::Local::new(scope, &o.observer),
                    ),
                    None => continue,
                }
            };
            let arr = build_records_array(scope, registry, &records);
            let recv: v8::Local<v8::Value> = observer.into();
            let arguments = [arr.into(), observer.into()];
            script_errors::call(scope, callback, recv, &arguments);
        }
    }
    delivered_any
}

// ── Record construction ─────────────────────────────────────────────────────────

pub(super) fn build_records_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    records: &[MutationRecordData],
) -> v8::Local<'s, v8::Array> {
    let arr = v8::Array::new(scope, records.len() as i32);
    for (i, rec) in records.iter().enumerate() {
        let obj = build_record(scope, registry, rec);
        arr.set_index(scope, i as u32, obj.into());
    }
    arr
}

fn build_record<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    rec: &MutationRecordData,
) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    for k in [
        "attributeNamespace",
        "oldValue",
        "previousSibling",
        "nextSibling",
    ] {
        let key = v8_str(scope, k);
        let null = v8::null(scope);
        obj.set(scope, key.into(), null.into());
    }
    let document = registry.document.borrow().clone();

    match rec {
        MutationRecordData::ChildList {
            target,
            added,
            removed,
        } => {
            set_str(scope, obj, "type", "childList");
            set_target(scope, obj, registry, &document, *target);
            let null = v8::null(scope);
            let key = v8_str(scope, "attributeName");
            obj.set(scope, key.into(), null.into());
            let added_arr = build_node_array(scope, registry, added, &document);
            let key = v8_str(scope, "addedNodes");
            obj.set(scope, key.into(), added_arr.into());
            let removed_arr = build_node_array(scope, registry, removed, &document);
            let key = v8_str(scope, "removedNodes");
            obj.set(scope, key.into(), removed_arr.into());
        }
        MutationRecordData::Attributes {
            target,
            name,
            namespace,
            old_value,
        } => {
            set_str(scope, obj, "type", "attributes");
            set_target(scope, obj, registry, &document, *target);
            set_str(scope, obj, "attributeName", name);
            if let Some(namespace) = namespace {
                set_str(scope, obj, "attributeNamespace", namespace);
            }
            if let Some(old_value) = old_value {
                set_str(scope, obj, "oldValue", old_value);
            }
            let empty1 = v8::Array::new(scope, 0);
            let key = v8_str(scope, "addedNodes");
            obj.set(scope, key.into(), empty1.into());
            let empty2 = v8::Array::new(scope, 0);
            let key = v8_str(scope, "removedNodes");
            obj.set(scope, key.into(), empty2.into());
        }
        MutationRecordData::CharacterData { target, old_value } => {
            set_str(scope, obj, "type", "characterData");
            set_target(scope, obj, registry, &document, *target);
            let null = v8::null(scope);
            let key = v8_str(scope, "attributeName");
            obj.set(scope, key.into(), null.into());
            if let Some(old_value) = old_value {
                set_str(scope, obj, "oldValue", old_value);
            }
            let empty1 = v8::Array::new(scope, 0);
            let key = v8_str(scope, "addedNodes");
            obj.set(scope, key.into(), empty1.into());
            let empty2 = v8::Array::new(scope, 0);
            let key = v8_str(scope, "removedNodes");
            obj.set(scope, key.into(), empty2.into());
        }
    }
    obj
}

fn set_str(scope: &mut v8::PinScope<'_, '_>, obj: v8::Local<v8::Object>, key: &str, value: &str) {
    let k = v8_str(scope, key);
    let v = v8_str(scope, value);
    obj.set(scope, k.into(), v.into());
}

fn set_target(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
    registry: &Rc<NodeRegistry>,
    document: &Option<NodePtr>,
    target_id: u32,
) {
    let value: v8::Local<v8::Value> = match (registry.lookup(target_id), document) {
        (Some(node), Some(doc)) => create_js_node(scope, node, registry, doc).into(),
        _ => v8::null(scope).into(),
    };
    let key = v8_str(scope, "target");
    obj.set(scope, key.into(), value);
}

fn build_node_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    ids: &[u32],
    document: &Option<NodePtr>,
) -> v8::Local<'s, v8::Array> {
    let arr = v8::Array::new(scope, ids.len() as i32);
    if let Some(doc) = document {
        for (i, id) in ids.iter().enumerate() {
            if let Some(node) = registry.lookup(*id) {
                let wrapper = create_js_node(scope, node, registry, doc);
                arr.set_index(scope, i as u32, wrapper.into());
            }
        }
    }
    arr
}
