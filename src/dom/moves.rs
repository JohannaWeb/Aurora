//! Copies nodes from the document of one page to that of another.

use std::collections::BTreeMap;

use blitz_dom::{BaseDocument, ElementData, NodeData, NodeId};

/// Copies `tree`, in which each node comes after its parent and the first is
/// the root. Returns the copies in the same order.
pub(super) fn copy(from: &BaseDocument, tree: &[NodeId], to: &mut BaseDocument) -> Vec<NodeId> {
    let nodes = tree.iter().filter_map(|id| from.get_node(*id));
    let mut copies = BTreeMap::new();
    let mut order = Vec::with_capacity(tree.len());
    for node in nodes.clone() {
        let data = match &node.data {
            // What the document knows about an element is not for another one
            NodeData::Element(element) => {
                let attributes = element.attrs.to_vec();
                NodeData::Element(Box::new(ElementData::new(element.name.clone(), attributes)))
            }
            data => data.clone(),
        };
        let copy = to.create_node(data);
        copies.insert(node.id, copy);
        order.push(copy);
    }
    let copy_of = |id: Option<NodeId>| copies.get(&id?).copied();
    for (node, copy) in nodes.zip(&order) {
        let Some(target) = to.get_node_mut(*copy) else {
            continue;
        };
        target.parent = copy_of(node.parent);
        target.children = node
            .children
            .iter()
            .filter_map(|id| copy_of(Some(*id)))
            .collect();
        let (Some(element), Some(target)) = (node.element_data(), target.element_data_mut()) else {
            continue;
        };
        target.shadow_root = copy_of(element.shadow_root);
        target.template_contents = copy_of(element.template_contents);
        if element.is_defined() != target.is_defined() {
            to.mutate()
                .set_custom_element_defined(*copy, element.is_defined());
        }
    }
    order
}
