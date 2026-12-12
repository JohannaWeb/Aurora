use super::mirror::{
    insertion_nodes, needs_composed_sync, node_ids, sync_inserted_nodes_to_render_document,
    sync_removed_node_from_render_document,
};
use super::reactions::{
    enqueue_attribute_changed_reaction, enqueue_connected_reactions,
    enqueue_disconnected_reactions, enqueue_reactions_for_move,
};
use super::tree_ops::{
    append_child_ptr, insert_before_ptr, prepend_child_ptr, remove_child_ptr, replace_child_ptr,
};
use super::{DomMutation, DomMutationKind, DomMutationResult, rejected_insertion};
use crate::dom::{Node, NodePtr};
use crate::js_v8::form_associated;
use crate::js_v8::image_load;
use crate::js_v8::link_load;
use crate::js_v8::mutation_observer;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::script_load;
use crate::window::SnapshotRebuildReason;
use std::rc::Rc;

pub(crate) fn apply_dom_mutation(
    registry: &Rc<NodeRegistry>,
    mutation: DomMutation<'_>,
) -> DomMutationResult {
    fn schedule_sync_failure(registry: &Rc<NodeRegistry>) {
        registry.schedule_snapshot_rebuild_reason(SnapshotRebuildReason::SyncOperationFailed);
    }

    if let Some(rejected) = rejected_insertion(registry, &mutation) {
        return rejected;
    }

    match mutation {
        DomMutation::AppendChild { parent, child } => {
            let target_id = registry.register(parent.clone());
            let inserted_nodes = insertion_nodes(child);
            let added_ids = node_ids(registry, &inserted_nodes);
            enqueue_reactions_for_move(registry, child);
            append_child_ptr(parent, child);
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            let render_synced =
                sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
            if render_synced {
                mutation_observer::queue_childlist(registry, target_id, added_ids, vec![]);
            } else {
                schedule_sync_failure(registry);
            }
            registry.mark_layout_dirty(parent);
            DomMutationResult {
                kind: DomMutationKind::AppendChild,
                render_synced,
                target_id,
                changed: true,
            }
        }
        DomMutation::PrependChild { parent, child } => {
            let target_id = registry.register(parent.clone());
            let inserted_nodes = insertion_nodes(child);
            let added_ids = node_ids(registry, &inserted_nodes);
            enqueue_reactions_for_move(registry, child);
            prepend_child_ptr(parent, child);
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            let render_synced =
                sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
            if render_synced {
                mutation_observer::queue_childlist(registry, target_id, added_ids, vec![]);
            } else {
                schedule_sync_failure(registry);
            }
            registry.mark_layout_dirty(parent);
            DomMutationResult {
                kind: DomMutationKind::PrependChild,
                render_synced,
                target_id,
                changed: true,
            }
        }
        DomMutation::InsertBefore {
            parent,
            new_child,
            ref_child,
        } => {
            let target_id = registry.register(parent.clone());
            let inserted_nodes = insertion_nodes(new_child);
            let added_ids = node_ids(registry, &inserted_nodes);
            enqueue_reactions_for_move(registry, new_child);
            insert_before_ptr(parent, new_child, ref_child);
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            let render_synced =
                sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
            if render_synced {
                mutation_observer::queue_childlist(registry, target_id, added_ids, vec![]);
            } else {
                schedule_sync_failure(registry);
            }
            registry.mark_layout_dirty(parent);
            DomMutationResult {
                kind: DomMutationKind::InsertBefore,
                render_synced,
                target_id,
                changed: true,
            }
        }
        DomMutation::RemoveChild { parent, child } => {
            let target_id = registry.register(parent.clone());
            let child_id = registry.register(child.clone());
            enqueue_disconnected_reactions(registry, child);
            remove_child_ptr(parent, child);
            let render_synced = if needs_composed_sync(parent, std::slice::from_ref(child)) {
                registry.sync_children_to_render_document(parent)
            } else {
                sync_removed_node_from_render_document(registry, child)
            };
            if render_synced {
                mutation_observer::queue_childlist(registry, target_id, vec![], vec![child_id]);
            } else {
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
            enqueue_disconnected_reactions(registry, old_child);
            enqueue_reactions_for_move(registry, new_child);
            replace_child_ptr(parent, new_child, old_child);
            enqueue_connected_reactions(registry, &inserted_nodes);
            script_load::inserted(registry, &inserted_nodes);
            link_load::inserted(registry, &inserted_nodes);
            let render_synced = sync_removed_node_from_render_document(registry, old_child)
                && sync_inserted_nodes_to_render_document(registry, parent, &inserted_nodes);
            if render_synced {
                mutation_observer::queue_childlist(registry, target_id, added_ids, vec![old_id]);
            } else {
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
            let target_id = registry.register(node.clone());
            let mut changed = false;
            let mut old_value = None;
            if let Node::Element(el) = &mut *node.borrow_mut() {
                old_value = el.attributes.insert(name.to_string(), value.to_string());
                changed = true;
            }
            let render_synced = if changed {
                enqueue_attribute_changed_reaction(
                    registry,
                    node,
                    name,
                    old_value.clone(),
                    Some(value.to_string()),
                );
                form_associated::sync_after_attribute_change(registry, node, name);
                if name == "src" {
                    image_load::src_changed(registry, node);
                    script_load::src_set(registry, node);
                } else if matches!(name, "href" | "rel") {
                    link_load::attr_changed(registry, node);
                }
                registry.mark_style_dirty(node);
                let render_synced = registry.sync_attribute_to_render_document(node, name, value);
                if render_synced {
                    mutation_observer::queue_attribute(
                        registry,
                        target_id,
                        name,
                        old_value.as_deref(),
                    );
                } else {
                    schedule_sync_failure(registry);
                }
                render_synced
            } else {
                true
            };
            DomMutationResult {
                kind: DomMutationKind::SetAttribute,
                render_synced,
                target_id,
                changed,
            }
        }
        DomMutation::RemoveAttribute { node, name } => {
            let target_id = registry.register(node.clone());
            let mut changed = false;
            let mut old_value = None;
            if let Node::Element(el) = &mut *node.borrow_mut() {
                old_value = el.attributes.remove(name);
                changed = true;
            }
            let render_synced = if changed {
                // Only a real removal (the attribute existed) is an attribute
                // change for the callback's purposes.
                if old_value.is_some() {
                    enqueue_attribute_changed_reaction(
                        registry,
                        node,
                        name,
                        old_value.clone(),
                        None,
                    );
                    form_associated::sync_after_attribute_change(registry, node, name);
                    if name == "src" {
                        image_load::src_changed(registry, node);
                    }
                }
                registry.mark_style_dirty(node);
                let render_synced =
                    registry.sync_remove_attribute_from_render_document(node, name);
                if render_synced {
                    mutation_observer::queue_attribute(
                        registry,
                        target_id,
                        name,
                        old_value.as_deref(),
                    );
                } else {
                    schedule_sync_failure(registry);
                }
                render_synced
            } else {
                true
            };
            DomMutationResult {
                kind: DomMutationKind::RemoveAttribute,
                render_synced,
                target_id,
                changed,
            }
        }
        DomMutation::SetTextContent { node, text } => {
            let target_id = registry.register(node.clone());
            let mut render_synced = true;
            // Apply the structural mutation under the borrow, then release it
            // BEFORE syncing. The render-sync hooks (`sync_text_node`,
            // `sync_replace_children`) walk parent pointers via `parent_ptr`/
            // `is_shadow_root_node`, which re-borrow `node`; holding the
            // `borrow_mut` across the sync call aborts with "already mutably
            // borrowed" (hit constantly by Polymer rewriting `textContent`).
            enum TextTarget {
                TextNode,
                Element,
                Unsupported,
            }
            let mut old_text = None;
            let target = match &mut *node.borrow_mut() {
                // Setting textContent on a Comment replaces its data, same as
                // Text; it has no render mirror content to resync beyond that.
                Node::Text(t) | Node::Comment(t) => {
                    old_text = Some(t.content.clone());
                    t.content = text.clone();
                    TextTarget::TextNode
                }
                Node::Element(el) => {
                    el.children = vec![Node::text(text.clone())];
                    TextTarget::Element
                }
                Node::Document { .. } => TextTarget::Unsupported,
            };
            let changed = !matches!(target, TextTarget::Unsupported);
            match target {
                TextTarget::TextNode => {
                    mutation_observer::queue_character_data(
                        registry,
                        target_id,
                        old_text.as_deref().unwrap_or_default(),
                    );
                    render_synced = registry.sync_text_to_render_document(node, &text);
                    if !render_synced {
                        schedule_sync_failure(registry);
                    }
                }
                TextTarget::Element => {
                    crate::dom::reparent_subtree(node);
                    render_synced = registry.sync_children_to_render_document(node);
                    if !render_synced {
                        schedule_sync_failure(registry);
                    }
                }
                TextTarget::Unsupported => {}
            }
            DomMutationResult {
                kind: DomMutationKind::SetTextContent,
                render_synced,
                target_id,
                changed,
            }
        }
        DomMutation::ReplaceChildren { node, children } => {
            let target_id = registry.register(node.clone());
            // Old children become disconnected; capture them (while still
            // connected) and the incoming set for the connect pass. Only when
            // native reactions are on, to keep the opt-out path allocation-free.
            let native_reactions = registry.native_ce_reactions.get();
            let old_children: Vec<NodePtr> = if native_reactions {
                match &*node.borrow() {
                    Node::Element(el) => el.children.clone(),
                    Node::Document { children, .. } => children.clone(),
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            };
            for old in &old_children {
                enqueue_disconnected_reactions(registry, old);
            }
            let new_children: Vec<NodePtr> = if native_reactions {
                children.clone()
            } else {
                Vec::new()
            };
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
                crate::dom::reparent_subtree(node);
                enqueue_connected_reactions(registry, &new_children);
                script_load::inserted(registry, &new_children);
                link_load::inserted(registry, &new_children);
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
