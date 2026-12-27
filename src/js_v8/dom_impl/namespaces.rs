//! `Node`'s namespace lookups, from the elements' own namespaces and their
//! `xmlns` attributes. <https://dom.spec.whatwg.org/#locating-a-namespace>

use crate::dom::{Attribute, AttributeExt, NodeKind, NodePtr};
use crate::js_v8::node_create::parent_of;

use super::attributes::{XML_NAMESPACE, XMLNS_NAMESPACE};
use super::element::namespace_of;

/// The first result `find` gives for `node`'s element or an ancestor of it,
/// from the element's namespace and attributes.
fn from_inclusive_ancestors<T>(
    node: &NodePtr,
    find: impl Fn(&str, &[Attribute]) -> Option<T>,
) -> Option<T> {
    let mut current = match node.kind() {
        NodeKind::Document => node.children().into_iter().find(NodePtr::is_element),
        NodeKind::Element => Some(node.clone()),
        NodeKind::Fragment => None,
        _ => parent_of(node).filter(NodePtr::is_element),
    };
    while let Some(element) = current {
        let namespace = namespace_of(&element);
        let found = element.read_attributes(|it| find(namespace, it));
        if let Some(found) = found.flatten() {
            return Some(found);
        }
        current = parent_of(&element).filter(NodePtr::is_element);
    }
    None
}

/// Whether the attribute declares a namespace for `prefix`.
fn declares(attribute: &Attribute, prefix: Option<&str>) -> bool {
    attribute.namespace() == Some(XMLNS_NAMESPACE)
        && match prefix {
            Some(prefix) => attribute.prefix() == Some("xmlns") && attribute.local_name() == prefix,
            None => attribute.qualified_name() == "xmlns",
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
            .map(|attribute| attribute.value.clone()),
    });
    found.filter(|namespace| !namespace.is_empty())
}

/// A prefix that stands for `namespace` at `node`.
pub(super) fn locate_prefix(node: &NodePtr, namespace: &str) -> Option<String> {
    from_inclusive_ancestors(node, |_, attributes| {
        attributes
            .iter()
            .find(|a| a.prefix() == Some("xmlns") && a.value == namespace)
            .map(|a| a.local_name().to_string())
    })
}
