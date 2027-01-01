use super::*;

pub(crate) fn first_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    let mut children = (0..node.child_count()).filter_map(|index| node.child(index));
    children.find(|it| !elements_only || it.is_element())
}

pub(crate) fn last_child(node: &NodePtr, elements_only: bool) -> Option<NodePtr> {
    let mut children = (0..node.child_count())
        .rev()
        .filter_map(|it| node.child(it));
    children.find(|it| !elements_only || it.is_element())
}
