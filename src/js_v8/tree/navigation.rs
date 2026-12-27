use super::*;

pub(crate) fn first_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    node.read_children(|children| {
        let mut children = children.iter();
        children
            .find(|it| !elements_only || it.is_element())
            .cloned()
    })
}

pub(crate) fn last_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    node.read_children(|children| {
        let mut children = children.iter().rev();
        children
            .find(|it| !elements_only || it.is_element())
            .cloned()
    })
}
