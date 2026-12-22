//! The steps behind `Element`'s attribute methods.
//! <https://dom.spec.whatwg.org/#interface-element>

use std::rc::Rc;

use crate::dom::{Attribute, Node, NodePtr};
use crate::js_v8::bindings::{Error, Fallible};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation::{DomMutation, apply_dom_mutation};

use super::element::is_svg;
use super::{remove_attribute, set_attribute};

pub(super) const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
pub(super) const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

fn dom_error<T>(name: &'static str, message: String) -> Fallible<T> {
    Err(Error::Dom { name, message })
}

/// The name as this element's attributes spell it: HTML elements in an HTML
/// document, the only kind of document Aurora has, lowercase it.
pub(super) fn known_name(this: &NodePtr, mut name: String) -> String {
    if name.bytes().any(|byte| byte.is_ascii_uppercase()) && !is_svg(this) {
        name.make_ascii_lowercase();
    }
    name
}

/// What `read` finds in the first attribute with that qualified name.
pub(super) fn find<T>(
    this: &NodePtr,
    name: String,
    read: impl FnOnce(&Attribute) -> T,
) -> Option<T> {
    let name = known_name(this, name);
    match &*this.borrow() {
        Node::Element(el) => el.attributes.find(&name).map(read),
        _ => None,
    }
}

/// What `read` finds in the attribute with that local name and namespace,
/// where "" means none.
pub(super) fn find_ns<T>(
    this: &NodePtr,
    namespace: Option<&str>,
    local_name: &str,
    read: impl FnOnce(&Attribute) -> T,
) -> Option<T> {
    let namespace = namespace.filter(|namespace| !namespace.is_empty());
    match &*this.borrow() {
        Node::Element(el) => el.attributes.find_ns(namespace, local_name).map(read),
        _ => None,
    }
}

/// <https://dom.spec.whatwg.org/#concept-element-attributes-set>
pub(super) fn set(registry: &Rc<NodeRegistry>, this: &NodePtr, attribute: Attribute) {
    if attribute.namespace().is_none() {
        return set_attribute(registry, this, attribute.name(), attribute.value());
    }
    let node = this;
    apply_dom_mutation(registry, DomMutation::SetAttributeNs { node, attribute });
}

/// Removes the attribute with this one's namespace and local name.
pub(super) fn remove(registry: &Rc<NodeRegistry>, this: &NodePtr, attribute: &Attribute) {
    let Some(namespace) = attribute.namespace() else {
        return remove_attribute(registry, this, attribute.name());
    };
    apply_dom_mutation(
        registry,
        DomMutation::RemoveAttributeNs {
            node: this,
            namespace,
            local_name: attribute.local_name(),
        },
    );
}

/// `setAttribute()`: changes the first attribute with that qualified name,
/// or adds one without a namespace.
pub(super) fn set_by_name(
    registry: &Rc<NodeRegistry>,
    this: &NodePtr,
    name: String,
    value: String,
) -> Fallible<()> {
    let name = known_name(this, valid_local_name(name)?);
    let known = find(this, name.clone(), |known| {
        known.namespace()?;
        let (namespace, prefix) = (known.namespace(), known.prefix());
        Some(Attribute::new(
            namespace,
            prefix,
            known.local_name(),
            value.clone(),
        ))
    });
    match known.flatten() {
        Some(attribute) => set(registry, this, attribute),
        None => set_attribute(registry, this, &name, &value),
    }
    Ok(())
}

/// <https://dom.spec.whatwg.org/#valid-attribute-local-name>
pub(super) fn valid_local_name(name: String) -> Fallible<String> {
    let forbidden = |c: char| c.is_ascii_whitespace() || matches!(c, '\0' | '/' | '=' | '>');
    if name.is_empty() || name.contains(forbidden) {
        let message = format!("'{name}' is not a valid attribute name.");
        return dom_error("InvalidCharacterError", message);
    }
    Ok(name)
}

/// The attribute that `namespace` and `qualified_name` describe.
/// <https://dom.spec.whatwg.org/#validate-and-extract>
pub(super) fn validate_and_extract(
    namespace: Option<String>,
    qualified_name: &str,
    value: String,
) -> Fallible<Attribute> {
    let namespace = namespace.filter(|namespace| !namespace.is_empty());
    let namespace = namespace.as_deref();
    let (prefix, local_name) = match qualified_name.split_once(':') {
        Some((prefix, local_name)) => (Some(prefix), local_name),
        None => (None, qualified_name),
    };
    let forbidden = |c: char| c.is_ascii_whitespace() || matches!(c, '\0' | '/' | '>');
    if prefix.is_some_and(|prefix| prefix.is_empty() || prefix.contains(forbidden)) {
        let message = format!("'{qualified_name}' does not start with a valid namespace prefix.");
        return dom_error("InvalidCharacterError", message);
    }
    valid_local_name(local_name.to_string())?;
    let xmlns = prefix == Some("xmlns") || qualified_name == "xmlns";
    if (prefix.is_some() && namespace.is_none())
        || (prefix == Some("xml") && namespace != Some(XML_NAMESPACE))
        || (xmlns != (namespace == Some(XMLNS_NAMESPACE)))
    {
        let message = format!("'{qualified_name}' cannot be used with this namespace.");
        return dom_error("NamespaceError", message);
    }
    Ok(Attribute::new(namespace, prefix, local_name, value))
}
