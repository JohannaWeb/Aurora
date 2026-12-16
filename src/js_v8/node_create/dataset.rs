//! `HTMLOrSVGElement.dataset`: a live `DOMStringMap` over the element's
//! `data-*` attributes.
//! <https://html.spec.whatwg.org/multipage/dom.html#domstringmap>

use crate::dom::Node;
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::templates::{self, TemplateKind};
use crate::js_v8::tree::mutation;

use super::NodeData;
use super::identity::{private_key, this_node, v8_str};

const DATASET: &str = "aurora.dataset";

/// The element's `DOMStringMap`, the same object on every read.
pub(super) fn get_dataset(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let element = args.this();
    let key = private_key(scope, DATASET);
    if let Some(existing) = element.get_private(scope, key)
        && existing.is_object()
    {
        retval.set(existing);
        return;
    }
    let Some(node_id) = templates::node_id(scope, element) else {
        return;
    };
    let template = templates::cached(scope, &node_data.registry, TemplateKind::Dataset, |_, t| {
        t.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(named_getter)
                .setter(named_setter)
                .query(named_query)
                .deleter(named_deleter)
                .enumerator(named_enumerator)
                .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
        );
    });
    let map = templates::instantiate_node(scope, template, node_id);
    element.set_private(scope, key, map.into());
    retval.set(map.into());
}

/// `data-foo-bar` for `fooBar`, or `None` for a name with `-` before a
/// lowercase letter, which no attribute maps to.
fn attribute_name(key: &str) -> Option<String> {
    let mut name = String::from("data-");
    let mut chars = key.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '-' && chars.peek().is_some_and(char::is_ascii_lowercase) {
            return None;
        }
        if ch.is_ascii_uppercase() {
            name.push('-');
            name.push(ch.to_ascii_lowercase());
        } else {
            name.push(ch);
        }
    }
    Some(name)
}

/// `fooBar` for `data-foo-bar`.
fn dataset_key(name: &str) -> Option<String> {
    let raw = name.strip_prefix("data-")?;
    let mut key = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '-' && chars.peek().is_some_and(char::is_ascii_lowercase) {
            key.extend(chars.next().map(|c| c.to_ascii_uppercase()));
        } else {
            key.push(ch);
        }
    }
    Some(key)
}

fn resolve(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: &v8::PropertyCallbackArguments,
) -> Option<(NodeData, String)> {
    let node_data = templates::node_handle(scope, args.holder())?;
    let attribute = attribute_name(&name.to_rust_string_lossy(scope))?;
    Some((node_data, attribute))
}

fn value_of(node_data: &NodeData, attribute: &str) -> Option<String> {
    match &*node_data.node.borrow() {
        Node::Element(el) => el.attributes.get(attribute).cloned(),
        _ => None,
    }
}

fn named_getter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(value) = resolve(scope, name, &args)
        .and_then(|(node_data, attribute)| value_of(&node_data, &attribute))
    else {
        return v8::Intercepted::kNo;
    };
    retval.set(v8_str(scope, &value).into());
    v8::Intercepted::kYes
}

fn named_setter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let Some((node_data, attribute)) = resolve(scope, name, &args) else {
        let message = v8_str(
            scope,
            "'-' followed by a lowercase letter in a dataset name",
        );
        let error = v8::Exception::syntax_error(scope, message);
        scope.throw_exception(error);
        return v8::Intercepted::kYes;
    };
    let value = value.to_rust_string_lossy(scope);
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let _ = mutation::apply_dom_mutation(
        &node_data.registry,
        mutation::DomMutation::SetAttribute {
            node: &node_data.node,
            name: &attribute,
            value: &value,
        },
    );
    v8::Intercepted::kYes
}

fn named_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let exists = resolve(scope, name, &args)
        .is_some_and(|(node_data, attribute)| value_of(&node_data, &attribute).is_some());
    if !exists {
        return v8::Intercepted::kNo;
    }
    retval.set(v8::Integer::new(scope, 0));
    v8::Intercepted::kYes
}

fn named_deleter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some((node_data, attribute)) = resolve(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    if value_of(&node_data, &attribute).is_none() {
        return v8::Intercepted::kNo;
    }
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let _ = mutation::apply_dom_mutation(
        &node_data.registry,
        mutation::DomMutation::RemoveAttribute {
            node: &node_data.node,
            name: &attribute,
        },
    );
    retval.set(v8::Boolean::new(scope, true));
    v8::Intercepted::kYes
}

fn named_enumerator(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(node_data) = templates::node_handle(scope, args.holder()) else {
        return;
    };
    let keys: Vec<String> = match &*node_data.node.borrow() {
        Node::Element(el) => el
            .attributes
            .keys()
            .filter_map(|n| dataset_key(n))
            .collect(),
        _ => Vec::new(),
    };
    let values: Vec<v8::Local<v8::Value>> =
        keys.iter().map(|key| v8_str(scope, key).into()).collect();
    retval.set(v8::Array::new_with_elements(scope, &values));
}
