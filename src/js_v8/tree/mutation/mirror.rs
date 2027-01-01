use crate::dom::NodePtr;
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
    node.is_fragment().then(|| node.children())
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

fn next_render_mapped_sibling(
    registry: &Rc<NodeRegistry>,
    parent: &NodePtr,
    node: &NodePtr,
) -> Option<NodePtr> {
    let after = node.index()? + 1..parent.child_count();
    let mut siblings = after.filter_map(|index| parent.child(index));
    siblings.find(|sibling| registry.has_render_mapping(sibling))
}
