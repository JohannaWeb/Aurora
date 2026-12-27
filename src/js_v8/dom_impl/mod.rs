//! Behaviour behind the generated bindings: `Dom` implements one
//! `<Interface>Members` trait per IDL interface that declares members. The
//! generated callbacks have already brand-checked `this` and converted every
//! argument per WebIDL by the time these run.

/// A string attribute that reflects the content attribute `$attr`.
/// <https://html.spec.whatwg.org/multipage/common-dom-interfaces.html#reflect>
macro_rules! reflect_string {
    ($get:ident, $set:ident, $attr:literal) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
            Ok(super::attribute(this, $attr).unwrap_or_default())
        }

        fn $set(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: String,
        ) -> Fallible<()> {
            super::set_attribute(registry, this, $attr, &value);
            Ok(())
        }
    };
}

/// A USVString attribute reflecting a URL: the value resolved against the
/// document's base URL, or as written when it does not parse.
macro_rules! reflect_url {
    ($get:ident, $set:ident, $attr:literal) => {
        fn $get(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
            Ok(super::resources::url_attribute(scope, this, $attr))
        }

        fn $set(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: String,
        ) -> Fallible<()> {
            super::set_attribute(registry, this, $attr, &value);
            Ok(())
        }
    };
}

/// A nullable DOMString attribute reflecting a content attribute: null
/// when it is absent, and setting null removes it.
macro_rules! reflect_nullable {
    ($get:ident, $set:ident, $attr:literal) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
            Ok(super::attribute(this, $attr))
        }

        fn $set(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: Option<String>,
        ) -> Fallible<()> {
            match value {
                Some(value) => super::set_attribute(registry, this, $attr, &value),
                None => super::remove_attribute(registry, this, $attr),
            }
            Ok(())
        }
    };
}

/// A boolean attribute reflecting a content attribute's presence.
macro_rules! reflect_bool {
    ($get:ident, $set:ident, $attr:literal) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
            Ok(super::attribute(this, $attr).is_some())
        }

        fn $set(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: bool,
        ) -> Fallible<()> {
            super::set_boolean_attribute(registry, this, $attr, value);
            Ok(())
        }
    };
}

/// An enumerated attribute limited to known values: `$known` maps the
/// element to its keyword, setting writes the content attribute.
macro_rules! reflect_enumerated {
    ($get:ident, $set:ident, $attr:literal, $known:expr) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
            Ok($known(this))
        }

        fn $set(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: String,
        ) -> Fallible<()> {
            super::set_attribute(registry, this, $attr, &value);
            Ok(())
        }
    };
}

mod activation;
mod attr;
mod attributes;
mod character_data;
mod child_node;
pub(super) mod collected;
mod controls;
mod document;
mod document_state;
mod document_tree;
mod element;
mod focus;
mod global_attributes;
mod hyperlink;
mod image;
mod media;
mod metrics;
mod namespaces;
mod node;
mod parent_and_markup;
mod position;
mod reflect;
mod resources;
mod tree_helpers;

use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::node_create::{child_nodes_of, node_type};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;

pub(super) use activation::{
    activate, implicit_submission, request_navigation, scroll_to_document_fragment,
};
pub(in crate::js_v8) use attributes::set as set_element_attribute;
pub(super) use controls::{edit_text_input, input_value, is_input_checked, is_text_control};
pub(super) use document::descendant_elements;
pub(super) use focus::removing as focus_removing;
pub(super) use focus::{dispatch_trusted_event, fire_event, fire_system_focus, focus_from_click};

pub(super) struct Dom;

pub(super) type Scope<'a, 's, 'p> = &'a mut v8::PinScope<'s, 'p>;

/// The document the registry serves, which every wrapped node belongs to
/// until Aurora has more than one Document.
pub(super) fn document(registry: &NodeRegistry, this: &NodePtr) -> NodePtr {
    registry
        .document
        .borrow()
        .clone()
        .unwrap_or_else(|| this.clone())
}

pub(super) fn element_children(node: &NodePtr) -> impl DoubleEndedIterator<Item = NodePtr> {
    child_nodes_of(node)
        .into_iter()
        .filter(|child| node_type(child) == 1)
}

/// The value of the element's attribute `name`, one without a namespace.
pub(super) fn attribute(this: &NodePtr, name: &str) -> Option<String> {
    match &*this.borrow() {
        Node::Element(el) => el.attributes.get(name).cloned(),
        _ => None,
    }
}

pub(super) fn set_attribute(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str, value: &str) {
    mutation::apply_dom_mutation(
        registry,
        mutation::DomMutation::SetAttribute {
            node: this,
            name,
            value,
        },
    );
}

pub(super) fn remove_attribute(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str) {
    mutation::apply_dom_mutation(
        registry,
        mutation::DomMutation::RemoveAttribute { node: this, name },
    );
}

/// A reflected boolean attribute: present or not.
pub(super) fn set_boolean_attribute(
    registry: &Rc<NodeRegistry>,
    this: &NodePtr,
    name: &str,
    on: bool,
) {
    if on {
        set_attribute(registry, this, name, "");
    } else {
        remove_attribute(registry, this, name);
    }
}

pub(super) fn local_name(node: &NodePtr) -> String {
    match &*node.borrow() {
        Node::Element(el) => el.tag_name.to_ascii_lowercase(),
        _ => String::new(),
    }
}
