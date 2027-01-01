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

/// A length in characters, -1 without the attribute.
macro_rules! reflect_length {
    ($get:ident, $set:ident, $attr:literal) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
            Ok(super::reflect::non_negative(this, $attr).unwrap_or(-1))
        }

        fn $set(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr, value: i32) -> Fallible<()> {
            super::reflect::set_length(registry, this, $attr, value)
        }
    };
}

/// A size in characters or lines, which is at least 1.
macro_rules! reflect_size {
    ($get:ident, $set:ident, $attr:literal, $default:literal) => {
        fn $get(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
            let size = super::reflect::non_negative(this, $attr).filter(|size| *size > 0);
            Ok(size.map_or($default, i32::unsigned_abs))
        }

        fn $set(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr, value: u32) -> Fallible<()> {
            let is_valid = (1..=i32::MAX as u32).contains(&value);
            let value = if is_valid { value } else { $default };
            super::set_attribute(registry, this, $attr, &value.to_string());
            Ok(())
        }
    };
}

/// The form that a control belongs to.
macro_rules! form_member {
    () => {
        fn form(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
            Ok(super::forms::form_owner(this))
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
mod forms;
mod global_attributes;
mod hyperlink;
mod image;
mod media;
mod metrics;
mod names;
mod namespaces;
mod node;
mod parent_and_markup;
mod position;
mod reflect;
mod resources;
mod tree_helpers;

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::node_create::{child_nodes_of, node_type};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;

pub(super) use activation::{
    activate, is_in_disabled_control, request_navigation, scroll_to_document_fragment,
};
pub(in crate::js_v8) use attributes::set as set_element_attribute;
pub(super) use controls::{is_input_checked, show_checked_again};
pub(super) use document::descendant_elements;
pub(super) use element::tag_name_of;
pub(super) use focus::removing as focus_removing;
pub(super) use focus::{
    body_or_root, dispatch_trusted_event, fire_event, fire_system_focus, focus_from_click,
};
pub(super) use forms::{form_owner, implicit_submission};

pub(super) struct Dom;

pub(super) type Scope<'a, 's, 'p> = &'a mut v8::PinScope<'s, 'p>;

/// The page's document, the one the registry serves. Script can make others,
/// see `dom_implementation`.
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
    this.attribute(name)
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

/// The local name of an HTML element, "" for other nodes.
pub(super) fn html_name(node: &NodePtr) -> markup5ever::LocalName {
    node.html_name().unwrap_or_default()
}
