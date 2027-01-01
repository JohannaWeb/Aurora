//! Copies nodes from the document of one page to that of another.

use std::collections::BTreeMap;

use blitz_dom::node::SpecialElementData;
use blitz_dom::{BaseDocument, NodeData, NodeId};

use super::trees::make_element;

/// Copies whole trees, in which each node comes after its parent. Returns the
/// copies in the same order; the tops of the trees have no parent.
pub(super) fn copy(
    from: &BaseDocument,
    trees: &[NodeId],
    to: &mut BaseDocument,
    to_is_rendered: bool,
) -> Vec<NodeId> {
    let nodes = trees.iter().filter_map(|id| from.get_node(*id));
    let mut copies = BTreeMap::new();
    let mut order = Vec::with_capacity(trees.len());
    for node in nodes.clone() {
        let copy = match &node.data {
            // What the document knows about an element is not for another one
            NodeData::Element(element) => {
                let attributes = element.attrs.to_vec();
                make_element(to, element.name.clone(), attributes, to_is_rendered)
            }
            data => to.create_node(data.clone()),
        };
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
        if node.is_shadow_root() {
            let sheets = from.adopted_stylesheets(Some(node.id));
            to.adopt_stylesheets(Some(*copy), sheets);
            continue;
        }
        let (Some(element), Some(target)) = (node.element_data(), target.element_data_mut()) else {
            continue;
        };
        target.shadow_root = copy_of(element.shadow_root);
        target.template_contents = copy_of(element.template_contents);
        // Somebody may have clicked it, which is not in its attributes
        if let Some(checked) = element.checkbox_input_checked() {
            target.special_data = SpecialElementData::CheckboxInput(checked);
            target.set_checkbox_input_checked(checked);
        }
        if element.is_defined() != target.is_defined() {
            to.mutate()
                .set_custom_element_defined(*copy, element.is_defined());
        }
    }
    order
}
