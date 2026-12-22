//! The elements that the document's collections show.

use super::document::descendant_elements;
use super::{attribute, local_name};
use crate::dom::NodePtr;

pub(in crate::js_v8) use super::document::{elements_by_class_name, elements_by_tag_name};
pub(in crate::js_v8) use super::element::is_svg;
pub(in crate::js_v8) use super::element_children;

/// The document's HTML elements, in tree order, whose local name and element
/// pass `keep`. Aurora has no element namespaces yet, so an `a` or `script`
/// inside `<svg>` counts as HTML here too.
pub(in crate::js_v8) fn html_elements(
    document: &NodePtr,
    keep: impl Fn(&str, &NodePtr) -> bool,
) -> Vec<NodePtr> {
    let mut all = Vec::new();
    descendant_elements(document, &mut all);
    all.retain(|el| !is_svg(el) && keep(&local_name(el), el));
    all
}

/// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-links>:
/// `a` and `area` elements with an `href`.
pub(in crate::js_v8) fn links(document: &NodePtr) -> Vec<NodePtr> {
    html_elements(document, |tag, el| {
        matches!(tag, "a" | "area") && attribute(el, "href").is_some()
    })
}

/// <https://html.spec.whatwg.org/multipage/obsolete.html#dom-document-anchors>
pub(in crate::js_v8) fn anchors(document: &NodePtr) -> Vec<NodePtr> {
    html_elements(document, |tag, el| {
        tag == "a" && attribute(el, "name").is_some()
    })
}

/// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-getelementsbyname>
pub(in crate::js_v8) fn by_name(document: &NodePtr, name: &str) -> Vec<NodePtr> {
    html_elements(document, |_, el| {
        attribute(el, "name").is_some_and(|value| value == name)
    })
}
