use crate::dom::{Node, NodePtr};
use crate::js_v8::registry::NodeRegistry;
use std::rc::Rc;

pub(super) fn insertion_nodes(node: &NodePtr) -> Vec<NodePtr> {
    document_fragment_children(node).unwrap_or_else(|| vec![node.clone()])
}

pub(super) fn node_ids(registry: &Rc<NodeRegistry>, nodes: &[NodePtr]) -> Vec<u32> {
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

pub(super) fn sync_removed_node_from_render_document(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
) -> bool {
    if registry.has_render_mapping(node) {
        registry.sync_remove_child_from_render_document(node)
    } else {
        true
    }
}

pub(super) fn sync_inserted_nodes_to_render_document(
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

pub(super) fn needs_composed_sync(parent: &NodePtr, nodes: &[NodePtr]) -> bool {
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
        Node::Text(_) | Node::Comment(_) | Node::Attr(_) => Vec::new(),
    }
}
