use crate::blitz_document::BlitzDocument;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::templates;

use super::{
    ComputedStyleData, holder_computed, js_name_to_css_name, read_computed_names,
    read_computed_property, this_computed, throw_readonly_error,
};

pub(super) fn get_property_value(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = this_computed(scope, &args) else {
        return;
    };
    let property = args.get(0).to_rust_string_lossy(scope);
    let val = read_computed_property(&data, &property);
    retval.set(v8_str(scope, &val).into());
}

pub(super) fn get_property_priority(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(_data) = this_computed(scope, &args) else {
        return;
    };
    retval.set(v8_str(scope, "").into());
}

pub(super) fn set_readonly_error(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    if this_computed(scope, &args).is_some() {
        throw_readonly_error(scope);
    }
}

pub(super) fn item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = this_computed(scope, &args) else {
        return;
    };
    let idx = args.get(0).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let names = read_computed_names(&data);
    let name = names.get(idx).map(String::as_str).unwrap_or("");
    retval.set(v8_str(scope, name).into());
}

pub(super) fn get_length(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = holder_computed(scope, &args) else {
        return;
    };
    let len = read_computed_names(&data).len() as u32;
    retval.set(v8::Integer::new_from_unsigned(scope, len).into());
}

pub(super) fn get_css_text(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if holder_computed(scope, &args).is_some() {
        retval.set(v8_str(scope, "").into());
    }
}

pub(super) fn set_css_text(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    _value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) {
    if holder_computed(scope, &args).is_some() {
        throw_readonly_error(scope);
    }
}

pub(super) fn get_parent_rule(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if holder_computed(scope, &args).is_some() {
        retval.set(v8::null(scope).into());
    }
}

fn native_holder(
    scope: &v8::PinScope<'_, '_>,
    args: &v8::PropertyCallbackArguments,
) -> Option<ComputedStyleData> {
    templates::computed_style_handle(scope, args.holder())
}

fn resolve_named_css_property(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: &v8::PropertyCallbackArguments,
) -> Option<(ComputedStyleData, String)> {
    let data = native_holder(scope, args)?;
    let js_name = name.to_rust_string_lossy(scope);
    let css_name = js_name_to_css_name(&js_name)?;
    BlitzDocument::is_exposed_non_custom_property(&css_name).then_some((data, css_name))
}

pub(super) fn named_getter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some((data, css_name)) = resolve_named_css_property(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    let val = read_computed_property(&data, &css_name);
    retval.set(v8_str(scope, &val).into());
    v8::Intercepted::kYes
}

pub(super) fn named_setter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    _value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) -> v8::Intercepted {
    if resolve_named_css_property(scope, name, &args).is_some() {
        throw_readonly_error(scope);
        return v8::Intercepted::kYes;
    }
    v8::Intercepted::kNo
}

pub(super) fn named_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if resolve_named_css_property(scope, name, &args).is_some() {
        retval.set(v8::Integer::new(scope, 0));
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

pub(super) fn named_enumerator(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(data) = native_holder(scope, &args) else {
        return;
    };
    let items: Vec<v8::Local<v8::Value>> = read_computed_names(&data)
        .iter()
        .map(|name| v8_str(scope, name).into())
        .collect();
    retval.set(v8::Array::new_with_elements(scope, &items));
}

pub(super) fn indexed_getter(
    scope: &mut v8::PinScope<'_, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(data) = native_holder(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    let names = read_computed_names(&data);
    let Some(name) = names.get(index as usize) else {
        return v8::Intercepted::kNo;
    };
    retval.set(v8_str(scope, name).into());
    v8::Intercepted::kYes
}

pub(super) fn indexed_query(
    scope: &mut v8::PinScope<'_, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(data) = native_holder(scope, &args) else {
        return v8::Intercepted::kNo;
    };
    if (index as usize) < read_computed_names(&data).len() {
        retval.set(v8::Integer::new(scope, 0));
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

pub(super) fn indexed_enumerator(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(data) = native_holder(scope, &args) else {
        return;
    };
    let count = read_computed_names(&data).len() as u32;
    let items: Vec<v8::Local<v8::Value>> = (0..count)
        .map(|idx| v8::Integer::new_from_unsigned(scope, idx).into())
        .collect();
    retval.set(v8::Array::new_with_elements(scope, &items));
}
