use std::rc::Rc;

use crate::dom::{Node, NodePtr, change::DomChange, edit};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{
    form_associated, image_load, link_load, media_element, mutation_observer, script_load,
};

use super::apply::schedule_sync_failure;
use super::reactions::enqueue_attribute_changed_reaction;
use super::{DomMutationKind, DomMutationResult};

fn slot_reassignment_host(node: &NodePtr, attr_name: &str) -> Option<NodePtr> {
    use crate::dom::ShadowTreeBackend;
    if attr_name == "slot" {
        let parent = crate::dom::parent_ptr(node)?;
        let is_shadow_host =
            matches!(&*parent.borrow(), Node::Element(el) if el.shadow_root.is_some());
        return is_shadow_host.then_some(parent);
    }
    if attr_name == "name" && matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "slot")
    {
        let sr = crate::dom::SyntheticShadowTreeBackend.nearest_shadow_root(node)?;
        return crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(&sr);
    }
    None
}

pub(super) fn apply_attribute_edit(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    name: &str,
    value: Option<&str>,
) -> DomMutationResult {
    let (kind, edit) = match value {
        Some(value) => (
            DomMutationKind::SetAttribute,
            edit::set_attribute(node, name.to_owned(), value.to_owned()),
        ),
        None => (
            DomMutationKind::RemoveAttribute,
            edit::remove_attribute(node, name),
        ),
    };
    let target_id = registry.register(node.clone());
    let mut result = DomMutationResult {
        kind,
        render_synced: true,
        target_id,
        changed: false,
    };
    let Ok(changes) = edit else { return result };
    let (old_value, new_value) = match changes.changes() {
        [
            DomChange::AttributeSet {
                old_value,
                new_value,
                ..
            },
        ] => (old_value, Some(new_value)),
        [DomChange::AttributeRemoved { old_value, .. }] => (old_value, None),
        _ => return result,
    };

    enqueue_attribute_changed_reaction(registry, node, name, old_value.clone(), new_value.cloned());
    form_associated::sync_after_attribute_change(registry, node, name);
    if matches!(name, "src" | "srcdoc" | "sandbox") {
        crate::js_v8::runtime::frames::source_changed(registry, node, target_id);
    }
    if name == "name"
        && let Some(frame) = registry.frames.borrow().get(&target_id)
    {
        frame.renamed(new_value.map(String::as_str));
    }
    if name == "src" {
        image_load::src_changed(registry, node);
        if new_value.is_some() {
            script_load::src_set(registry, node);
            media_element::src_set(registry, node);
        }
    } else if new_value.is_some() && matches!(name, "href" | "rel") {
        link_load::attr_changed(registry, node);
    }
    mutation_observer::queue_attribute(registry, target_id, name, old_value.as_deref());
    registry.mark_style_dirty(node);

    let sync_attribute = || match new_value {
        Some(value) => registry.sync_attribute_to_render_document(node, name, value),
        None => registry.sync_remove_attribute_from_render_document(node, name),
    };
    result.render_synced = if let Some(host) = slot_reassignment_host(node, name) {
        (!registry.has_render_mapping(node) || sync_attribute())
            && registry.sync_children_to_render_document(&host)
    } else {
        sync_attribute()
    };
    if !result.render_synced {
        schedule_sync_failure(registry);
    }
    result.changed = true;
    result
}
