//! Native `URL` and `URLSearchParams`: <https://url.spec.whatwg.org/#api>.
//!
//! Each object keeps its state in a private string: a `URL` its serialization,
//! a `URLSearchParams` its list in `application/x-www-form-urlencoded` form,
//! which loses nothing. So script's garbage collector owns all of it.

mod init;
mod interface;
mod iterator;
mod search_params;

use super::node_create::v8_str;
use v8::MapFnTo;

pub(super) use init::{from_object, sequence};
pub(super) use iterator::{PairIterable, install as install_iteration};
pub(super) use search_params::is_search_params;

/// Names and values, in order.
pub(super) type Pairs = Vec<(String, String)>;

/// What the current realm needs to make its own objects.
struct Realm {
    url: v8::Global<v8::Function>,
    search_params: v8::Global<v8::Function>,
}

/// Define `URL` and `URLSearchParams` on the current context's global.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let search_params = search_params::install(scope);
    let url = interface::install(scope);
    let realm = Realm {
        url: v8::Global::new(scope, url),
        search_params: v8::Global::new(scope, search_params),
    };
    let context = scope.get_current_context();
    context.set_slot(std::rc::Rc::new(realm));
}

/// A constructor with its class string.
pub(super) fn constructor_template<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    length: i32,
    construct: impl MapFnTo<v8::FunctionCallback>,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let template = v8::FunctionTemplate::builder(construct)
        .length(length)
        .build(scope);
    let name = v8_str(scope, name);
    template.set_class_name(name);
    template.read_only_prototype();
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    template
}

pub(super) fn method(
    scope: &mut v8::PinScope<'_, '_>,
    target: &v8::Template,
    name: &str,
    length: i32,
    callback: impl MapFnTo<v8::FunctionCallback>,
) {
    let function = super::bindings::function(scope, callback.map_fn_to(), name, length);
    target.set(v8_str(scope, name).into(), function.into());
}

pub(super) fn define_global<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    template: v8::Local<'s, v8::FunctionTemplate>,
) -> v8::Local<'s, v8::Function> {
    let constructor = template.get_function(scope).expect("interface constructor");
    let global = scope.get_current_context().global(scope);
    let name = v8_str(scope, name);
    let attributes = v8::PropertyAttribute::DONT_ENUM;
    global.define_own_property(scope, name.into(), constructor.into(), attributes);
    constructor
}

fn private_key<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, &format!("aurora.{name}"));
    v8::Private::for_api(scope, Some(name))
}

/// The private `name` of `object`, if it has one.
pub(super) fn private<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = private_key(scope, name);
    let value = object.get_private(scope, key)?;
    (!value.is_undefined()).then_some(value)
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

/// Like [`private`] for a string. Throws if `object` is not of the interface
/// that has this private.
pub(super) fn state(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> Option<String> {
    match private(scope, object, name) {
        Some(state) => Some(state.to_rust_string_lossy(scope)),
        None => {
            type_error(scope, "Illegal invocation");
            None
        }
    }
}

pub(super) fn set_state(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
    state: &str,
) {
    let state = v8_str(scope, state);
    set_private(scope, object, name, state.into());
}

/// Convert to a `USVString`. `None` with an exception pending if that throws.
pub(super) fn string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<v8::Value>,
) -> Option<String> {
    Some(value.to_string(scope)?.to_rust_string_lossy(scope))
}

/// Throws, and returns false, if fewer than `count` arguments were passed.
pub(super) fn require_arguments(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    context: &str,
    count: i32,
) -> bool {
    let present = args.length();
    if present < count {
        let plural = if count == 1 { "" } else { "s" };
        let message = format!(
            "Failed to {context}: {count} argument{plural} required, but only {present} present."
        );
        type_error(scope, &message);
    }
    present >= count
}

fn type_error(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    super::runtime::type_error(scope, message);
}
