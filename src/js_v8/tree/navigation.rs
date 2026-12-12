use super::*;

pub(crate) fn first_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    let borrowed = node.borrow();
    let kids: &[NodePtr] = match &*borrowed {
        Node::Element(el) => &el.children,
        Node::Document { children, .. } => children,
        _ => return None,
    };
    kids.iter()
        .find(|kid| !elements_only || matches!(&*kid.borrow(), Node::Element(_)))
        .cloned()
}

pub(crate) fn last_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    let borrowed = node.borrow();
    let kids: &[NodePtr] = match &*borrowed {
        Node::Element(el) => &el.children,
        Node::Document { children, .. } => children,
        _ => return None,
    };
    kids.iter()
        .rev()
        .find(|kid| !elements_only || matches!(&*kid.borrow(), Node::Element(_)))
        .cloned()
}
