//! `element.attributes`, a live collection, and `getAttributeNames()`.

use super::NodeData;
use super::identity::{this_node, v8_str};
use crate::dom::{Attribute, AttributeExt};
use crate::js_v8::bindings::{
    ElementAttrNodesMembers, Error, Fallible, ToJs, attr_argument, check_arity, finish, string,
};
use crate::js_v8::collections::{Collection, View, attributes_element};
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::dom_impl::Dom;
use crate::js_v8::navigator::interface::operation;
use crate::js_v8::templates::throw_illegal_invocation;

type Args<'s> = v8::FunctionCallbackArguments<'s>;

fn attributes_of(node_data: &NodeData) -> Vec<Attribute> {
    let attributes = node_data.node.read_attributes(<[_]>::to_vec);
    attributes.unwrap_or_default()
}

pub(super) fn get_attribute_names<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let names: Vec<v8::Local<v8::Value>> = attributes_of(&node_data)
        .iter()
        .map(|attribute| v8_str(scope, &attribute.qualified_name()).into())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &names).into());
}

pub(super) fn get_attributes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(element) = this_node(scope, &args) {
        let map = Collection::live(View::Attributes, &element.node);
        rv.set(map.to_js(scope, &element.registry));
    }
}

/// The methods that `NamedNodeMap` doesn't share with the collections.
pub(in crate::js_v8) fn install_map_methods<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
) {
    operation(scope, prototype, "getNamedItem", 1, get_named_item, None);
    let lookup = get_named_item_ns;
    operation(scope, prototype, "getNamedItemNS", 2, lookup, None);
    operation(scope, prototype, "setNamedItem", 1, set_named_item, None);
    operation(scope, prototype, "setNamedItemNS", 1, set_named_item, None);
    let remove = remove_named_item;
    operation(scope, prototype, "removeNamedItem", 1, remove, None);
    let remove = remove_named_item_ns;
    operation(scope, prototype, "removeNamedItemNS", 2, remove, None);
}

/// Runs a method of the map, which takes `required` arguments, on its element.
fn method<'s, T: ToJs>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &Args<'s>,
    rv: &mut v8::ReturnValue,
    (name, required): (&str, i32),
    run: impl FnOnce(&mut v8::PinScope<'s, '_>, &NodeData) -> Fallible<T>,
) {
    let Some(node_data) = attributes_element(scope, args.this()) else {
        return throw_illegal_invocation(scope);
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let context = format!("Failed to execute '{name}' on 'NamedNodeMap'");
    let result = check_arity(args, required, &context).and_then(|()| run(scope, &node_data));
    finish(scope, &node_data.registry, result, rv);
}

fn get_named_item<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let signature = ("getNamedItem", 1);
    method(scope, &args, &mut rv, signature, |scope, element| {
        let name = string(scope, args.get(0))?;
        Dom::get_attribute_node(scope, &element.registry, &element.node, name)
    });
}

/// The namespace and local name a method was given.
fn expanded_name<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &Args<'s>,
) -> Fallible<(Option<String>, String)> {
    let namespace = args.get(0);
    let namespace = if namespace.is_null_or_undefined() {
        None
    } else {
        Some(string(scope, namespace)?)
    };
    Ok((namespace, string(scope, args.get(1))?))
}

fn get_named_item_ns<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let signature = ("getNamedItemNS", 2);
    method(scope, &args, &mut rv, signature, |scope, element| {
        let (namespace, name) = expanded_name(scope, &args)?;
        Dom::get_attribute_node_ns(scope, &element.registry, &element.node, namespace, name)
    });
}

fn set_named_item<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let signature = ("setNamedItem", 1);
    method(scope, &args, &mut rv, signature, |scope, element| {
        let attr = attr_argument(scope, &element.registry, args.get(0))?;
        Dom::set_attribute_node(scope, &element.registry, &element.node, attr)
    });
}

/// Removes the attribute of the node a lookup found, which must exist.
fn remove_found<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    element: &NodeData,
    found: Option<crate::dom::NodePtr>,
    name: &str,
) -> Fallible<crate::dom::NodePtr> {
    let Some(attr) = found else {
        return Err(Error::Dom {
            name: "NotFoundError",
            message: format!("No item with name '{name}' was found."),
        });
    };
    Dom::remove_attribute_node(scope, &element.registry, &element.node, attr)
}

fn remove_named_item<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let signature = ("removeNamedItem", 1);
    method(scope, &args, &mut rv, signature, |scope, element| {
        let name = string(scope, args.get(0))?;
        let (registry, node) = (&element.registry, &element.node);
        let found = Dom::get_attribute_node(scope, registry, node, name.clone())?;
        remove_found(scope, element, found, &name)
    });
}

fn remove_named_item_ns<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let signature = ("removeNamedItemNS", 2);
    method(scope, &args, &mut rv, signature, |scope, element| {
        let (namespace, name) = expanded_name(scope, &args)?;
        let (registry, node) = (&element.registry, &element.node);
        let found = Dom::get_attribute_node_ns(scope, registry, node, namespace, name.clone())?;
        remove_found(scope, element, found, &name)
    });
}
