//! Finding nodes by id, tag, class and parent.

use markup5ever::QualName;

use crate::dom::{Attribute, AttributeList, NodePtr, may_be_named};

pub(crate) fn find_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    // Script often asks for what isn't there
    if !may_be_named(id) {
        return None;
    }
    let has_id = |attributes: &[Attribute]| attributes.value_of("id").is_some_and(|it| it == id);
    let mut found = node.subtree().elements(|_, it| has_id(it));
    found.next()
}

pub(crate) fn collect_by_tag(node: &NodePtr, tag: &str, out: &mut Vec<NodePtr>) {
    let matches = |name: &QualName| tag == "*" || (*name.local).eq_ignore_ascii_case(tag);
    out.extend(node.subtree().elements(|name, _| matches(name)));
}

#[allow(dead_code)]
pub(crate) fn collect_by_class(node: &NodePtr, class: &str, out: &mut Vec<NodePtr>) {
    let has_class = |attributes: &[Attribute]| {
        let classes = attributes.value_of("class");
        classes.is_some_and(|it| it.split_whitespace().any(|it| it == class))
    };
    out.extend(node.subtree().elements(|_, it| has_class(it)));
}
