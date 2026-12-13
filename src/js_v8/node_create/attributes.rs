use crate::dom::Node;
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::templates::{self, TemplateKind};
use crate::js_v8::tree::mutation;

use super::NodeData;
use super::identity::{holder_node, this_node, v8_str};
use super::template::install_method;

fn build_attr_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    value: &str,
) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    obj.set(
        scope,
        v8_str(scope, "name").into(),
        v8_str(scope, name).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "nodeName").into(),
        v8_str(scope, name).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "localName").into(),
        v8_str(scope, name).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "value").into(),
        v8_str(scope, value).into(),
    );
    obj.set(
        scope,
        v8_str(scope, "nodeValue").into(),
        v8_str(scope, value).into(),
    );
    obj
}

fn attr_entries(node_data: &NodeData) -> Vec<(String, String)> {
    match &*node_data.node.borrow() {
        Node::Element(el) => el
            .attributes
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

fn build_named_node_map<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node_data: &NodeData,
) -> v8::Local<'s, v8::Object> {
    let template = templates::cached(
        scope,
        &node_data.registry,
        TemplateKind::NamedNodeMap,
        |scope, template| {
            install_method(scope, template, "item", named_node_map_item);
            install_method(
                scope,
                template,
                "getNamedItem",
                named_node_map_get_named_item,
            );
            install_method(
                scope,
                template,
                "setNamedItem",
                named_node_map_set_named_item,
            );
            install_method(
                scope,
                template,
                "removeNamedItem",
                named_node_map_remove_named_item,
            );
        },
    );
    let node_id = node_data.registry.register(node_data.node.clone());
    let obj = templates::instantiate_node(scope, template, node_id);
    let entries = attr_entries(node_data);
    obj.set(
        scope,
        v8_str(scope, "length").into(),
        v8::Integer::new(scope, entries.len() as i32).into(),
    );
    for (idx, (name, value)) in entries.iter().enumerate() {
        let attr = build_attr_object(scope, name, value);
        obj.set_index(scope, idx as u32, attr.into());
    }
    // The bridge returns a fresh array-like NamedNodeMap snapshot on every
    // access. Web components commonly iterate `element.attributes` directly.
    // Put the array iterator on this instance so later polyfills cannot make
    // the native snapshot non-iterable by replacing NamedNodeMap's prototype.
    let global = scope.get_current_context().global(scope);
    if let Some(symbol_ctor) = global
        .get(scope, v8_str(scope, "Symbol").into())
        .and_then(|value| value.to_object(scope))
        && let Some(iterator_key) = symbol_ctor
            .get(scope, v8_str(scope, "iterator").into())
            .and_then(|value| v8::Local::<v8::Symbol>::try_from(value).ok())
        && let Some(array_ctor) = global
            .get(scope, v8_str(scope, "Array").into())
            .and_then(|value| value.to_object(scope))
        && let Some(array_proto) = array_ctor
            .get(scope, v8_str(scope, "prototype").into())
            .and_then(|value| value.to_object(scope))
        && let Some(iterator) = array_proto.get(scope, iterator_key.into())
    {
        let _ = obj.set(scope, iterator_key.into(), iterator);
    }
    obj
}

pub(super) fn get_attributes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _name: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = holder_node(scope, &args) else {
        return;
    };
    let attrs = build_named_node_map(scope, &node_data);
    retval.set(attrs.into());
}

fn named_node_map_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let idx = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    match attr_entries(&node_data).into_iter().nth(idx) {
        Some((name, value)) => retval.set(build_attr_object(scope, &name, &value).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn named_node_map_get_named_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    if let Node::Element(el) = &*node_data.node.borrow()
        && let Some(value) = el.attributes.get(&name)
    {
        retval.set(build_attr_object(scope, &name, value).into());
        return;
    }
    retval.set(v8::null(scope).into());
}

fn named_node_map_set_named_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let attr = args.get(0);
    if !attr.is_object() {
        retval.set(v8::null(scope).into());
        return;
    }
    let Some(attr) = attr.to_object(scope) else {
        retval.set(v8::null(scope).into());
        return;
    };
    let name = attr
        .get(scope, v8_str(scope, "name").into())
        .map(|v| v.to_rust_string_lossy(scope))
        .unwrap_or_default();
    let value = attr
        .get(scope, v8_str(scope, "value").into())
        .map(|v| v.to_rust_string_lossy(scope))
        .unwrap_or_default();
    if name.is_empty() {
        retval.set(v8::null(scope).into());
        return;
    }

    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let old = match &*node_data.node.borrow() {
        Node::Element(el) => el.attributes.get(&name).cloned(),
        _ => None,
    };
    let _mutation_result = mutation::apply_dom_mutation(
        &node_data.registry,
        mutation::DomMutation::SetAttribute {
            node: &node_data.node,
            name: &name,
            value: &value,
        },
    );
    match old {
        Some(old) => retval.set(build_attr_object(scope, &name, &old).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn named_node_map_remove_named_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let old = match &*node_data.node.borrow() {
        Node::Element(el) => el.attributes.get(&name).cloned(),
        _ => None,
    };
    if old.is_some() {
        let _mutation_result = mutation::apply_dom_mutation(
            &node_data.registry,
            mutation::DomMutation::RemoveAttribute {
                node: &node_data.node,
                name: &name,
            },
        );
    }
    match old {
        Some(old) => retval.set(build_attr_object(scope, &name, &old).into()),
        None => retval.set(v8::null(scope).into()),
    }
}
