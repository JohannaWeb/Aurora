//! The steps behind `Element`'s attribute methods.
//! <https://dom.spec.whatwg.org/#interface-element>

use std::rc::Rc;

use crate::dom::{Attribute, AttributeExt, AttributeList, NodePtr};
use crate::js_v8::bindings::Fallible;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation::{DomMutation, apply_dom_mutation};

use super::names::valid_attribute_name;
use super::{remove_attribute, set_attribute};

pub(super) const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
pub(super) const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

/// The name as this element's attributes spell it: HTML elements in an HTML
/// document, the only kind of document Aurora has, lowercase it.
pub(super) fn known_name(this: &NodePtr, mut name: String) -> String {
    if name.bytes().any(|byte| byte.is_ascii_uppercase()) && this.is_html() {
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
    this.read_attributes(|attributes| attributes.find(&name).map(read))?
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
    this.read_attributes(|attributes| attributes.find_ns(namespace, local_name).map(read))?
}

/// <https://dom.spec.whatwg.org/#concept-element-attributes-set>
pub(in crate::js_v8) fn set(registry: &Rc<NodeRegistry>, this: &NodePtr, attribute: Attribute) {
    if attribute.namespace().is_none() {
        return set_attribute(
            registry,
            this,
            &attribute.qualified_name(),
            &attribute.value,
        );
    }
    let node = this;
    apply_dom_mutation(registry, DomMutation::SetAttributeNs { node, attribute });
}

/// Removes the attribute with this one's namespace and local name.
pub(super) fn remove(registry: &Rc<NodeRegistry>, this: &NodePtr, attribute: &Attribute) {
    let Some(namespace) = attribute.namespace() else {
        return remove_attribute(registry, this, &attribute.qualified_name());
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
    let name = known_name(this, valid_attribute_name(name)?);
    let known = find(this, name.clone(), |known| {
        known.namespace()?;
        let name = known.name.clone();
        Some(Attribute {
            name,
            value: value.clone(),
        })
    });
    match known.flatten() {
        Some(attribute) => set(registry, this, attribute),
        None => set_attribute(registry, this, &name, &value),
    }
    Ok(())
}
