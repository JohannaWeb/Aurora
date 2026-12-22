use super::{
    all_elements, array_index, context_registry, named_matches, named_value, require_all_collection,
};
use crate::js_v8::bindings::ToJs;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use std::rc::Rc;

pub(super) fn get_length(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = require_all_collection(scope, &args) else {
        return;
    };
    let count = all_elements(&registry).len() as u32;
    rv.set(v8::Integer::new_from_unsigned(scope, count).into());
}

pub(super) fn item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    let Some(registry) = require_all_collection(scope, &args) else {
        return;
    };
    item_steps(scope, &registry, &args, rv);
}

/// The legacy caller: `document.all(nameOrIndex)` behaves like `item()`.
/// It has no `this` check, as calling the collection never passes one.
pub(super) fn legacy_call(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    rv: v8::ReturnValue,
) {
    let Some(registry) = context_registry(scope) else {
        return;
    };
    item_steps(scope, &registry, &args, rv);
}

fn item_steps(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    args: &v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if args.length() == 0 || args.get(0).is_undefined() {
        rv.set(v8::null(scope).into());
        return;
    }
    let Some(key_str) = args.get(0).to_string(scope) else {
        return;
    };
    let key = key_str.to_rust_string_lossy(scope);
    if let Some(idx) = array_index(&key) {
        let val = all_elements(registry)
            .into_iter()
            .nth(idx)
            .map(|node| node.to_js(scope, registry))
            .unwrap_or_else(|| v8::null(scope).into());
        rv.set(val);
        return;
    }
    let val = named_value(scope, registry, &key).unwrap_or_else(|| v8::null(scope).into());
    rv.set(val);
}

pub(super) fn named_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = require_all_collection(scope, &args) else {
        return;
    };
    if args.length() < 1 {
        let message = v8_str(scope, "HTMLAllCollection.namedItem: 1 argument required.");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let Some(name_str) = args.get(0).to_string(scope) else {
        return;
    };
    let name = name_str.to_rust_string_lossy(scope);
    let val = named_value(scope, &registry, &name).unwrap_or_else(|| v8::null(scope).into());
    rv.set(val);
}

pub(super) fn indexed_getter<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(registry) = context_registry(scope) else {
        return v8::Intercepted::kNo;
    };
    let Some(node) = all_elements(&registry).into_iter().nth(index as usize) else {
        return v8::Intercepted::kNo;
    };
    rv.set(node.to_js(scope, &registry));
    v8::Intercepted::kYes
}

pub(super) fn indexed_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(registry) = context_registry(scope) else {
        return v8::Intercepted::kNo;
    };
    if (index as usize) < all_elements(&registry).len() {
        let attrs =
            (v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE).as_u32();
        rv.set(v8::Integer::new(scope, attrs as i32));
        return v8::Intercepted::kYes;
    }
    v8::Intercepted::kNo
}

pub(super) fn indexed_enumerator<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let Some(registry) = context_registry(scope) else {
        return;
    };
    let elements = all_elements(&registry);
    let out = v8::Array::new(scope, elements.len() as i32);
    for idx in 0..elements.len() {
        out.set_index(
            scope,
            idx as u32,
            v8::Integer::new(scope, idx as i32).into(),
        );
    }
    rv.set(out);
}

pub(super) fn named_getter<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: v8::Local<'s, v8::Name>,
    _args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(registry) = context_registry(scope) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let Some(val) = named_value(scope, &registry, &key) else {
        return v8::Intercepted::kNo;
    };
    rv.set(val);
    v8::Intercepted::kYes
}

pub(super) fn named_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: v8::Local<'s, v8::Name>,
    _args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(registry) = context_registry(scope) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let document = registry.document.borrow().clone();
    if document.is_none_or(|document| named_matches(&document, &key).is_empty()) {
        return v8::Intercepted::kNo;
    }
    let attrs = (v8::PropertyAttribute::READ_ONLY
        | v8::PropertyAttribute::DONT_ENUM
        | v8::PropertyAttribute::DONT_DELETE)
        .as_u32();
    rv.set(v8::Integer::new(scope, attrs as i32));
    v8::Intercepted::kYes
}
