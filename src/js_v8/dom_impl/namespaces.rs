//! `Node`'s namespace lookups, from the elements' own namespaces and their
//! `xmlns` attributes. <https://dom.spec.whatwg.org/#locating-a-namespace>

use crate::dom::{Attribute, Node, NodePtr};
use crate::js_v8::node_create::{child_nodes_of, node_type, parent_of};

use super::attributes::{XML_NAMESPACE, XMLNS_NAMESPACE};
use super::element::namespace_of;

/// The first result `find` gives for `node`'s element or an ancestor of it,
/// from the element's namespace and attributes.
fn from_inclusive_ancestors<T>(
    node: &NodePtr,
    find: impl Fn(&str, &[Attribute]) -> Option<T>,
) -> Option<T> {
    let is_element = |node: &NodePtr| node_type(node) == 1;
    let mut current = match &*node.borrow() {
        Node::Document { .. } => child_nodes_of(node).into_iter().find(is_element),
        Node::Element(_) => is_element(node).then(|| node.clone()),
        _ => parent_of(node).filter(is_element),
    };
    while let Some(element) = current {
        if let Node::Element(el) = &*element.borrow() {
            let found = find(namespace_of(&element), el.attributes.as_slice());
            if found.is_some() {
                return found;
            }
        }
        current = parent_of(&element).filter(is_element);
    }
    None
}

/// Whether the attribute declares a namespace for `prefix`.
fn declares(attribute: &Attribute, prefix: Option<&str>) -> bool {
    attribute.namespace() == Some(XMLNS_NAMESPACE)
        && match prefix {
            Some(prefix) => attribute.prefix() == Some("xmlns") && attribute.local_name() == prefix,
            None => attribute.name() == "xmlns",
        }
}

/// The namespace `prefix` stands for at `node`.
pub(super) fn locate(node: &NodePtr, prefix: Option<&str>) -> Option<String> {
    // An element without a declaration for a missing prefix answers with its
    // own namespace, so its ancestors do not matter. Elements have no prefix.
    let found = from_inclusive_ancestors(node, |namespace, attributes| match prefix {
        Some("xml") => Some(XML_NAMESPACE.to_string()),
        Some("xmlns") => Some(XMLNS_NAMESPACE.to_string()),
        None => Some(namespace.to_string()),
        Some(_) => attributes
            .iter()
            .find(|attribute| declares(attribute, prefix))
            .map(|attribute| attribute.value().to_string()),
    });
    found.filter(|namespace| !namespace.is_empty())
}

/// A prefix that stands for `namespace` at `node`.
pub(super) fn locate_prefix(node: &NodePtr, namespace: &str) -> Option<String> {
    from_inclusive_ancestors(node, |_, attributes| {
        attributes
            .iter()
            .find(|a| a.prefix() == Some("xmlns") && a.value() == namespace)
            .map(|a| a.local_name().to_string())
    })
}
