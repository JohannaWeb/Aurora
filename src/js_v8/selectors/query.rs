//! Finding nodes by id, tag, class and parent.

use crate::dom::{Node, NodePtr};
use std::rc::Rc;

pub(crate) fn find_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    let b = node.borrow();
    match &*b {
        Node::Element(el) => {
            if el.attributes.get("id").map(|s| s.as_str()) == Some(id) {
                drop(b);
                return Some(node.clone());
            }
            for c in &el.children {
                if let Some(found) = find_by_id(c, id) {
                    return Some(found);
                }
            }
            None
        }
        Node::Document { children, .. } => {
            for c in children {
                if let Some(found) = find_by_id(c, id) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn collect_by_tag(node: &NodePtr, tag: &str, out: &mut Vec<NodePtr>) {
    let b = node.borrow();
    match &*b {
        Node::Element(el) => {
            if tag == "*" || el.tag_name.eq_ignore_ascii_case(tag) {
                out.push(node.clone());
            }
            for c in &el.children {
                collect_by_tag(c, tag, out);
            }
        }
        Node::Document { children, .. } => {
            for c in children {
                collect_by_tag(c, tag, out);
            }
        }
        _ => {}
    }
}

#[allow(dead_code)]
pub(crate) fn collect_by_class(node: &NodePtr, class: &str, out: &mut Vec<NodePtr>) {
    let b = node.borrow();
    match &*b {
        Node::Element(el) => {
            if let Some(cls) = el.attributes.get("class")
                && cls.split_whitespace().any(|c| c == class)
            {
                out.push(node.clone());
            }
            for c in &el.children {
                collect_by_class(c, class, out);
            }
        }
        Node::Document { children, .. } => {
            for c in children {
                collect_by_class(c, class, out);
            }
        }
        _ => {}
    }
}

pub(crate) fn find_parent(root: &NodePtr, target: &NodePtr) -> Option<NodePtr> {
    // The parent back-pointer is authoritative: the runtime links the initial
    // tree and the mutation primitives maintain it, so `None` means `target` has
    // no parent (e.g. a freshly created, not-yet-attached node) and we must NOT
    // fall back to an O(N) document scan — that scan, run per `isConnected`
    // check on detached nodes during boot, was the quadratic hot spot.
    let parent = crate::dom::parent_ptr(target)?;
    if is_direct_child(&parent, target) {
        return Some(parent);
    }
    // A shadow root (and a template's content fragment) is retained on its host
    // via a dedicated field — `el.shadow_root` / `el.template_contents` — and is
    // intentionally absent from the light `children` list. Its back-pointer is
    // still authoritative; treating it as "stale" here would `clear_parent` the
    // host link that connectivity (`isConnected`) and the `.host` accessor rely
    // on. Honor it without scanning.
    if is_retained_subtree_root(&parent, target) {
        return Some(parent);
    }
    // Safety net: the pointer is set but no longer lists `target` (a move that
    // missed a maintenance site). Scan once and repair so we self-correct.
    let found = find_parent_scan(root, target);
    match &found {
        Some(parent) => crate::dom::set_parent(target, parent),
        None => crate::dom::clear_parent(target),
    }
    found
}

/// True when `target` is `parent`'s shadow root or template content fragment —
/// retained via a dedicated field rather than the light `children` list, but a
/// legitimate (non-stale) parent relationship.
fn is_retained_subtree_root(parent: &NodePtr, target: &NodePtr) -> bool {
    let target_is_fragment =
        matches!(&*target.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    match &*parent.borrow() {
        Node::Element(el) => {
            el.shadow_root
                .as_ref()
                .is_some_and(|root| Rc::ptr_eq(root, target))
                || el
                    .template_contents
                    .as_ref()
                    .is_some_and(|content| Rc::ptr_eq(content, target))
                || (target_is_fragment && el.tag_name.eq_ignore_ascii_case("template"))
        }
        _ => false,
    }
}

fn is_direct_child(parent: &NodePtr, target: &NodePtr) -> bool {
    let borrow = parent.borrow();
    let kids: &[NodePtr] = match &*borrow {
        Node::Document { children, .. } => children,
        Node::Element(el) => &el.children,
        _ => return false,
    };
    kids.iter().any(|child| Rc::ptr_eq(child, target))
}

fn find_parent_scan(root: &NodePtr, target: &NodePtr) -> Option<NodePtr> {
    let kids: Vec<NodePtr> = match &*root.borrow() {
        Node::Document { children, .. } => children.clone(),
        Node::Element(el) => el.children.clone(),
        _ => return None,
    };
    for child in &kids {
        if Rc::ptr_eq(child, target) {
            return Some(root.clone());
        }
        if let Some(found) = find_parent_scan(child, target) {
            return Some(found);
        }
    }
    if let Node::Element(el) = &*root.borrow()
        && let Some(content) = &el.template_contents
    {
        if Rc::ptr_eq(content, target) {
            return Some(root.clone());
        }
        if let Some(found) = find_parent_scan(content, target) {
            return Some(found);
        }
    }
    None
}
