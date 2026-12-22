//! Native `Request`: <https://fetch.spec.whatwg.org/#request-class>.
//!
//! `fetch()` works on the request's own state, never on properties a page
//! may have defined on the object. The state is a script object behind a
//! private symbol, so the engine's fetch script can read it too. Bodies are
//! read through a `Response` made of them, which has the same body methods.

mod state;

use self::state::{build, extract_body, is_stream, is_used};
use super::headers;
use super::members::{illegal_invocation, object_member, private, set_private};
use crate::js_v8::internals;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime::type_error;
use v8::MapFnTo;

type Scope<'a, 's, 'i> = &'a mut v8::PinScope<'s, 'i>;
type Object<'s> = v8::Local<'s, v8::Object>;
type Value<'s> = v8::Local<'s, v8::Value>;

const ATTRIBUTES: [&str; 16] = [
    "method",
    "url",
    "headers",
    "destination",
    "referrer",
    "referrerPolicy",
    "mode",
    "credentials",
    "cache",
    "redirect",
    "integrity",
    "keepalive",
    "signal",
    "duplex",
    "bodyUsed",
    "body",
];

const BODY_METHODS: [&str; 5] = ["arrayBuffer", "blob", "bytes", "json", "text"];

const STATE: &str = "request";

/// Interfaces the engine makes instances of, whatever the page does to the
/// globals of these names.
const CONSTRUCTORS: [&str; 6] = [
    "AbortController",
    "AbortSignal",
    "Blob",
    "ReadableStream",
    "Response",
    "URLSearchParams",
];

/// Defines `Request`. Call after the scripts that define `CONSTRUCTORS`.
pub(in crate::js_v8::runtime) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    for name in CONSTRUCTORS {
        if let Some(constructor) = object_member(scope, global, name) {
            set_private(scope, global, name, constructor.into());
        }
    }
    internals::set_fn(scope, "__aurora_request_parts__", parts);
    internals::set_fn(scope, "__aurora_default_type__", default_type);
    let template = v8::FunctionTemplate::builder(construct)
        .length(1)
        .build(scope);
    template.set_class_name(v8_str(scope, "Request"));
    let Some(constructor) = template.get_function(scope) else {
        return;
    };
    let name = v8_str(scope, "Request");
    global.define_own_property(
        scope,
        name.into(),
        constructor.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    let Some(prototype) = object_member(scope, constructor.into(), "prototype") else {
        return;
    };
    for name in ATTRIBUTES {
        let data = Some(v8_str(scope, name).into());
        let getter = attribute.map_fn_to();
        crate::js_v8::location::accessor(scope, prototype, name, getter, None, data, true);
    }
    for name in BODY_METHODS {
        define_method(scope, prototype, name, read_body.map_fn_to());
    }
    define_method(scope, prototype, "clone", clone.map_fn_to());
}

fn define_method(scope: Scope, prototype: Object, name: &str, callback: v8::FunctionCallback) {
    let name = v8_str(scope, name);
    if let Some(function) = v8::Function::builder_raw(callback)
        .data(name.into())
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
    {
        function.set_name(name);
        prototype.set(scope, name.into(), function.into());
    }
}

fn field<'s>(scope: Scope<'_, 's, '_>, object: Object<'s>, name: &str) -> Option<Value<'s>> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .filter(|value| !value.is_undefined())
}

fn set_field(scope: Scope, object: Object, name: &str, value: v8::Local<v8::Value>) {
    let key = v8_str(scope, name);
    object.set(scope, key.into(), value);
}

/// The interface `name` as the engine defined it.
fn constructor<'s>(scope: Scope<'_, 's, '_>, name: &str) -> Option<v8::Local<'s, v8::Function>> {
    let global = scope.get_current_context().global(scope);
    v8::Local::try_from(private(scope, global, name)?).ok()
}

fn create<'s>(scope: Scope<'_, 's, '_>, name: &str, args: &[Value<'s>]) -> Option<Object<'s>> {
    constructor(scope, name)?.new_instance(scope, args)
}

fn state_of<'s>(scope: Scope<'_, 's, '_>, value: Value<'s>) -> Option<Object<'s>> {
    let object = v8::Local::<v8::Object>::try_from(value).ok()?;
    v8::Local::<v8::Object>::try_from(private(scope, object, STATE)?).ok()
}

fn construct<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        type_error(
            scope,
            "Failed to construct 'Request': Please use the 'new' operator.",
        );
        return;
    }
    if args.length() == 0 {
        type_error(
            scope,
            "Failed to construct 'Request': 1 argument required, but only 0 present.",
        );
        return;
    }
    if let Some(state) = build(scope, args.get(0), args.get(1)) {
        set_private(scope, args.this(), STATE, state.into());
    }
}

/// `(input, init)`: the state of the request `fetch(input, init)` makes.
fn parts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(state) = build(scope, args.get(0), args.get(1)) {
        rv.set(state.into());
    }
}

/// The `Response` whose body methods read this request's body.
fn body_holder<'s>(scope: Scope<'_, 's, '_>, state: Object<'s>) -> Option<Object<'s>> {
    if let Some(holder) = field(scope, state, "holder") {
        return v8::Local::<v8::Object>::try_from(holder).ok();
    }
    let body = field(scope, state, "body")?;
    let init = v8::Object::new(scope);
    if let Some(headers) = field(scope, state, "headers") {
        set_field(scope, init, "headers", headers);
    }
    let holder = create(scope, "Response", &[body, init.into()])?;
    set_field(scope, state, "holder", holder.into());
    Some(holder)
}

/// `(headers, body)`: gives a response's headers the type of its body.
fn default_type<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if let Ok(headers) = v8::Local::<v8::Object>::try_from(args.get(0))
        && let Some((_, Some(content_type))) = extract_body(scope, args.get(1))
    {
        headers::set_default(scope, headers, "content-type", &content_type);
    }
}

fn attribute<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(state) = state_of(scope, args.this().into()) else {
        illegal_invocation(scope);
        return;
    };
    let name = args.data().to_rust_string_lossy(scope);
    let value = match name.as_str() {
        "destination" => Some(v8_str(scope, "").into()),
        "duplex" => Some(v8_str(scope, "half").into()),
        "bodyUsed" => {
            let used = is_used(scope, state);
            Some(v8::Boolean::new(scope, used).into())
        }
        "body" => body_holder(scope, state).and_then(|holder| field(scope, holder, "body")),
        // A request always has a signal, if only one that never aborts.
        "signal" if field(scope, state, "signal").is_none_or(|signal| signal.is_null()) => {
            let signal = create(scope, "AbortController", &[])
                .and_then(|controller| field(scope, controller, "signal"));
            if let Some(signal) = signal {
                set_field(scope, state, "signal", signal);
            }
            signal
        }
        name => field(scope, state, name),
    };
    if let Some(value) = value {
        rv.set(value);
    }
}

/// `arrayBuffer()`, `blob()`, `bytes()`, `json()` and `text()`.
fn read_body<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let state = state_of(scope, args.this().into());
    let message = match state {
        None => Some("Illegal invocation"),
        Some(state) if is_used(scope, state) => Some("body stream already read"),
        Some(_) => None,
    };
    if let Some(message) = message {
        let message = v8_str(scope, message);
        let error = v8::Exception::type_error(scope, message);
        if let Some(resolver) = v8::PromiseResolver::new(scope) {
            resolver.reject(scope, error);
            rv.set(resolver.get_promise(scope).into());
        }
        return;
    }
    let name = args.data().to_rust_string_lossy(scope);
    if let Some(holder) = state.and_then(|state| body_holder(scope, state))
        && let Some(method) = object_member(scope, holder, &name)
        && let Ok(method) = v8::Local::<v8::Function>::try_from(method)
        && let Some(result) = method.call(scope, holder.into(), &[])
    {
        rv.set(result);
    }
}

/// <https://fetch.spec.whatwg.org/#dom-request-clone>
fn clone<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(state) = state_of(scope, args.this().into()) else {
        illegal_invocation(scope);
        return;
    };
    if is_used(scope, state) {
        type_error(
            scope,
            "Failed to execute 'clone' on 'Request': Request body is already used",
        );
        return;
    }
    // A stream splits in two; other bodies can be read any number of times.
    let body = field(scope, state, "body");
    let (own, copy) = if body.is_some_and(|body| is_stream(scope, body)) {
        let Some((own, copy)) = tee(scope, state) else {
            return;
        };
        (Some(own), Some(copy))
    } else {
        (body, body)
    };
    // Copied without its body, which would pass to the copy.
    let null = v8::null(scope).into();
    set_field(scope, state, "body", null);
    let clone = build(scope, args.this().into(), null);
    set_field(scope, state, "body", own.unwrap_or(null));
    let Some(clone) = clone else { return };
    set_field(scope, clone, "body", copy.unwrap_or(null));
    if let Some(prototype) = args.this().get_prototype(scope) {
        let request = v8::Object::new(scope);
        request.set_prototype(scope, prototype);
        set_private(scope, request, STATE, clone.into());
        rv.set(request.into());
    }
}

/// Splits the stream that is this request's body.
fn tee<'s>(scope: Scope<'_, 's, '_>, state: Object<'s>) -> Option<(Value<'s>, Value<'s>)> {
    let holder = body_holder(scope, state)?;
    let clone = object_member(scope, holder, "clone")?;
    let clone = v8::Local::<v8::Function>::try_from(clone).ok()?;
    let copy = clone.call(scope, holder.into(), &[])?;
    let copy = v8::Local::<v8::Object>::try_from(copy).ok()?;
    Some((field(scope, holder, "body")?, field(scope, copy, "body")?))
}
