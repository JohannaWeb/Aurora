//! `Attr`, and the members of `Element` and `Document` about it.
//! <https://dom.spec.whatwg.org/#interface-attr>

use std::rc::Rc;

use crate::dom::{Attribute, NodePtr};
use crate::js_v8::attr_nodes;
use crate::js_v8::bindings::{
    AttrMembers, DocumentAttrNodesMembers, ElementAttrNodesMembers, Error, Fallible,
};
use crate::js_v8::registry::NodeRegistry;

use super::attributes::{find, find_ns, remove, valid_local_name, validate_and_extract};
use super::{Dom, Scope};

/// The attribute of a node that the bindings have checked to be an `Attr`.
fn attribute(this: &NodePtr) -> Attribute {
    attr_nodes::attribute(this).expect("an Attr node")
}

impl AttrMembers for Dom {
    fn namespace_uri(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(attribute(this).namespace().map(str::to_string))
    }

    fn prefix(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(attribute(this).prefix().map(str::to_string))
    }

    fn local_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this).local_name().to_string())
    }

    fn name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this).name().to_string())
    }

    fn value(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this).value().to_string())
    }

    fn set_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        attr_nodes::set_value(registry, this, value);
        Ok(())
    }

    fn owner_element(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(attr_nodes::element(this))
    }

    fn specified(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<bool> {
        Ok(true)
    }
}

impl ElementAttrNodesMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-element-getattributenode>
    fn get_attribute_node(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        qualified_name: String,
    ) -> Fallible<Option<NodePtr>> {
        let found = find(this, qualified_name, Attribute::clone);
        Ok(found.map(|found| attr_nodes::of_element(registry, this, &found)))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getattributenodens>
    fn get_attribute_node_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        local_name: String,
    ) -> Fallible<Option<NodePtr>> {
        let found = find_ns(this, namespace.as_deref(), &local_name, Attribute::clone);
        Ok(found.map(|found| attr_nodes::of_element(registry, this, &found)))
    }

    /// <https://dom.spec.whatwg.org/#concept-element-attributes-set>
    fn set_attribute_node(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        attr: NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        match attr_nodes::element(&attr) {
            Some(element) if Rc::ptr_eq(&element, this) => return Ok(Some(attr)),
            Some(_) => {
                return Err(Error::Dom {
                    name: "InUseAttributeError",
                    message: "The attribute is in use by another element.".into(),
                });
            }
            None => {}
        }
        let new = attribute(&attr);
        let old = find_ns(this, new.namespace(), new.local_name(), Attribute::clone)
            .map(|old| attr_nodes::of_element(registry, this, &old));
        attr_nodes::set_on_element(registry, this, &attr);
        Ok(old)
    }

    fn set_attribute_node_ns(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        attr: NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        <Dom as ElementAttrNodesMembers>::set_attribute_node(scope, registry, this, attr)
    }

    /// <https://dom.spec.whatwg.org/#dom-element-removeattributenode>
    fn remove_attribute_node(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        attr: NodePtr,
    ) -> Fallible<NodePtr> {
        if !attr_nodes::element(&attr).is_some_and(|element| Rc::ptr_eq(&element, this)) {
            return Err(Error::Dom {
                name: "NotFoundError",
                message: "The attribute is not one of this element's.".into(),
            });
        }
        remove(registry, this, &attribute(&attr));
        Ok(attr)
    }
}

impl DocumentAttrNodesMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-document-createattribute>
    fn create_attribute(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        local_name: String,
    ) -> Fallible<NodePtr> {
        let local_name = valid_local_name(local_name)?.to_ascii_lowercase();
        let attribute = Attribute::new(None, None, &local_name, String::new());
        Ok(attr_nodes::detached(attribute))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-createattributens>
    fn create_attribute_ns(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        namespace: Option<String>,
        qualified_name: String,
    ) -> Fallible<NodePtr> {
        let attribute = validate_and_extract(namespace, &qualified_name, String::new())?;
        Ok(attr_nodes::detached(attribute))
    }
}
