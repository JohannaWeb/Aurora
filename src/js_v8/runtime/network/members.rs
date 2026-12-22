//! `Response.type`, `url` and `redirected`, `Response.error()`, and
//! `Request.mode` and `redirect`. Their values are the engine's, not the
//! page's, so they live in private symbols behind prototype accessors.
//! <https://fetch.spec.whatwg.org/#response-class>

use crate::fetch::{Mode, RedirectMode};
use crate::js_v8::internals;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime::type_error;
use v8::MapFnTo;

/// Interface, attribute.
const ATTRIBUTES: [(&str, &str); 5] = [
    ("Response", "type"),
    ("Response", "url"),
    ("Response", "redirected"),
    ("Request", "mode"),
    ("Request", "redirect"),
];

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
    internals::set_fn(scope, "__aurora_init_request__", init_request);
    let global = scope.get_current_context().global(scope);
    for (index, (interface, name)) in ATTRIBUTES.iter().enumerate() {
        let Some(prototype) = object_member(scope, global, interface)
            .and_then(|interface| object_member(scope, interface, "prototype"))
        else {
            continue;
        };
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

/// The mode and redirect mode of `fetch(input, init)` or
/// `new Request(input, init)`. None if it threw.
pub(in crate::js_v8::runtime) fn request_options(
    scope: &mut v8::PinScope<'_, '_>,
    input: v8::Local<v8::Value>,
    init: v8::Local<v8::Value>,
) -> Option<(Mode, RedirectMode)> {
    let mode = option(scope, input, init, "mode", "RequestMode", &MODES)?;
    let redirect = option(
        scope,
        input,
        init,
        "redirect",
        "RequestRedirect",
        &REDIRECTS,
    )?;
    Some((
        mode.unwrap_or(Mode::Cors),
        redirect.unwrap_or(RedirectMode::Follow),
    ))
}

/// The enumeration member `init` names, or else the one the `Request`
/// `input` has. The outer None means it threw.
fn option<T: Copy>(
    scope: &mut v8::PinScope<'_, '_>,
    input: v8::Local<v8::Value>,
    init: v8::Local<v8::Value>,
    name: &str,
    enumeration: &str,
    values: &[(&str, T)],
) -> Option<Option<T>> {
    let find = |text: &str| values.iter().find(|(key, _)| *key == text);
    if let Ok(init) = v8::Local::<v8::Object>::try_from(init) {
        let key = v8_str(scope, name);
        let value = init.get(scope, key.into())?;
        if !value.is_undefined() {
            let text = value.to_string(scope)?.to_rust_string_lossy(scope);
            let found = find(&text);
            if found.is_none() {
                let message = format!(
                    "The provided value '{text}' is not a valid enum value of type {enumeration}."
                );
                type_error(scope, &message);
                return None;
            }
            return Some(found.map(|(_, value)| *value));
        }
    }
    let inherited = v8::Local::<v8::Object>::try_from(input)
        .ok()
        .and_then(|request| private(scope, request, name))
        .map(|value| value.to_rust_string_lossy(scope));
    Some(inherited.and_then(|text| find(&text).map(|(_, value)| *value)))
}

/// `(request, input, init)`: validates and stores the options.
fn init_request(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Ok(request) = v8::Local::<v8::Object>::try_from(args.get(0)) else {
        return;
    };
    let Some((mode, redirect)) = request_options(scope, args.get(1), args.get(2)) else {
        return;
    };
    let mode = MODES.iter().find(|(_, value)| *value == mode);
    let redirect = REDIRECTS.iter().find(|(_, value)| *value == redirect);
    for (name, value) in [
        ("mode", mode.map(|(name, _)| *name)),
        ("redirect", redirect.map(|(name, _)| *name)),
    ] {
        let value = v8_str(scope, value.unwrap_or_default());
        set_private(scope, request, name, value.into());
    }
}

/// `(response, source)`: gives `response` the type, URL and redirect flag of
/// `source`, a fetch result or the response it was cloned from.
fn describe_response(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let (Ok(response), Ok(source)) = (
        v8::Local::<v8::Object>::try_from(args.get(0)),
        v8::Local::<v8::Object>::try_from(args.get(1)),
    ) {
        for name in ["type", "url", "redirected"] {
            let key = v8_str(scope, name);
            if let Some(value) = source.get(scope, key.into()) {
                set_private(scope, response, name, value);
            }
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
    let Some((_, name)) = index.and_then(|index| ATTRIBUTES.get(index as usize)) else {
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
    type_error(scope, "Illegal invocation");
}

fn private_key<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, &format!("aurora.fetch.{name}"));
    v8::Private::for_api(scope, Some(name))
}

fn private<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = private_key(scope, name);
    object
        .get_private(scope, key)
        .filter(|value| !value.is_undefined())
}

fn set_private(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
    value: v8::Local<v8::Value>,
) {
    let key = private_key(scope, name);
    object.set_private(scope, key, value);
}

fn object_member<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
}
