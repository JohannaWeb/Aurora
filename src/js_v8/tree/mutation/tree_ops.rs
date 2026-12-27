use crate::dom::{Node, NodePtr, edit};
use std::rc::Rc;

pub(crate) fn collect_text(node: &NodePtr) -> String {
    let b = node.borrow();
    match &*b {
        // Reading textContent directly on a Comment yields its data, but a
        // comment contributes nothing to an ancestor's aggregation (the
        // descendant walk below only descends through Text children).
        Node::Text(t) | Node::Comment(t) => t.content.clone(),
        Node::Attr(attr) => attr.attribute().value().to_string(),
        Node::Element(el) => el
            .children
            .iter()
            .map(collect_descendant_text)
            .collect::<Vec<_>>()
            .join(""),
        Node::Document { children, .. } => children
            .iter()
            .map(collect_descendant_text)
            .collect::<Vec<_>>()
            .join(""),
    }
}

/// `textContent` aggregation for a child position: comments are skipped per
/// spec ("descendant Text nodes"), everything else recurses via `collect_text`.
fn collect_descendant_text(node: &NodePtr) -> String {
    if matches!(&*node.borrow(), Node::Comment(_)) {
        return String::new();
    }
    collect_text(node)
}

/// Clone `node` (optionally deep), linking each newly created parent-child edge
/// once during construction instead of re-walking subtrees at every recursion level.
pub(crate) fn clone_node(node: &NodePtr, deep: bool) -> NodePtr {
    let b = node.borrow();
    match &*b {
        Node::Text(t) => Node::text(t.content.clone()),
        Node::Comment(t) => Node::comment(t.content.clone()),
        Node::Attr(attr) => crate::js_v8::attr_nodes::detached(attr.attribute()),
        Node::Element(el) => {
            let children: Vec<NodePtr> = if deep {
                el.children.iter().map(|c| clone_node(c, true)).collect()
            } else {
                Vec::new()
            };
            let cloned =
                Node::element_with_attributes(el.tag_name.clone(), el.attributes.clone(), children);
            // Template children live in a separate inert content fragment,
            // not in the element's regular child list. A deep clone must
            // clone that fragment as well; otherwise Polymer stamps an empty
            // template even though the source template is populated.
            if deep && let Some(template_contents) = &el.template_contents {
                edit::set_template_contents(&cloned, clone_node(template_contents, true));
            }
            cloned
        }
        Node::Document { children, mode } => {
            let cloned_children: Vec<NodePtr> = if deep {
                children.iter().map(|c| clone_node(c, true)).collect()
            } else {
                Vec::new()
            };
            let cloned = Node::document_with_mode(cloned_children.clone(), *mode);
            for child in &cloned_children {
                crate::dom::set_parent(child, &cloned);
            }
            cloned
        }
    }
}

/// True when `child` is the `<template>` content fragment (or an extracted
/// template-info content fragment) retained by `parent`.
pub(crate) fn is_template_content_link(parent: &NodePtr, child: &NodePtr) -> bool {
    let child_is_fragment =
        matches!(&*child.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    match &*parent.borrow() {
        Node::Element(el) => {
            el.template_contents
                .as_ref()
                .is_some_and(|tc| Rc::ptr_eq(tc, child))
                || (child_is_fragment && el.tag_name.eq_ignore_ascii_case("template"))
        }
        _ => false,
    }
}

/// Whether `node` sits inside an inert `<template>` content fragment.
pub(crate) fn is_in_template_contents(node: &NodePtr) -> bool {
    let mut current = node.clone();
    for _ in 0..100_000 {
        let Some(parent) = crate::dom::parent_ptr(&current) else {
            return false;
        };
        if is_template_content_link(&parent, &current) {
            return true;
        }
        current = parent;
    }
    false
}

/// Whether `node` is reachable from `document` by walking parent pointers.
///
/// Walks the authoritative parent back-pointers directly. A registered shadow
/// root deliberately is not in its host's light `children` list, so the normal
/// `find_parent` relation (which implements `parentNode`) must not be used for
/// connectivity across that boundary. Stops at `<template>` content boundaries,
/// since template contents belong to an inert fragment and are never connected.
pub(crate) fn is_connected_to(document: &NodePtr, node: &NodePtr) -> bool {
    let mut current = node.clone();
    // Bounded to guard against a cycle introduced by a stale parent pointer.
    for _ in 0..100_000 {
        if Rc::ptr_eq(&current, document) {
            return true;
        }
        match crate::dom::parent_ptr(&current) {
            Some(parent) => {
                if is_template_content_link(&parent, &current) {
                    return false;
                }
                current = parent;
            }
            None => return false,
        }
    }
    false
}

/// <https://dom.spec.whatwg.org/#concept-tree-inclusive-ancestor>
pub(crate) fn is_inclusive_ancestor(ancestor: &NodePtr, node: &NodePtr) -> bool {
    let mut current = Some(node.clone());
    while let Some(candidate) = current {
        if Rc::ptr_eq(&candidate, ancestor) {
            return true;
        }
        // The pointer of a shadow root and of a template's contents leads to
        // their host, in another tree.
        current = match &*candidate.borrow() {
            Node::Element(el) if el.tag_name == "#document-fragment" => None,
            _ => crate::dom::parent_ptr(&candidate),
        };
    }
    false
}
