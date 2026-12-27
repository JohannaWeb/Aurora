//! `element.attributes` and `getAttributeNames()`.
//!
//! The `NamedNodeMap` is a new array-like object on every access: its
//! methods act on the element, its length and indices are as of then.

use super::NodeData;
use super::identity::{this_node, v8_str};
use super::template::install_method;
use crate::dom::{Attribute, Attributes};
use crate::js_v8::attr_nodes;
use crate::js_v8::bindings::{
    ElementAttrNodesMembers, Error, Fallible, ToJs, attr_argument, check_arity, finish, string,
};
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::dom_impl::Dom;
use crate::js_v8::templates::{self, TemplateKind};

type Args<'s> = v8::FunctionCallbackArguments<'s>;

fn attributes_of(node_data: &NodeData) -> Vec<Attribute> {
    let attributes = |it: &Attributes| it.as_slice().to_vec();
    node_data
        .node
        .read_attributes(attributes)
        .unwrap_or_default()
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
        .map(|attribute| v8_str(scope, attribute.name()).into())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &names).into());
}

pub(super) fn get_attributes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let registry = &node_data.registry;
    let template = templates::cached(
        scope,
        registry,
        TemplateKind::NamedNodeMap,
        |scope, template| {
            install_method(scope, template, "item", item);
            install_method(scope, template, "getNamedItem", get_named_item);
            install_method(scope, template, "getNamedItemNS", get_named_item_ns);
            install_method(scope, template, "setNamedItem", set_named_item);
            install_method(scope, template, "setNamedItemNS", set_named_item);
            install_method(scope, template, "removeNamedItem", remove_named_item);
            install_method(scope, template, "removeNamedItemNS", remove_named_item_ns);
        },
    );
    let node_id = registry.register(node_data.node.clone());
    let map = templates::instantiate_node(scope, template, node_id);
    let attributes = attributes_of(&node_data);
    let length = v8::Integer::new(scope, attributes.len() as i32);
    map.set(scope, v8_str(scope, "length").into(), length.into());
    for (index, attribute) in attributes.iter().enumerate() {
        let node = attr_nodes::of_element(registry, &node_data.node, attribute);
        let node = node.to_js(scope, registry);
        map.set_index(scope, index as u32, node);
    }
    // On the object itself, so that no script can take it away by replacing
    // NamedNodeMap's prototype: components iterate over attributes directly.
    let iterator = v8::Symbol::get_iterator(scope).into();
    let values = v8::Array::new(scope, 0).get(scope, iterator);
    if let Some(values) = values {
        map.set(scope, iterator, values);
    }
    rv.set(map.into());
}

/// Runs a method of the map, which takes `required` arguments, on its element.
fn method<'s, T: ToJs>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &Args<'s>,
    rv: &mut v8::ReturnValue,
    (name, required): (&str, i32),
    run: impl FnOnce(&mut v8::PinScope<'s, '_>, &NodeData) -> Fallible<T>,
) {
    let Some(node_data) = this_node(scope, args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let context = format!("Failed to execute '{name}' on 'NamedNodeMap'");
    let result = check_arity(args, required, &context).and_then(|()| run(scope, &node_data));
    finish(scope, &node_data.registry, result, rv);
}

fn item<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    method(scope, &args, &mut rv, ("item", 1), |scope, element| {
        let index = args.get(0).uint32_value(scope).ok_or(Error::Pending)?;
        let attributes = attributes_of(element);
        Ok(attributes
            .get(index as usize)
            .map(|attribute| attr_nodes::of_element(&element.registry, &element.node, attribute)))
    });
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
