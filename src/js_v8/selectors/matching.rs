//! Matching selectors against Aurora's nodes with Stylo, as Blitz does for the
//! page's stylesheets.

use std::rc::Rc;

use ::selectors::Element;
use ::selectors::context::{
    MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, SelectorCaches,
};
use ::selectors::matching::matches_selector_list;
use style::context::QuirksMode;
use style::selector_parser::SelectorImpl;

use super::element::{ElementRef, Elements, children, shadow_host_around};
use super::parser::Selectors;
use crate::dom::{DocumentMode, Node, NodePtr};
use crate::js_v8::registry::NodeRegistry;

type MatchingContext<'a> = ::selectors::context::MatchingContext<'a, SelectorImpl>;

/// <https://dom.spec.whatwg.org/#dom-element-matches>
pub(crate) fn matches(registry: &NodeRegistry, node: &NodePtr, selectors: &Selectors) -> bool {
    with_scope(registry, node, |elements, context| {
        elements
            .add(node.clone(), None)
            .is_some_and(|element| matches_selector_list(selectors, element, context))
    })
}

/// <https://dom.spec.whatwg.org/#dom-element-closest>
pub(crate) fn closest(
    registry: &NodeRegistry,
    node: &NodePtr,
    selectors: &Selectors,
) -> Option<NodePtr> {
    with_scope(registry, node, |elements, context| {
        let mut current = elements.add(node.clone(), None);
        while let Some(element) = current {
            if matches_selector_list(selectors, element, context) {
                return Some(element.node());
            }
            current = element.parent_element();
        }
        None
    })
}

/// The first descendant of `scope` that matches.
pub(crate) fn first_match(
    registry: &NodeRegistry,
    scope: &NodePtr,
    selectors: &Selectors,
) -> Option<NodePtr> {
    let mut found = None;
    visit_matches(registry, scope, selectors, |element| {
        found = Some(element.node());
        true
    });
    found
}

/// The descendants of `scope` that match, in tree order.
pub(crate) fn all_matches(
    registry: &NodeRegistry,
    scope: &NodePtr,
    selectors: &Selectors,
) -> Vec<NodePtr> {
    let mut found = Vec::new();
    visit_matches(registry, scope, selectors, |element| {
        found.push(element.node());
        false
    });
    found
}

/// Calls `visit` with the descendants of `scope` that match, in tree order,
/// until it returns true.
fn visit_matches(
    registry: &NodeRegistry,
    scope: &NodePtr,
    selectors: &Selectors,
    mut visit: impl FnMut(ElementRef) -> bool,
) {
    with_scope(registry, scope, |elements, context| {
        // The parents of the current node, each with the index of its next child
        let mut path = vec![(scope.clone(), 0)];
        while let Some((parent, next)) = path.last_mut() {
            let index = *next;
            let Some(child) = children(&parent.borrow()).get(index).cloned() else {
                path.pop();
                continue;
            };
            *next += 1;
            elements.clear();
            let Some(element) = elements.add(child.clone(), Some(index)) else {
                continue;
            };
            if matches_selector_list(selectors, element, context) && visit(element) {
                return;
            }
            path.push((child, 0));
        }
    });
}

/// Runs `find` with `scope` as the `:scope` element, or if it is a shadow root
/// with its host as the `:host`.
fn with_scope<R>(
    registry: &NodeRegistry,
    scope: &NodePtr,
    find: impl FnOnce(&Elements, &mut MatchingContext) -> R,
) -> R {
    let elements = Elements::new(registry);
    let mut caches = SelectorCaches::default();
    let mut context = MatchingContext::new(
        MatchingMode::Normal,
        None,
        &mut caches,
        quirks_mode(scope),
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );
    let opaque = |element: ElementRef| element.opaque();
    context.scope_element = elements.add(scope.clone(), None).map(opaque);
    context.current_host = shadow_host_around(scope)
        .and_then(|host| elements.add(host, None))
        .map(opaque);
    find(&elements, &mut context)
}

fn quirks_mode(node: &NodePtr) -> QuirksMode {
    let mut root = Rc::clone(node);
    while let Some(parent) = crate::dom::parent_ptr(&root) {
        root = parent;
    }
    match &*root.borrow() {
        Node::Document { mode, .. } => match mode {
            DocumentMode::NoQuirks => QuirksMode::NoQuirks,
            DocumentMode::Quirks => QuirksMode::Quirks,
            DocumentMode::LimitedQuirks => QuirksMode::LimitedQuirks,
        },
        _ => QuirksMode::NoQuirks,
    }
}
