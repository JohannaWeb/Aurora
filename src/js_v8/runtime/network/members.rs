//! `Response.type`, `url` and `redirected`, and `Response.error()`. Their
//! values are the engine's, not the page's, so they live in private symbols
//! behind prototype accessors.
//! <https://fetch.spec.whatwg.org/#response-class>

use super::headers::{self, Guard};
use crate::fetch::{Mode, RedirectMode};
use crate::js_v8::internals;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime::type_error;
use v8::MapFnTo;

const ATTRIBUTES: [&str; 3] = ["type", "url", "redirected"];

const MODES: [(&str, Mode); 3] = [
    ("same-origin", Mode::SameOrigin),
    ("no-cors", Mode::NoCors),
    ("cors", Mode::Cors),
];

const REDIRECTS: [(&str, RedirectMode); 3] = [
    ("follow", RedirectMode::Follow),
    ("error", RedirectMode::Error),
    ("manual", RedirectMode::Manual),
];

/// Defines the members. Call after the script that defines the interfaces.
pub(in crate::js_v8::runtime) fn install(scope: &mut v8::PinScope<'_, '_>) {
    internals::set_fn(scope, "__aurora_describe_response__", describe_response);
    let global = scope.get_current_context().global(scope);
    let Some(prototype) = object_member(scope, global, "Response")
        .and_then(|response| object_member(scope, response, "prototype"))
    else {
        return;
    };
    for (index, name) in ATTRIBUTES.iter().enumerate() {
        let index = v8::Integer::new_from_unsigned(scope, index as u32);
        let data = v8::Array::new_with_elements(scope, &[index.into(), prototype.into()]);
        let getter = attribute.map_fn_to();
        let data = Some(data.into());
        crate::js_v8::location::accessor(scope, prototype, name, getter, None, data, true);
    }
    if let Some(response) = object_member(scope, global, "Response")
        && let Some(function) = v8::Function::builder(error)
            .data(response.into())
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope)
    {
        let name = v8_str(scope, "error");
        function.set_name(name);
        response.set(scope, name.into(), function.into());
    }
}

/// The mode and redirect mode a request names; `fetch()`'s defaults if it
/// names none, as `XMLHttpRequest` does.
pub(in crate::js_v8::runtime) fn request_options(
    mode: &str,
    redirect: &str,
) -> (Mode, RedirectMode) {
    fn find<T: Copy>(values: &[(&str, T)], text: &str, default: T) -> T {
        let found = values.iter().find(|(name, _)| *name == text);
        found.map_or(default, |(_, value)| *value)
    }
    (
        find(&MODES, mode, Mode::Cors),
        find(&REDIRECTS, redirect, RedirectMode::Follow),
    )
}

/// `(response, source)`: gives `response` the type, URL and redirect flag of
/// `source`, a fetch result or the response it was cloned from. Script can't
/// change the headers of what was fetched.
fn describe_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let (Ok(response), Ok(source)) = (
        v8::Local::<v8::Object>::try_from(args.get(0)),
        v8::Local::<v8::Object>::try_from(args.get(1)),
    ) {
        for name in ATTRIBUTES {
            let key = v8_str(scope, name);
            if let Some(value) = source.get(scope, key.into()) {
                set_private(scope, response, name, value);
            }
        }
        let guard = match object_member(scope, source, "headers") {
            Some(headers) => headers::guard(scope, headers),
            None => Guard::Immutable,
        };
        if let Some(headers) = object_member(scope, response, "headers") {
            headers::set_guard(scope, headers, guard);
        }
    }
    rv.set(args.get(0));
}

/// <https://fetch.spec.whatwg.org/#dom-response-error>
fn error(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let init = v8::Object::new(scope);
    let key = v8_str(scope, "status");
    let zero = v8::Integer::new(scope, 0);
    init.set(scope, key.into(), zero.into());
    let null = v8::null(scope).into();
    if let Ok(constructor) = v8::Local::<v8::Function>::try_from(args.data())
        && let Some(response) = constructor.new_instance(scope, &[null, init.into()])
    {
        if let Some(headers) = object_member(scope, response, "headers") {
            headers::set_guard(scope, headers, Guard::Immutable);
        }
        let kind = v8_str(scope, "error");
        set_private(scope, response, "type", kind.into());
        rv.set(response.into());
    }
}

fn attribute(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Ok(data) = v8::Local::<v8::Object>::try_from(args.data()) else {
        return;
    };
    let index = data.get_index(scope, 0).and_then(|i| i.uint32_value(scope));
    let Some(name) = index.and_then(|index| ATTRIBUTES.get(index as usize)) else {
        return;
    };
    let this = args.this();
    if let Some(value) = private(scope, this, name) {
        rv.set(value);
        return;
    }
    // A response the page made has the defaults.
    let prototype = data.get_index(scope, 1);
    let mut parent = this.get_prototype(scope);
    while let Some(object) = parent.and_then(|p| v8::Local::<v8::Object>::try_from(p).ok()) {
        if prototype.is_some_and(|prototype| object.strict_equals(prototype)) {
            match *name {
                "type" => rv.set(v8_str(scope, "default").into()),
                "redirected" => rv.set_bool(false),
                _ => rv.set(v8_str(scope, "").into()),
            }
            return;
        }
        parent = object.get_prototype(scope);
    }
    illegal_invocation(scope);
}

pub(super) fn illegal_invocation(scope: &mut v8::PinScope<'_, '_>) {
    type_error(scope, "Illegal invocation");
}

fn private_key<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, &format!("aurora.fetch.{name}"));
    v8::Private::for_api(scope, Some(name))
}

pub(super) fn private<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = private_key(scope, name);
    object
        .get_private(scope, key)
        .filter(|value| !value.is_undefined())
}

pub(super) fn set_private(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
    value: v8::Local<v8::Value>,
) {
    let key = private_key(scope, name);
    object.set_private(scope, key, value);
}

pub(super) fn object_member<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
}
