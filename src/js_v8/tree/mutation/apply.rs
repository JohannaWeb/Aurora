use super::attributes::{
    apply_attribute_edit, remove_namespaced_attribute, set_namespaced_attribute,
};
use super::mirror::{
    insertion_nodes, needs_composed_sync, node_ids, sync_inserted_nodes_to_render_document,
    sync_removed_node_from_render_document,
};
use super::reactions::{
    enqueue_connected_reactions, enqueue_disconnected_reactions, enqueue_reactions_for_move,
};
use super::tree_ops::{
    append_child_ptr, insert_before_ptr, prepend_child_ptr, remove_child_ptr, replace_child_ptr,
};
use super::{DomMutation, DomMutationKind, DomMutationResult, rejected_insertion};
use crate::dom::{Node, NodePtr, change::DomChange, edit};
use crate::js_v8::link_load;
use crate::js_v8::media_element;
use crate::js_v8::mutation_observer;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::script_load;
use crate::render::SnapshotRebuildReason;
use std::rc::Rc;

pub(super) fn schedule_sync_failure(registry: &Rc<NodeRegistry>) {
    registry.schedule_snapshot_rebuild_reason(SnapshotRebuildReason::SyncOperationFailed);
}

fn moved_from_parent(registry: &Rc<NodeRegistry>, node: &NodePtr) -> Option<(u32, u32)> {
    let is_fragment =
        matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    if is_fragment {
        return None;
    }
    let old_parent = crate::dom::parent_ptr(node)?;
    Some((
        registry.register(old_parent),
        registry.register(node.clone()),
    ))
}

fn apply_child_insertion(
    registry: &Rc<NodeRegistry>,
    kind: DomMutationKind,
    parent: &NodePtr,
    node: &NodePtr,
    insert_fn: impl FnOnce(),
) -> DomMutationResult {
    let target_id = registry.register(parent.clone());
    let inserted_nodes = insertion_nodes(node);
    let added_ids = node_ids(registry, &inserted_nodes);
    let moved_from = moved_from_parent(registry, node);

    enqueue_reactions_for_move(registry, node);
    insert_fn();
    enqueue_connected_reactions(registry, &inserted_nodes);
    script_load::inserted(registry, &inserted_nodes);
    link_load::inserted(registry, &inserted_nodes);
    media_element::inserted(registry, &inserted_nodes);

    if let Some((old_parent_id, moved_id)) = moved_from {
        mutation_observer::queue_childlist(registry, old_parent_id, vec![], vec![moved_id]);
    }
    mutation_observer::queue_childlist(registry, target_id, added_ids, vec![]);

    let render_synced = sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
    if !render_synced {
        schedule_sync_failure(registry);
    }
    registry.mark_layout_dirty(parent);
    DomMutationResult {
        kind,
        render_synced,
        target_id,
        changed: true,
    }
}

pub(crate) fn apply_dom_mutation(
    registry: &Rc<NodeRegistry>,
    mutation: DomMutation<'_>,
) -> DomMutationResult {
    if let Some(rejected) = rejected_insertion(registry, &mutation) {
        return rejected;
    }

    match mutation {
        DomMutation::AppendChild { parent, child } => apply_child_insertion(
            registry,
            DomMutationKind::AppendChild,
            parent,
            child,
            || append_child_ptr(parent, child),
        ),
        DomMutation::PrependChild { parent, child } => apply_child_insertion(
            registry,
            DomMutationKind::PrependChild,
            parent,
            child,
            || prepend_child_ptr(parent, child),
        ),
        DomMutation::InsertBefore {
            parent,
            new_child,
            ref_child,
        } => apply_child_insertion(
            registry,
            DomMutationKind::InsertBefore,
            parent,
            new_child,
            || insert_before_ptr(parent, new_child, ref_child),
        ),
        DomMutation::RemoveChild { parent, child } => {
            let target_id = registry.register(parent.clone());
            let child_id = registry.register(child.clone());
            enqueue_disconnected_reactions(registry, child);
            remove_child_ptr(parent, child);
            mutation_observer::queue_childlist(registry, target_id, vec![], vec![child_id]);

            let render_synced = if needs_composed_sync(parent, std::slice::from_ref(child)) {
                registry.sync_children_to_render_document(parent)
            } else {
                sync_removed_node_from_render_document(registry, child)
            };
            if !render_synced {
                schedule_sync_failure(registry);
            }
            registry.mark_layout_dirty(parent);
            DomMutationResult {
                kind: DomMutationKind::RemoveChild,
                render_synced,
                target_id,
                changed: true,
            }
        }
        DomMutation::ReplaceChild {
            parent,
            new_child,
            old_child,
        } => {
            let target_id = registry.register(parent.clone());
            let inserted_nodes = insertion_nodes(new_child);
            let added_ids = node_ids(registry, &inserted_nodes);
            let old_id = registry.register(old_child.clone());
            let self_replace = Rc::ptr_eq(new_child, old_child);
            let moved_from = if self_replace {
                None
            } else {
                moved_from_parent(registry, new_child)
            };

            enqueue_disconnected_reactions(registry, old_child);
            if !self_replace {
                enqueue_reactions_for_move(registry, new_child);
            }
            replace_child_ptr(parent, new_child, old_child);
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            media_element::inserted(registry, &inserted_nodes);

            if let Some((old_parent_id, moved_id)) = moved_from {
                mutation_observer::queue_childlist(registry, old_parent_id, vec![], vec![moved_id]);
            }
            mutation_observer::queue_childlist(registry, target_id, added_ids, vec![old_id]);

            let render_synced = if needs_composed_sync(parent, std::slice::from_ref(old_child))
                || needs_composed_sync(parent, &inserted_nodes)
            {
                registry.sync_children_to_render_document(parent)
            } else {
                sync_removed_node_from_render_document(registry, old_child)
                    && sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes)
            };
            if !render_synced {
                schedule_sync_failure(registry);
            }
            registry.mark_layout_dirty(parent);
            DomMutationResult {
                kind: DomMutationKind::ReplaceChild,
                render_synced,
                target_id,
                changed: true,
            }
        }
        DomMutation::SetAttribute { node, name, value } => {
            apply_attribute_edit(registry, node, name, Some(value))
        }
        DomMutation::RemoveAttribute { node, name } => {
            apply_attribute_edit(registry, node, name, None)
        }
        DomMutation::SetAttributeNs { node, attribute } => {
            set_namespaced_attribute(registry, node, attribute)
        }
        DomMutation::RemoveAttributeNs {
            node,
            namespace,
            local_name,
        } => remove_namespaced_attribute(registry, node, namespace, local_name),
        DomMutation::SetTextContent { node, text } => {
            let is_element = matches!(&*node.borrow(), Node::Element(_));
            if is_element {
                if let Node::Element(element) = &mut *node.borrow_mut() {
                    element.children = vec![Node::text(text)];
                }
                crate::dom::reparent_subtree(node);
                let render_synced = registry.sync_children_to_render_document(node);
                if !render_synced {
                    schedule_sync_failure(registry);
                }
                return DomMutationResult {
                    kind: DomMutationKind::SetTextContent,
                    render_synced,
                    target_id: registry.register(node.clone()),
                    changed: true,
                };
            }

            let target_id = registry.register(node.clone());
            let mut result = DomMutationResult {
                kind: DomMutationKind::SetTextContent,
                render_synced: true,
                target_id,
                changed: false,
            };
            if let Ok(changes) = edit::set_text(node, text)
                && let [
                    DomChange::TextChanged {
                        old_value,
                        new_value,
                        ..
                    },
                ] = changes.changes()
            {
                mutation_observer::queue_character_data(registry, target_id, old_value);
                result.changed = true;
                result.render_synced = registry.sync_text_to_render_document(node, new_value);
                if !result.render_synced {
                    schedule_sync_failure(registry);
                }
            }
            result
        }
        DomMutation::ReplaceChildren { node, children } => {
            let target_id = registry.register(node.clone());
            let old_children: Vec<NodePtr> = match &*node.borrow() {
                Node::Element(el) => el.children.clone(),
                Node::Document { children, .. } => children.clone(),
                _ => Vec::new(),
            };
            let removed_ids = node_ids(registry, &old_children);
            let added_ids = node_ids(registry, &children);
            for old in &old_children {
                enqueue_disconnected_reactions(registry, old);
            }
            let new_children = children.clone();
            crate::js_v8::runtime::scoped_elements::inherit_for_fragment(
                registry,
                node,
                &new_children,
            );
            let changed = match &mut *node.borrow_mut() {
                Node::Element(el) => {
                    el.children = children;
                    true
                }
                Node::Document {
                    children: existing, ..
                } => {
                    *existing = children;
                    true
                }
                _ => false,
            };
            let mut render_synced = true;
            if changed {
                for old in &old_children {
                    crate::dom::clear_parent(old);
                }
                crate::dom::reparent_subtree(node);
                enqueue_connected_reactions(registry, &new_children);
                script_load::inserted(registry, &new_children);
                link_load::inserted(registry, &new_children);
                media_element::inserted(registry, &new_children);
                mutation_observer::queue_childlist(registry, target_id, added_ids, removed_ids);
                render_synced = registry.sync_children_to_render_document(node);
                if !render_synced {
                    schedule_sync_failure(registry);
                }
            }
            DomMutationResult {
                kind: DomMutationKind::ReplaceChildren,
                render_synced,
                target_id,
                changed,
            }
        }
        DomMutation::AttachShadow {
            host,
            shadow_root,
            mode,
        } => {
            let target_id = registry.register(host.clone());
            let render_synced =
                registry.sync_shadow_root_to_render_document(host, shadow_root, mode);
            if !render_synced {
                schedule_sync_failure(registry);
            }
            DomMutationResult {
                kind: DomMutationKind::AttachShadow,
                render_synced,
                target_id,
                changed: true,
            }
        }
    }
}
