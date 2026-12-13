//! `<link rel="stylesheet">` loads that page script can observe (`load`/`error`
//! events).
//!
//! Blitz fetches and applies mirrored `<link rel="stylesheet" href="...">`
//! stylesheets through `AuroraNetProvider`. This tracks script-inserted or
//! script-mutated connected stylesheet links through the same shared resource
//! cache so the bytes are fetched once and a trusted `load` or `error` event is
//! fired at the `<link>` element when the fetch completes.
//! <https://html.spec.whatwg.org/multipage/links.html#link-type-stylesheet>

use super::registry::NodeRegistry;
use super::tree::mutation::is_connected_to;
use crate::blitz_document::StylesheetLoad;
use crate::dom::{Node, NodePtr};
use std::rc::Rc;

pub(super) struct LinkState {
    node: NodePtr,
    pending: Option<StylesheetLoad>,
    last_href: Option<String>,
}

fn is_link(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name.eq_ignore_ascii_case("link"))
}

fn stylesheet_href(node: &NodePtr) -> Option<String> {
    let Node::Element(el) = &*node.borrow() else {
        return None;
    };
    if !el.tag_name.eq_ignore_ascii_case("link") || el.attributes.contains_key("disabled") {
        return None;
    }
    let rel = el.attributes.get("rel")?;
    if !rel
        .split_ascii_whitespace()
        .any(|token| token.eq_ignore_ascii_case("stylesheet"))
    {
        return None;
    }
    el.attributes
        .get("href")
        .filter(|href| !href.is_empty())
        .cloned()
}

/// Call after inserting `roots`: starts tracking connected stylesheet links in
/// the inserted subtrees.
pub(super) fn inserted(registry: &Rc<NodeRegistry>, roots: &[NodePtr]) {
    let mut stack: Vec<NodePtr> = roots.iter().rev().cloned().collect();
    while let Some(node) = stack.pop() {
        if is_link(&node) {
            maybe_start(registry, &node, true);
        }
        if let Node::Element(el) = &*node.borrow() {
            stack.extend(el.shadow_root.iter().cloned());
            stack.extend(el.children.iter().rev().cloned());
        }
    }
}

/// Call after `href` or `rel` was set on `node`: starts tracking if it is now a
/// connected stylesheet link with a new `href`.
pub(super) fn attr_changed(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    if is_link(node) {
        maybe_start(registry, node, false);
    }
}

fn maybe_start(registry: &Rc<NodeRegistry>, node: &NodePtr, on_insert: bool) {
    let document = registry.document.borrow().clone();
    if !document.is_some_and(|document| is_connected_to(&document, node)) {
        return;
    }
    let Some(href) = stylesheet_href(node) else {
        return;
    };
    let id = registry.register(node.clone());
    if !on_insert
        && registry
            .links
            .borrow()
            .get(&id)
            .is_some_and(|state| state.last_href.as_deref() == Some(href.as_str()))
    {
        return;
    }
    let pending = registry.load_stylesheet(&href);
    registry.links.borrow_mut().insert(
        id,
        LinkState {
            node: node.clone(),
            pending,
            last_href: Some(href),
        },
    );
}

pub(super) fn has_pending(registry: &NodeRegistry) -> bool {
    registry
        .links
        .borrow()
        .values()
        .any(|link| link.pending.is_some())
}

pub(super) fn has_finished(registry: &NodeRegistry) -> bool {
    registry.links.borrow().values().any(|link| {
        link.pending
            .as_ref()
            .is_some_and(StylesheetLoad::is_finished)
    })
}

/// Takes finished stylesheet loads as `(element, loaded)`; the caller fires
/// `load` or `error` at each `<link>`.
pub(super) fn take_finished(registry: &NodeRegistry) -> Vec<(NodePtr, bool)> {
    let mut finished = Vec::new();
    for link in registry.links.borrow_mut().values_mut() {
        let Some(ok) = link.pending.as_ref().and_then(StylesheetLoad::outcome) else {
            continue;
        };
        link.pending = None;
        finished.push((link.node.clone(), ok));
    }
    finished
}
