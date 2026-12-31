use crate::dom::{Attributes, Node, NodeKind, NodePtr, edit};
use crate::js_v8::registry::NodeRegistry;

/// <https://dom.spec.whatwg.org/#dom-node-textcontent>, "" where that is null.
pub(crate) fn collect_text(node: &NodePtr) -> String {
    match node.kind() {
        NodeKind::Text | NodeKind::Comment => node.read_data(str::to_string).unwrap_or_default(),
        NodeKind::Attr => node.attr().map_or_else(String::new, |it| it.value),
        _ => node.subtree().filter_map(|node| node.text()).collect(),
    }
}

/// <https://dom.spec.whatwg.org/#concept-node-clone>
pub(crate) fn clone_node(node: &NodePtr, deep: bool) -> NodePtr {
    let clone_all = |nodes: &[NodePtr]| nodes.iter().map(|it| clone_node(it, true)).collect();
    let children = if deep {
        node.read_children(clone_all)
    } else {
        Vec::new()
    };
    if let Some(mode) = node.document_mode() {
        return Node::document_with_mode(children, mode);
    }
    if let Some(attribute) = node.attr() {
        return Node::attr(attribute);
    }
    if node.is_fragment() {
        return Node::document_fragment(children);
    }
    if let Some(doctype) = node.doctype() {
        return Node::doctype(doctype);
    }
    let Some(name) = node.name() else {
        let data = node.read_data(str::to_string).unwrap_or_default();
        return match node.kind() {
            NodeKind::Comment => Node::comment(data),
            _ => Node::text(data),
        };
    };
    let attributes = node.read_attributes(|it| Attributes::from(it));
    let attributes = attributes.unwrap_or_default();
    let cloned = Node::element_named(name, attributes, children);
    // The contents of a template are not among its children
    if let Some(contents) = node.template_contents().filter(|_| deep) {
        edit::set_template_contents(&cloned, clone_node(&contents, true));
    }
    cloned
}

/// True when `child` is the `<template>` content fragment (or an extracted
/// template-info content fragment) retained by `parent`.
pub(crate) fn is_template_content_link(parent: &NodePtr, child: &NodePtr) -> bool {
    parent.template_contents().as_ref() == Some(child)
        || (child.is_fragment() && parent.is_tag("template"))
}

/// Whether `node` sits inside an inert `<template>` content fragment.
pub(crate) fn is_in_template_contents(node: &NodePtr) -> bool {
    let mut current = node.clone();
    for _ in 0..100_000 {
        let Some(parent) = current.parent() else {
            return false;
        };
        if is_template_content_link(&parent, &current) {
            return true;
        }
        current = parent;
    }
    false
}

/// The document `node` is in the tree of, through shadow trees, but not from the
/// contents of a template.
pub(crate) fn document_of(node: &NodePtr) -> Option<NodePtr> {
    let mut current = node.clone();
    // Bounded like `is_connected_to`.
    for _ in 0..100_000 {
        if current.is_document() {
            return Some(current);
        }
        let parent = current.parent()?;
        if is_template_content_link(&parent, &current) {
            return None;
        }
        current = parent;
    }
    None
}

/// Whether `node` is somewhere nothing loads or runs: in the contents of a
/// template, or in a document that script made (see `dom_implementation`).
pub(crate) fn is_inert(registry: &NodeRegistry, node: &NodePtr) -> bool {
    is_in_template_contents(node)
        || document_of(node).is_some_and(|document| !registry.is_page(&document))
}

/// Whether `node` is reachable from `document` by walking parent pointers.
///
/// Goes on from a shadow root to its host, unlike `parentNode`. Stops at
/// `<template>` content boundaries, since template contents belong to an inert
/// fragment and are never connected.
pub(crate) fn is_connected_to(document: &NodePtr, node: &NodePtr) -> bool {
    let mut current = node.clone();
    // Bounded to guard against a cycle introduced by a stale parent pointer.
    for _ in 0..100_000 {
        if current == *document {
            return true;
        }
        match current.parent() {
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
        if candidate == *ancestor {
            return true;
        }
        // The pointer of a shadow root and of a template's contents leads to
        // their host, in another tree.
        current = candidate.parent().filter(|_| !candidate.is_fragment());
    }
    false
}
