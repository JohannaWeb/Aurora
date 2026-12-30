//! Finding nodes by id, tag, class and parent.

use markup5ever::QualName;

use crate::dom::{AttributeList, NodePtr};

pub(crate) fn find_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    node.subtree().find(|node| {
        node.read_attributes(|it| it.value_of("id").is_some_and(|it| it == id)) == Some(true)
    })
}

pub(crate) fn collect_by_tag(node: &NodePtr, tag: &str, out: &mut Vec<NodePtr>) {
    let matches = |name: &QualName| tag == "*" || (*name.local).eq_ignore_ascii_case(tag);
    out.extend(
        node.subtree()
            .filter(|node| node.read_name(matches) == Some(true)),
    );
}

#[allow(dead_code)]
pub(crate) fn collect_by_class(node: &NodePtr, class: &str, out: &mut Vec<NodePtr>) {
    let has_class = |node: &NodePtr| {
        let classes = node.attribute("class").unwrap_or_default();
        classes.split_whitespace().any(|it| it == class)
    };
    out.extend(node.subtree().filter(has_class));
}
