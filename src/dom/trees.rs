//! Trees of nodes as they are kept, with the shadow trees and the contents of
//! templates in them. None of it recurses, so that a deep tree is no problem.

use std::collections::HashSet;

use blitz_dom::node::NodeFlags;
use blitz_dom::{BaseDocument, ElementData, Node, NodeData, NodeId, QualName};

use crate::blitz_document::catch_stylo_panic;

use super::{Attribute, AttributeExt};

/// The tops of the trees that are not shown, as [`tree_root`] has them.
pub(super) fn loose_roots(document: &BaseDocument) -> Vec<NodeId> {
    let root = document.root_node().id;
    let nodes = document.tree().iter().map(|(_, node)| node);
    nodes
        .filter(|node| node.id != root && !node.is_anonymous())
        .filter(|node| is_tree_root(document, node))
        .map(|node| node.id)
        .collect()
}

fn is_tree_root(document: &BaseDocument, node: &Node) -> bool {
    let Some(parent) = node.parent.and_then(|id| document.get_node(id)) else {
        return true;
    };
    // Some fragments only know a template, which has other contents
    let contents = parent.element_data().and_then(|it| it.template_contents);
    matches!(node.data, NodeData::Fragment) && contents != Some(node.id)
}

/// Makes an element. One that is going to be styled needs its `style` parsed.
pub(super) fn make_element(
    document: &mut BaseDocument,
    name: QualName,
    attributes: Vec<Attribute>,
    is_rendered: bool,
) -> NodeId {
    let style = attributes.iter().find(|it| it.is(None, "style"));
    let style = style.filter(|_| is_rendered).cloned();
    let element = ElementData::new(name, attributes);
    let id = document.create_node(NodeData::Element(Box::new(element)));
    if let Some(style) = style {
        // A style that can't be read must not keep the element from being made
        catch_stylo_panic("reading a style attribute", || {
            document
                .mutate()
                .set_attribute(id, style.name, &style.value);
        });
    }
    id
}

/// The top of the tree `id` is in, with shadow trees and the contents of
/// templates as part of the tree of the element that has them. `None` if the way
/// there leads past a node in `seen`; those on the way are added to it.
pub(super) fn tree_root<'a>(
    document: &'a BaseDocument,
    id: NodeId,
    seen: &mut HashSet<NodeId>,
) -> Option<&'a Node> {
    let mut node = document.get_node(id)?;
    while seen.insert(node.id) {
        if is_tree_root(document, node) {
            return Some(node);
        }
        node = document.get_node(node.parent?)?;
    }
    None
}

/// `root` and all nodes that go wherever it goes, each after its parent.
pub(super) fn whole_tree(document: &BaseDocument, root: NodeId) -> Vec<NodeId> {
    let mut tree = Vec::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        let Some(node) = document.get_node(id) else {
            continue;
        };
        tree.push(id);
        pending.extend(node.children.iter().rev());
        pending.extend(node.shadow_root_id());
        pending.extend(node.element_data().and_then(|it| it.template_contents));
    }
    tree
}

/// Frees the nodes of whole trees one by one, so that a deep one is no problem.
pub(super) fn free(document: &mut BaseDocument, nodes: &[NodeId]) {
    for id in nodes {
        let Some(node) = document.get_node_mut(*id) else {
            continue;
        };
        node.parent = None;
        node.children.clear();
        if let Some(element) = node.element_data_mut() {
            element.shadow_root = None;
            element.template_contents = None;
        }
    }
    let mut mutator = document.mutate();
    for id in nodes {
        mutator.remove_and_drop_node(*id);
    }
}

/// Notes whether `root` and everything below it is shown.
pub(super) fn set_shown(document: &mut BaseDocument, root: NodeId, shown: bool) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        let Some(node) = document.get_node_mut(id) else {
            continue;
        };
        node.flags.set(NodeFlags::IS_IN_DOCUMENT, shown);
        pending.extend(node.children.iter());
        pending.extend(node.shadow_root_id());
    }
}
