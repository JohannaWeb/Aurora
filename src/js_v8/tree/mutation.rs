use super::*;
use crate::js_v8::form_associated;
use crate::js_v8::image_load;
use crate::js_v8::link_load;
use crate::js_v8::script_load;
use crate::js_v8::mutation_observer;
use crate::js_v8::registry::NodeRegistry;
use crate::window::SnapshotRebuildReason;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DomMutationKind {
    AppendChild,
    PrependChild,
    InsertBefore,
    RemoveChild,
    ReplaceChild,
    SetAttribute,
    RemoveAttribute,
    SetTextContent,
    ReplaceChildren,
    AttachShadow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DomMutationResult {
    pub(crate) kind: DomMutationKind,
    pub(crate) render_synced: bool,
    pub(crate) target_id: u32,
    pub(crate) changed: bool,
}

pub(crate) enum DomMutation<'a> {
    AppendChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    PrependChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    InsertBefore {
        parent: &'a NodePtr,
        new_child: &'a NodePtr,
        ref_child: Option<&'a NodePtr>,
    },
    RemoveChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    ReplaceChild {
        parent: &'a NodePtr,
        new_child: &'a NodePtr,
        old_child: &'a NodePtr,
    },
    SetAttribute {
        node: &'a NodePtr,
        name: &'a str,
        value: &'a str,
    },
    RemoveAttribute {
        node: &'a NodePtr,
        name: &'a str,
    },
    SetTextContent {
        node: &'a NodePtr,
        text: String,
    },
    ReplaceChildren {
        node: &'a NodePtr,
        children: Vec<NodePtr>,
    },
    AttachShadow {
        host: &'a NodePtr,
        shadow_root: &'a NodePtr,
        mode: &'a str,
    },
}

/// The hierarchy steps of DOM "ensure pre-insertion validity" (steps 1, 2
/// and the Document case of 4): the `HierarchyRequestError` message when
/// inserting `node` into `parent` is invalid. The child/doctype checks of
/// steps 3, 5 and 6 are not enforced yet.
pub(crate) fn hierarchy_error(parent: &NodePtr, node: &NodePtr) -> Option<&'static str> {
    if matches!(&*parent.borrow(), Node::Text(_) | Node::Comment(_)) {
        return Some("This node type does not support children.");
    }
    if matches!(&*node.borrow(), Node::Document { .. }) {
        return Some("Nodes of type '#document' may not be inserted inside nodes.");
    }
    // Shadow trees hang off their host's children, so this also covers the
    // spec's host-including ancestors.
    if contains_ptr(node, parent) {
        return Some("The new child element contains the parent.");
    }
    None
}

/// Refuse an insertion that would corrupt the tree (a cycle, or a Document
/// as a child). Bindings throw before reaching here; this guards every other
/// path, since tree walks recurse without cycle checks.
fn rejected_insertion(
    registry: &Rc<NodeRegistry>,
    mutation: &DomMutation<'_>,
) -> Option<DomMutationResult> {
    let (parent, nodes, kind): (&NodePtr, Vec<&NodePtr>, _) = match mutation {
        DomMutation::AppendChild { parent, child } => (parent, vec![*child], DomMutationKind::AppendChild),
        DomMutation::PrependChild { parent, child } => {
            (parent, vec![*child], DomMutationKind::PrependChild)
        }
        DomMutation::InsertBefore { parent, new_child, .. } => {
            (parent, vec![*new_child], DomMutationKind::InsertBefore)
        }
        DomMutation::ReplaceChild { parent, new_child, .. } => {
            (parent, vec![*new_child], DomMutationKind::ReplaceChild)
        }
        DomMutation::ReplaceChildren { node, children } => {
            (node, children.iter().collect(), DomMutationKind::ReplaceChildren)
        }
        _ => return None,
    };
    let error = nodes.iter().find_map(|node| hierarchy_error(parent, node))?;
    log::warn!(target: "aurora::dom", "rejected {kind:?}: {error}");
    Some(DomMutationResult {
        kind,
        render_synced: true,
        target_id: registry.register(parent.clone()),
        changed: false,
    })
}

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
                    mutation_observer::queue_attribute(registry, target_id, name, old_value.as_deref());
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
                    enqueue_attribute_changed_reaction(registry, node, name, old_value.clone(), None);
                    form_associated::sync_after_attribute_change(registry, node, name);
                    if name == "src" {
                        image_load::src_changed(registry, node);
                    }
                }
                registry.mark_style_dirty(node);
                let render_synced = registry.sync_remove_attribute_from_render_document(node, name);
                if render_synced {
                    mutation_observer::queue_attribute(registry, target_id, name, old_value.as_deref());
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

fn insertion_nodes(node: &NodePtr) -> Vec<NodePtr> {
    document_fragment_children(node).unwrap_or_else(|| vec![node.clone()])
}

/// Which lifecycle callback a subtree walk enqueues.
#[derive(Clone, Copy)]
enum LifecyclePhase {
    Connected,
    Disconnected,
}

/// Native custom-element-reaction plan: for every connected custom element in a
/// subtree, enqueue a `connectedCallback` (insertion) or `disconnectedCallback`
/// (removal) reaction. The native counterpart to the shadow-including
/// inclusive-descendant walk in Ladybird's insertion/removal algorithms
/// (`LibWeb/DOM/Node.cpp:674-714`). Gated by `AURORA_NATIVE_CE_REACTIONS`; a
/// no-op when off.
///
/// For removal, call this *before* detaching the subtree so `is_connected_to`
/// still sees the elements as connected — mirroring Ladybird, which runs the
/// removing steps before the parent link is cleared.
fn enqueue_lifecycle_reactions(
    registry: &Rc<NodeRegistry>,
    roots: &[NodePtr],
    phase: LifecyclePhase,
) {
    if !registry.native_ce_reactions.get() {
        return;
    }
    let document = match registry.document.borrow().clone() {
        Some(doc) => doc,
        None => return,
    };
    // Tree-order walk: process a node, then push its children/shadow so the
    // parent's reaction enqueues before its descendants'.
    let mut stack: Vec<NodePtr> = roots.iter().rev().cloned().collect();
    while let Some(node) = stack.pop() {
        let (tag, children, shadow) = match &*node.borrow() {
            Node::Element(el) => (
                Some(el.tag_name.clone()),
                el.children.clone(),
                el.shadow_root.clone(),
            ),
            _ => (None, Vec::new(), None),
        };
        if let Some(tag) = tag
            && is_connected_to(&document, &node) {
                // "Try to upgrade" runs first: an element inserted before its
                // definition existed is still Undefined here, and the spec
                // upgrades it on insertion rather than waiting for script. When
                // it upgrades, it has already enqueued this element's connect
                // and attribute reactions, so the definition branch below must
                // not enqueue them a second time.
                let upgraded = matches!(phase, LifecyclePhase::Connected)
                    && super::super::custom_elements::try_upgrade_element(registry, &node, true);
                if let Some(definition) = registry.ce_registry.lookup(&tag).filter(|_| !upgraded) {
                    match phase {
                        LifecyclePhase::Connected => {
                            let id = registry.register(node.clone());
                            if let Some(callback) = &definition.connected {
                                registry.ce_registry.enqueue_callback(
                                    id,
                                    callback.clone(),
                                    Vec::new(),
                                    true,
                                );
                            } else {
                                // Defined, but the prototype had no
                                // connectedCallback to capture: YouTube's
                                // controller-extraction shells keep the
                                // lifecycle on `el.polymerController`.
                                // Enqueue a reaction that resolves the
                                // callback dynamically at drain time.
                                registry.ce_registry.enqueue_dynamic_connected(id);
                            }
                        }
                        LifecyclePhase::Disconnected => {
                            // Only for custom (upgraded) elements with a
                            // disconnectedCallback. Running it also marks the
                            // element disconnected, so its next connection
                            // runs connectedCallback again. Known gap: an
                            // element without a disconnectedCallback keeps
                            // the JS shim's once-only connect guard, because
                            // fragment parsing upgrades synchronously and
                            // resetting it there double-connects
                            // (connected-callbacks-html-fragment-parsing.html).
                            let id = registry.register(node.clone());
                            let custom = matches!(
                                registry.ce_registry.element_state(id),
                                super::super::custom_elements::CeState::Custom
                            );
                            if let Some(callback) = definition.disconnected.clone().filter(|_| custom) {
                                registry.ce_registry.enqueue_disconnected(id, Some(callback));
                            }
                        }
                    }
                }
                // Form association comes last, so its reactions queue behind
                // the upgrade and connect reactions for the same element.
                match phase {
                    LifecyclePhase::Connected => {
                        form_associated::sync_form_association(registry, &document, &node, &tag)
                    }
                    LifecyclePhase::Disconnected => {
                        form_associated::clear_form_association(registry, &node, &tag)
                    }
                }
                if upgraded {
                    // A freshly-upgraded element descends shadow-first. That
                    // differs from the order below and looks accidental, but
                    // YouTube inserts hosts that already carry an adopted
                    // shadow root, so it is load-bearing for reaction order
                    // there — left as-is rather than unified blind.
                    for child in children.iter().rev() {
                        stack.push(child.clone());
                    }
                    if let Some(shadow) = shadow {
                        stack.push(shadow);
                    }
                    continue;
                }
            }
        if let Some(shadow) = shadow {
            stack.push(shadow);
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
}

/// Inserting a node that already has a parent first removes it from there
/// (DOM "insert" step 7.1 / "adopt"), with the same disconnect reactions as
/// an explicit removal. Fragments are not moved themselves (their children
/// are), and a parentless node has nothing to leave.
fn enqueue_reactions_for_move(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let is_fragment = matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    if !is_fragment && crate::dom::parent_ptr(node).is_some() {
        enqueue_disconnected_reactions(registry, node);
    }
}

/// Enqueue `connectedCallback` reactions for a freshly-inserted subtree.
fn enqueue_connected_reactions(registry: &Rc<NodeRegistry>, inserted: &[NodePtr]) {
    enqueue_lifecycle_reactions(registry, inserted, LifecyclePhase::Connected);
}

/// Enqueue `disconnectedCallback` reactions for a subtree about to be removed.
/// Must be called *before* the subtree is detached.
fn enqueue_disconnected_reactions(registry: &Rc<NodeRegistry>, removed: &NodePtr) {
    enqueue_lifecycle_reactions(
        registry,
        std::slice::from_ref(removed),
        LifecyclePhase::Disconnected,
    );
}

/// Enqueue an `attributeChangedCallback` reaction for a single element if its
/// native definition observes `name` and has the callback. Unlike connect/
/// disconnect, this fires regardless of connectivity (it tracks upgraded custom
/// elements). Gated by `AURORA_NATIVE_CE_REACTIONS`.
fn enqueue_attribute_changed_reaction(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    name: &str,
    old_value: Option<String>,
    new_value: Option<String>,
) {
    if !registry.native_ce_reactions.get() {
        return;
    }
    let tag = match &*node.borrow() {
        Node::Element(el) => el.tag_name.clone(),
        _ => return,
    };
    let definition = match registry.ce_registry.lookup(&tag) {
        Some(definition) => definition,
        None => return,
    };
    if !definition.observed_attributes.contains(name) {
        return;
    }
    let id = registry.register(node.clone());
    if !matches!(
        registry.ce_registry.element_state(id),
        super::super::custom_elements::CeState::Custom
    ) {
        return;
    }
    if let Some(callback) = &definition.attribute_changed {
        registry.ce_registry.enqueue_attribute_changed(
            id,
            callback.clone(),
            name.to_string(),
            old_value,
            new_value,
        );
    }
}

fn node_ids(registry: &Rc<NodeRegistry>, nodes: &[NodePtr]) -> Vec<u32> {
    nodes
        .iter()
        .cloned()
        .map(|node| registry.register(node))
        .collect()
}

fn document_fragment_children(node: &NodePtr) -> Option<Vec<NodePtr>> {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name == "#document-fragment" => Some(el.children.clone()),
        _ => None,
    }
}

fn sync_removed_node_from_render_document(registry: &Rc<NodeRegistry>, node: &NodePtr) -> bool {
    if registry.has_render_mapping(node) {
        registry.sync_remove_child_from_render_document(node)
    } else {
        true
    }
}

fn sync_inserted_nodes_to_render_document(
    registry: &Rc<NodeRegistry>,
    parent: &NodePtr,
    nodes: &[NodePtr],
) -> bool {
    if !registry.has_render_document() {
        return true;
    }

    if needs_composed_sync(parent, nodes) {
        return registry.sync_children_to_render_document(parent);
    }

    let parent_is_mirrored = registry.has_render_mapping(parent);
    for node in nodes {
        if !sync_removed_node_from_render_document(registry, node) {
            return false;
        }
    }

    if !parent_is_mirrored {
        return true;
    }

    for node in nodes.iter().rev() {
        let anchor = next_render_mapped_sibling(registry, parent, node);
        if !registry.sync_insert_before_to_render_document(parent, node, anchor.as_ref()) {
            return false;
        }
    }
    true
}

fn needs_composed_sync(parent: &NodePtr, nodes: &[NodePtr]) -> bool {
    matches!(&*parent.borrow(), Node::Element(el) if el.shadow_root.is_some() || el.tag_name == "slot")
        || nodes.iter().any(contains_slot)
}

/// Whether `node` is or contains a slot of the tree it is in (not of a
/// shadow tree below it). Adding or removing one changes which light
/// children its host renders, so the incremental path cannot mirror it.
fn contains_slot(node: &NodePtr) -> bool {
    match &*node.borrow() {
        Node::Element(el) => el.tag_name == "slot" || el.children.iter().any(contains_slot),
        _ => false,
    }
}

fn next_render_mapped_sibling(
    registry: &Rc<NodeRegistry>,
    parent: &NodePtr,
    node: &NodePtr,
) -> Option<NodePtr> {
    let children = child_nodes(parent);
    let pos = children.iter().position(|child| Rc::ptr_eq(child, node))?;
    children
        .into_iter()
        .skip(pos + 1)
        .find(|child| registry.has_render_mapping(child))
}

fn child_nodes(node: &NodePtr) -> Vec<NodePtr> {
    match &*node.borrow() {
        Node::Element(el) => el.children.clone(),
        Node::Document { children, .. } => children.clone(),
        Node::Text(_) | Node::Comment(_) => Vec::new(),
    }
}

fn take_document_fragment_children(node: &NodePtr) -> Option<Vec<NodePtr>> {
    let mut borrow = node.borrow_mut();
    match &mut *borrow {
        Node::Element(el) if el.tag_name == "#document-fragment" => {
            Some(std::mem::take(&mut el.children))
        }
        _ => None,
    }
}

pub(crate) fn collect_text(node: &NodePtr) -> String {
    let b = node.borrow();
    match &*b {
        // Reading textContent directly on a Comment yields its data, but a
        // comment contributes nothing to an ancestor's aggregation (the
        // descendant walk below only descends through Text children).
        Node::Text(t) | Node::Comment(t) => t.content.clone(),
        Node::Element(el) => el
            .children
            .iter()
            .map(collect_descendant_text)
            .collect::<Vec<_>>()
            .join(""),
        Node::Document { children, .. } => children
            .iter()
            .map(collect_descendant_text)
            .collect::<Vec<_>>()
            .join(""),
    }
}

/// `textContent` aggregation for a child position: comments are skipped per
/// spec ("descendant Text nodes"), everything else recurses via `collect_text`.
fn collect_descendant_text(node: &NodePtr) -> String {
    if matches!(&*node.borrow(), Node::Comment(_)) {
        return String::new();
    }
    collect_text(node)
}

#[allow(dead_code)]
pub(crate) fn set_text_content(node: &NodePtr, text: &str) {
    match &mut *node.borrow_mut() {
        Node::Element(el) => el.children = vec![Node::text(text.to_string())],
        // Per spec, setting `textContent` on a Text node replaces its data.
        // Without this, writes to a text node (e.g. Polymer binding updates
        // rewriting `[[expr]]` annotations) were silently dropped. Comments
        // behave the same (character data).
        Node::Text(t) | Node::Comment(t) => t.content = text.to_string(),
        Node::Document { .. } => {}
    }
}

pub(crate) fn prepend_child_ptr(parent: &NodePtr, child: &NodePtr) {
    if let Some(children) = take_document_fragment_children(child) {
        for frag_child in children.into_iter().rev() {
            detach_from_parent(&frag_child);
            prepend_child_ptr(parent, &frag_child);
        }
        return;
    }
    detach_from_parent(child);
    let mut p = parent.borrow_mut();
    let kids: &mut Vec<NodePtr> = match &mut *p {
        Node::Element(el) => &mut el.children,
        Node::Document { children, .. } => children,
        _ => return,
    };
    kids.insert(0, child.clone());
    drop(p);
    crate::dom::set_parent(child, parent);
}

/// Remove `child` from its current parent's child list, if it has one.
///
/// Insertion is a *move* in the DOM: appending/inserting a node that already
/// lives somewhere first detaches it. Skipping this left the node parented in
/// two places at once (e.g. `fragment.appendChild(div.firstChild)` never emptied
/// the div), which spun YouTube's icon clear-and-rebuild loop forever.
fn detach_from_parent(child: &NodePtr) {
    let Some(parent) = crate::dom::parent_ptr(child) else {
        return;
    };
    let mut p = parent.borrow_mut();
    let kids: &mut Vec<NodePtr> = match &mut *p {
        Node::Element(el) => &mut el.children,
        Node::Document { children, .. } => children,
        _ => return,
    };
    kids.retain(|c| !Rc::ptr_eq(c, child));
}

pub(crate) fn append_child_ptr(parent: &NodePtr, child: &NodePtr) {
    if let Some(children) = take_document_fragment_children(child) {
        for frag_child in children {
            append_child_ptr(parent, &frag_child);
        }
        return;
    }
    detach_from_parent(child);
    let mut appended = false;
    if let Node::Element(el) = &mut *parent.borrow_mut() {
        el.children.push(child.clone());
        appended = true;
    } else if let Node::Document { children, .. } = &mut *parent.borrow_mut() {
        children.push(child.clone());
        appended = true;
    }
    if appended {
        crate::dom::set_parent(child, parent);
    }
}

pub(crate) fn insert_before_ptr(
    parent: &NodePtr,
    new_child: &NodePtr,
    ref_child: Option<&NodePtr>,
) {
    if let Some(children) = take_document_fragment_children(new_child) {
        for frag_child in children {
            insert_before_ptr(parent, &frag_child, ref_child);
        }
        return;
    }
    // Detach first (move semantics), then resolve the ref position so indices are
    // correct even when moving a node within its current parent.
    detach_from_parent(new_child);
    {
        let mut p = parent.borrow_mut();
        let kids: &mut Vec<NodePtr> = match &mut *p {
            Node::Element(el) => &mut el.children,
            Node::Document { children, .. } => children,
            _ => return,
        };
        match ref_child.and_then(|rc| kids.iter().position(|c| Rc::ptr_eq(c, rc))) {
            Some(pos) => kids.insert(pos, new_child.clone()),
            None => kids.push(new_child.clone()),
        }
    }
    crate::dom::set_parent(new_child, parent);
}

pub(crate) fn remove_child_ptr(parent: &NodePtr, child: &NodePtr) {
    let removed = {
        let mut p = parent.borrow_mut();
        let kids: &mut Vec<NodePtr> = match &mut *p {
            Node::Element(el) => &mut el.children,
            Node::Document { children, .. } => children,
            _ => return,
        };
        let before = kids.len();
        kids.retain(|c| !Rc::ptr_eq(c, child));
        kids.len() != before
    };
    if removed {
        crate::dom::clear_parent(child);
    }
}

pub(crate) fn replace_child_ptr(parent: &NodePtr, new_child: &NodePtr, old_child: &NodePtr) {
    if let Some(children) = take_document_fragment_children(new_child) {
        let mut replaced = false;
        {
            let mut p = parent.borrow_mut();
            let kids: &mut Vec<NodePtr> = match &mut *p {
                Node::Element(el) => &mut el.children,
                Node::Document { children, .. } => children,
                _ => return,
            };
            if let Some(pos) = kids.iter().position(|c| Rc::ptr_eq(c, old_child)) {
                kids.remove(pos);
                for (idx, frag_child) in children.into_iter().enumerate() {
                    kids.insert(pos + idx, frag_child.clone());
                    crate::dom::set_parent(&frag_child, parent);
                }
                replaced = true;
            }
        }
        if replaced {
            crate::dom::clear_parent(old_child);
        }
        return;
    }
    detach_from_parent(new_child);
    let replaced = {
        let mut p = parent.borrow_mut();
        let kids: &mut Vec<NodePtr> = match &mut *p {
            Node::Element(el) => &mut el.children,
            Node::Document { children, .. } => children,
            _ => return,
        };
        match kids.iter().position(|c| Rc::ptr_eq(c, old_child)) {
            Some(pos) => {
                kids[pos] = new_child.clone();
                true
            }
            None => false,
        }
    };
    if replaced {
        crate::dom::set_parent(new_child, parent);
        crate::dom::clear_parent(old_child);
    }
}

pub(crate) fn clone_node(node: &NodePtr, deep: bool) -> NodePtr {
    let cloned = {
        let b = node.borrow();
        match &*b {
            Node::Text(t) => Node::text(t.content.clone()),
            Node::Comment(t) => Node::comment(t.content.clone()),
            Node::Element(el) => {
                let children = if deep {
                    el.children.iter().map(|c| clone_node(c, true)).collect()
                } else {
                    vec![]
                };
                let cloned = Node::element_with_attributes(
                    el.tag_name.clone(),
                    el.attributes.clone(),
                    children,
                );
                // Template children live in a separate inert content fragment,
                // not in the element's regular child list. A deep clone must
                // clone that fragment as well; otherwise Polymer stamps an empty
                // template even though the source template is populated.
                if deep
                    && let Some(template_contents) = &el.template_contents
                    && let Node::Element(cloned_el) = &mut *cloned.borrow_mut()
                {
                    cloned_el.template_contents = Some(clone_node(template_contents, true));
                }
                cloned
            }
            Node::Document { children, mode } => {
                let children = if deep {
                    children.iter().map(|c| clone_node(c, true)).collect()
                } else {
                    vec![]
                };
                Node::document_with_mode(children, *mode)
            }
        }
    };
    if deep {
        crate::dom::reparent_subtree(&cloned);
    }
    cloned
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blitz_document::{BlitzDocument, MirrorMutationResult};
    use crate::identity::{Capability, Identity, IdentityKind};
    use crate::{dom::Node, html::Parser};
    use std::cell::RefCell;

    fn registry() -> Rc<NodeRegistry> {
        Rc::new(NodeRegistry::new())
    }

    fn test_identity() -> Identity {
        Identity::new(
            "did:aurora:test",
            "Aurora Test",
            IdentityKind::Agent,
            [Capability::ReadWorkspace, Capability::NetworkAccess],
        )
    }

    fn element_children(node: &NodePtr) -> Vec<NodePtr> {
        let Node::Element(el) = &*node.borrow() else {
            panic!("expected element");
        };
        el.children.clone()
    }

    fn find_element_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
        match &*node.borrow() {
            Node::Element(el) if el.attributes.get("id").is_some_and(|value| value == id) => {
                Some(node.clone())
            }
            Node::Element(el) => el
                .children
                .iter()
                .find_map(|child| find_element_by_id(child, id)),
            Node::Document { children, .. } => children
                .iter()
                .find_map(|child| find_element_by_id(child, id)),
            Node::Text(_) | Node::Comment(_) => None,
        }
    }

    #[test]
    fn dispatcher_applies_append_child_and_marks_dirty() {
        let registry = registry();
        let parent = Node::element("div", Vec::new());
        let child = Node::element("span", Vec::new());

        let result = apply_dom_mutation(
            &registry,
            DomMutation::AppendChild {
                parent: &parent,
                child: &child,
            },
        );

        assert_eq!(result.kind, DomMutationKind::AppendChild);
        assert!(result.render_synced);
        assert_eq!(element_children(&parent).len(), 1);
        assert!(Rc::ptr_eq(&element_children(&parent)[0], &child));
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_append_child_keeps_render_mirror_valid() {
        let registry = registry();
        let dom = Parser::new("<html><body><div id='parent'></div></body></html>").parse_document();
        crate::dom::reparent_subtree(&dom);
        let parent = find_element_by_id(&dom, "parent").expect("parent should exist");
        let render_doc = Rc::new(RefCell::new(
            BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
                .expect("render document should build"),
        ));
        registry.set_render_document(Some(render_doc.clone()));
        let child = Node::element("span", vec![Node::text("new")]);

        let result = apply_dom_mutation(
            &registry,
            DomMutation::AppendChild {
                parent: &parent,
                child: &child,
            },
        );

        assert!(result.render_synced);
        assert_eq!(registry.take_snapshot_rebuild_reason(), None);
        let trace = render_doc
            .borrow()
            .last_mirror_mutation_trace()
            .expect("append should record a mirror trace")
            .clone();
        assert_eq!(trace.op_name, "sync_insert_before");
        assert_eq!(trace.result, MirrorMutationResult::Succeeded);
    }

    #[test]
    fn dispatcher_append_child_moves_render_mirror_between_parents() {
        let registry = registry();
        let dom =
            Parser::new("<html><body><div id='a'><span id='m'>move</span></div><div id='b'></div></body></html>")
                .parse_document();
        crate::dom::reparent_subtree(&dom);
        let from = find_element_by_id(&dom, "a").expect("source parent should exist");
        let to = find_element_by_id(&dom, "b").expect("target parent should exist");
        let moved = find_element_by_id(&dom, "m").expect("moved child should exist");
        let render_doc = Rc::new(RefCell::new(
            BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
                .expect("render document should build"),
        ));
        registry.set_render_document(Some(render_doc.clone()));

        let result = apply_dom_mutation(
            &registry,
            DomMutation::AppendChild {
                parent: &to,
                child: &moved,
            },
        );

        assert!(result.render_synced);
        assert!(element_children(&from).is_empty());
        assert!(Rc::ptr_eq(&element_children(&to)[0], &moved));
        assert_eq!(registry.take_snapshot_rebuild_reason(), None);
        render_doc
            .borrow()
            .validate_mirror_integrity()
            .expect("move should leave the render mirror valid");
    }

    #[test]
    fn dispatcher_applies_insert_before() {
        let registry = registry();
        let first = Node::element("first", Vec::new());
        let second = Node::element("second", Vec::new());
        let parent = Node::element("div", vec![second.clone()]);
        crate::dom::reparent_subtree(&parent);

        let result = apply_dom_mutation(
            &registry,
            DomMutation::InsertBefore {
                parent: &parent,
                new_child: &first,
                ref_child: Some(&second),
            },
        );

        let children = element_children(&parent);
        assert_eq!(result.kind, DomMutationKind::InsertBefore);
        assert!(Rc::ptr_eq(&children[0], &first));
        assert!(Rc::ptr_eq(&children[1], &second));
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_insert_before_document_fragment_preserves_order() {
        let registry = registry();
        let first = Node::element("first", Vec::new());
        let second = Node::element("second", Vec::new());
        let anchor = Node::element("anchor", Vec::new());
        let fragment = Node::document_fragment(vec![first.clone(), second.clone()]);
        let parent = Node::element("div", vec![anchor.clone()]);
        crate::dom::reparent_subtree(&parent);

        let result = apply_dom_mutation(
            &registry,
            DomMutation::InsertBefore {
                parent: &parent,
                new_child: &fragment,
                ref_child: Some(&anchor),
            },
        );

        let children = element_children(&parent);
        assert_eq!(result.kind, DomMutationKind::InsertBefore);
        assert_eq!(children.len(), 3);
        assert!(Rc::ptr_eq(&children[0], &first));
        assert!(Rc::ptr_eq(&children[1], &second));
        assert!(Rc::ptr_eq(&children[2], &anchor));
        assert!(element_children(&fragment).is_empty());
    }

    #[test]
    fn dispatcher_applies_remove_child() {
        let registry = registry();
        let child = Node::element("span", Vec::new());
        let parent = Node::element("div", vec![child.clone()]);
        crate::dom::reparent_subtree(&parent);

        let result = apply_dom_mutation(
            &registry,
            DomMutation::RemoveChild {
                parent: &parent,
                child: &child,
            },
        );

        assert_eq!(result.kind, DomMutationKind::RemoveChild);
        assert!(element_children(&parent).is_empty());
        assert!(crate::dom::parent_ptr(&child).is_none());
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_applies_replace_child() {
        let registry = registry();
        let old_child = Node::element("old", Vec::new());
        let new_child = Node::element("new", Vec::new());
        let parent = Node::element("div", vec![old_child.clone()]);
        crate::dom::reparent_subtree(&parent);

        let result = apply_dom_mutation(
            &registry,
            DomMutation::ReplaceChild {
                parent: &parent,
                new_child: &new_child,
                old_child: &old_child,
            },
        );

        let children = element_children(&parent);
        assert_eq!(result.kind, DomMutationKind::ReplaceChild);
        assert_eq!(children.len(), 1);
        assert!(Rc::ptr_eq(&children[0], &new_child));
        assert!(crate::dom::parent_ptr(&old_child).is_none());
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_applies_set_attribute_and_marks_dirty() {
        let registry = registry();
        let node = Node::element("div", Vec::new());

        let result = apply_dom_mutation(
            &registry,
            DomMutation::SetAttribute {
                node: &node,
                name: "data-state",
                value: "ready",
            },
        );

        let Node::Element(el) = &*node.borrow() else {
            panic!("expected element");
        };
        assert_eq!(result.kind, DomMutationKind::SetAttribute);
        assert!(result.changed);
        assert_eq!(
            el.attributes.get("data-state").map(String::as_str),
            Some("ready")
        );
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_applies_remove_attribute_and_marks_dirty() {
        let registry = registry();
        let node = Node::element_with_attributes(
            "div",
            std::collections::BTreeMap::from([("data-state".to_string(), "ready".to_string())]),
            Vec::new(),
        );

        let result = apply_dom_mutation(
            &registry,
            DomMutation::RemoveAttribute {
                node: &node,
                name: "data-state",
            },
        );

        let Node::Element(el) = &*node.borrow() else {
            panic!("expected element");
        };
        assert_eq!(result.kind, DomMutationKind::RemoveAttribute);
        assert!(result.changed);
        assert!(!el.attributes.contains_key("data-state"));
        assert!(registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_attribute_mutation_ignores_non_elements() {
        let registry = registry();
        let node = Node::text("hello");

        let result = apply_dom_mutation(
            &registry,
            DomMutation::SetAttribute {
                node: &node,
                name: "data-state",
                value: "ready",
            },
        );

        assert_eq!(result.kind, DomMutationKind::SetAttribute);
        assert!(!result.changed);
        assert!(!registry.has_dirty_bits());
    }

    #[test]
    fn dispatcher_schedules_rebuild_when_render_sync_fails() {
        let registry = registry();
        let identity = test_identity();
        let render_dom =
            crate::html::Parser::new("<html><body><div id='parent'></div></body></html>").parse_document();
        crate::dom::reparent_subtree(&render_dom);
        *registry.document.borrow_mut() = Some(render_dom.clone());
        let render_doc = crate::blitz_document::BlitzDocument::try_from_dom(
            &render_dom,
            None,
            &identity,
            800,
            600,
        )
        .expect("render document should build");
        registry.set_render_document(Some(Rc::new(RefCell::new(render_doc))));

        let node = Node::element("div", Vec::new());
        // Simulate a genuinely missing mapping on a connected node.
        let parent = find_element_by_id(&render_dom, "parent").unwrap();
        append_child_ptr(&parent, &node);
        let result = apply_dom_mutation(
            &registry,
            DomMutation::SetAttribute {
                node: &node,
                name: "data-state",
                value: "ready",
            },
        );

        assert_eq!(result.kind, DomMutationKind::SetAttribute);
        assert!(!result.render_synced);
        assert_eq!(
            registry.take_snapshot_rebuild_reason(),
            Some(SnapshotRebuildReason::SyncOperationFailed)
        );
    }
}

/// True when `child` is the `<template>` content fragment (or an extracted
/// template-info content fragment) retained by `parent`.
pub(crate) fn is_template_content_link(parent: &NodePtr, child: &NodePtr) -> bool {
    let child_is_fragment =
        matches!(&*child.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    match &*parent.borrow() {
        Node::Element(el) => {
            el.template_contents
                .as_ref()
                .is_some_and(|tc| Rc::ptr_eq(tc, child))
                || (child_is_fragment && el.tag_name.eq_ignore_ascii_case("template"))
        }
        _ => false,
    }
}

/// Whether `node` sits inside an inert `<template>` content fragment.
pub(crate) fn is_in_template_contents(node: &NodePtr) -> bool {
    let mut current = node.clone();
    for _ in 0..100_000 {
        let Some(parent) = crate::dom::parent_ptr(&current) else {
            return false;
        };
        if is_template_content_link(&parent, &current) {
            return true;
        }
        current = parent;
    }
    false
}

/// Whether `node` is reachable from `document` by walking parent pointers.
///
/// Walks the authoritative parent back-pointers directly. A registered shadow
/// root deliberately is not in its host's light `children` list, so the normal
/// `find_parent` relation (which implements `parentNode`) must not be used for
/// connectivity across that boundary. Stops at `<template>` content boundaries,
/// since template contents belong to an inert fragment and are never connected.
pub(crate) fn is_connected_to(document: &NodePtr, node: &NodePtr) -> bool {
    let mut current = node.clone();
    // Bounded to guard against a cycle introduced by a stale parent pointer.
    for _ in 0..100_000 {
        if Rc::ptr_eq(&current, document) {
            return true;
        }
        match crate::dom::parent_ptr(&current) {
            Some(parent) => {
                if is_template_content_link(&parent, &current) {
                    return false;
                }
                current = parent;
            }
            None => return false,
        }
    }
    false
}

pub(crate) fn contains_ptr(parent: &NodePtr, other: &NodePtr) -> bool {
    if Rc::ptr_eq(parent, other) {
        return true;
    }
    // Borrow and recurse by reference; cloning the children `Vec` at every level
    // turned descendant checks into an allocation-heavy hot path. Children are
    // distinct `RefCell`s, so holding `parent`'s borrow across the recursion is
    // safe for an (acyclic) DOM tree.
    let borrow = parent.borrow();
    let kids: &[NodePtr] = match &*borrow {
        Node::Element(el) => &el.children,
        Node::Document { children, .. } => children,
        _ => return false,
    };
    kids.iter().any(|child| contains_ptr(child, other))
}
