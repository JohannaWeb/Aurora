use super::attributes::{
    apply_attribute_edit, remove_namespaced_attribute, set_namespaced_attribute,
};
use super::mirror::{
    insertion_nodes, node_ids, sync_inserted_nodes_to_render_document,
    sync_removed_node_from_render_document,
};
use super::reactions::{
    enqueue_connected_reactions, enqueue_disconnected_reactions, enqueue_reactions_for_move,
};
use super::{DomMutation, DomMutationKind, DomMutationResult, rejected_insertion};
use crate::dom::{NodeKind, NodePtr, change::DomChange, edit};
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
    let is_fragment = node.is_fragment();
    if is_fragment {
        return None;
    }
    let old_parent = node.parent()?;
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
    reference: Option<&NodePtr>,
) -> DomMutationResult {
    let target_id = registry.register(parent.clone());
    let inserted_nodes = insertion_nodes(node);
    let added_ids = node_ids(registry, &inserted_nodes);
    let moved_from = moved_from_parent(registry, node);

    enqueue_reactions_for_move(registry, node);
    if let Err(error) = edit::insert_before(parent, node, reference) {
        log::warn!(target: "aurora::dom", "{kind:?} failed: {error:?}");
    }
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
    let textarea = textarea_of(&mutation);
    let result = apply(registry, mutation);
    if let Some(textarea) = textarea {
        crate::js_v8::editing::changed_in_markup(registry, &textarea);
    }
    result
}

/// The `<textarea>` whose text the mutation changes.
fn textarea_of(mutation: &DomMutation<'_>) -> Option<NodePtr> {
    let parent = match mutation {
        DomMutation::AppendChild { parent, .. }
        | DomMutation::PrependChild { parent, .. }
        | DomMutation::InsertBefore { parent, .. }
        | DomMutation::RemoveChild { parent, .. }
        | DomMutation::ReplaceChild { parent, .. } => (*parent).clone(),
        DomMutation::ReplaceChildren { node, .. } => (*node).clone(),
        DomMutation::SetTextContent { node, .. } => node.parent()?,
        _ => return None,
    };
    parent.is_tag("textarea").then_some(parent)
}

fn apply(registry: &Rc<NodeRegistry>, mutation: DomMutation<'_>) -> DomMutationResult {
    if let Some(rejected) = rejected_insertion(registry, &mutation) {
        return rejected;
    }

    match mutation {
        DomMutation::AppendChild { parent, child } => {
            apply_child_insertion(registry, DomMutationKind::AppendChild, parent, child, None)
        }
        DomMutation::PrependChild { parent, child } => {
            let first = edit::first_child(parent);
            let kind = DomMutationKind::PrependChild;
            apply_child_insertion(registry, kind, parent, child, first.as_ref())
        }
        DomMutation::InsertBefore {
            parent,
            new_child,
            ref_child,
        } => {
            let kind = DomMutationKind::InsertBefore;
            apply_child_insertion(registry, kind, parent, new_child, ref_child)
        }
        DomMutation::RemoveChild { parent, child } => {
            let target_id = registry.register(parent.clone());
            let child_id = registry.register(child.clone());
            enqueue_disconnected_reactions(registry, child);
            if let Err(error) = edit::remove_child(parent, child) {
                log::warn!(target: "aurora::dom", "RemoveChild failed: {error:?}");
            }
            mutation_observer::queue_childlist(registry, target_id, vec![], vec![child_id]);

            let render_synced = sync_removed_node_from_render_document(registry, child);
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
            let self_replace = new_child == old_child;
            let moved_from = if self_replace {
                None
            } else {
                moved_from_parent(registry, new_child)
            };

            enqueue_disconnected_reactions(registry, old_child);
            if !self_replace {
                enqueue_reactions_for_move(registry, new_child);
            }
            if let Err(error) = edit::replace_child(parent, new_child, old_child) {
                log::warn!(target: "aurora::dom", "ReplaceChild failed: {error:?}");
            }
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            media_element::inserted(registry, &inserted_nodes);

            if let Some((old_parent_id, moved_id)) = moved_from {
                mutation_observer::queue_childlist(registry, old_parent_id, vec![], vec![moved_id]);
            }
            mutation_observer::queue_childlist(registry, target_id, added_ids, vec![old_id]);

            let render_synced = sync_removed_node_from_render_document(registry, old_child)
                && sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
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
            // <https://dom.spec.whatwg.org/#string-replace-all>
            if matches!(node.kind(), NodeKind::Element | NodeKind::Fragment) {
                let children = Some(text)
                    .filter(|text| !text.is_empty())
                    .map(|text| node.new_text(text))
                    .into_iter()
                    .collect();
                return DomMutationResult {
                    kind: DomMutationKind::SetTextContent,
                    ..apply_dom_mutation(registry, DomMutation::ReplaceChildren { node, children })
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
            let old_children: Vec<NodePtr> = node.children();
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
            let changed = edit::replace_children(node, children).is_ok();
            let mut render_synced = true;
            if changed {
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
            edit::attach_shadow(host, shadow_root);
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
