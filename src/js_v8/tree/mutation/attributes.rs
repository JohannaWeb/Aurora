use std::rc::Rc;

use crate::dom::{Attribute, AttributeExt, NodePtr, edit};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{
    attr_nodes, form_associated, image_load, link_load, media_element, mutation_observer,
    script_load,
};

use super::reactions::enqueue_attribute_changed_reaction;
use super::{DomMutationKind, DomMutationResult};

pub(super) fn apply_attribute_edit(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    name: &str,
    value: Option<&str>,
) -> DomMutationResult {
    let (kind, old_value) = match value {
        Some(value) => (
            DomMutationKind::SetAttribute,
            edit::set_attribute(node, name, value.to_owned()),
        ),
        None => (
            DomMutationKind::RemoveAttribute,
            edit::remove_attribute(node, name),
        ),
    };
    let target_id = registry.register(node.clone());
    let mut result = DomMutationResult {
        kind,
        target_id,
        changed: false,
    };
    let old_value = match old_value {
        Ok(old_value) if value.is_some() || old_value.is_some() => old_value,
        // There was no attribute to remove, or it isn't an element
        _ => return result,
    };

    enqueue_attribute_changed_reaction(
        registry,
        node,
        (None, name),
        old_value.clone(),
        value.map(str::to_owned),
    );
    form_associated::sync_after_attribute_change(registry, node, name);
    if matches!(name, "src" | "srcdoc" | "sandbox") {
        crate::js_v8::runtime::frames::source_changed(registry, node, target_id);
    }
    if value.is_none() {
        attr_nodes::removed(registry, target_id, (None, name), old_value.as_deref());
    }
    if name == "name"
        && let Some(frame) = registry.frames.borrow().get(&target_id)
    {
        frame.renamed(value);
    }
    if name == "src" {
        image_load::src_changed(registry, node);
        if value.is_some() {
            script_load::src_set(registry, node);
            media_element::src_set(registry, node);
        }
    } else if value.is_some() && matches!(name, "href" | "rel") {
        link_load::attr_changed(registry, node);
    }
    mutation_observer::queue_attribute(registry, target_id, (None, name), old_value.as_deref());
    result.changed = true;
    // Scripts often write the class or style that an element already has.
    // Observers hear of it, but nothing looks different.
    if matches!(name, "class" | "style") && old_value.as_deref() == value {
        return result;
    }
    registry.mark_style_dirty(node);
    if matches!(name, "checked" | "type") {
        crate::js_v8::dom_impl::show_checked_again(registry, node);
    }
    if matches!(name, "value" | "type") {
        crate::js_v8::editing::changed_in_markup(registry, node);
    }
    result
}

/// Sets an attribute that has a namespace. HTML gives those no meaning, so
/// unlike [`apply_attribute_edit`] this has no effects beyond the attribute.
pub(super) fn set_namespaced_attribute(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    attribute: Attribute,
) -> DomMutationResult {
    let old_value = edit::set_attribute_ns(node, attribute.clone());
    let kind = DomMutationKind::SetAttribute;
    let value = Some(&*attribute.value);
    namespaced_attribute_changed(
        registry,
        node,
        kind,
        &attribute,
        old_value.as_deref(),
        value,
    )
}

pub(super) fn remove_namespaced_attribute(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    namespace: &str,
    local_name: &str,
) -> DomMutationResult {
    let kind = DomMutationKind::RemoveAttribute;
    match edit::remove_attribute_ns(node, namespace, local_name) {
        Some(removed) => {
            let old_value = Some(&*removed.value);
            namespaced_attribute_changed(registry, node, kind, &removed, old_value, None)
        }
        None => DomMutationResult {
            kind,
            target_id: registry.register(node.clone()),
            changed: false,
        },
    }
}

fn namespaced_attribute_changed(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    kind: DomMutationKind,
    attribute: &Attribute,
    old_value: Option<&str>,
    new_value: Option<&str>,
) -> DomMutationResult {
    let target_id = registry.register(node.clone());
    let name = (attribute.namespace(), attribute.local_name());
    if new_value.is_none() {
        attr_nodes::removed(registry, target_id, name, old_value);
    }
    enqueue_attribute_changed_reaction(
        registry,
        node,
        name,
        old_value.map(str::to_string),
        new_value.map(str::to_string),
    );
    mutation_observer::queue_attribute(registry, target_id, name, old_value);
    registry.mark_style_dirty(node);
    DomMutationResult {
        kind,
        target_id,
        changed: true,
    }
}
