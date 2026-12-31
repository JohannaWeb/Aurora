//! Window members that report the window itself: its position on the
//! screen (`screenX`, `screenY`, `screenLeft`, `screenTop`), its opener,
//! whether it is a secure context, and its bars (`BarProp`):
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-window-object>.
//!
//! As on any [Global] interface they are accessors on the window itself;
//! assigning a [Replaceable] one replaces it with a plain data property.

use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// The bars a window has; a normal browser window shows them all.
const BARS: &[&str] = &[
    "locationbar",
    "menubar",
    "personalbar",
    "scrollbars",
    "statusbar",
    "toolbar",
];

/// Installs the members on the current context's global object.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    for name in ["screenX", "screenY", "screenLeft", "screenTop"] {
        let zero = v8::Integer::new(scope, 0).into();
        replaceable(scope, global, name, zero);
    }
    let null = v8::null(scope).into();
    replaceable(scope, global, "opener", null);
    super::window_name::install(scope, global);
    let bar_prop = bar_prop_interface(scope, global);
    for &name in BARS {
        let Some(bar) = bar_prop.new_instance(scope) else {
            continue;
        };
        replaceable(scope, global, name, bar.into());
    }
    // Without cross-origin isolation (which Aurora never grants) browsers
    // do not expose SharedArrayBuffer:
    // <https://html.spec.whatwg.org/multipage/webappapis.html#integration-with-the-javascript-agent-cluster-formalism>.
    let key = v8_str(scope, "SharedArrayBuffer");
    let _ = global.delete(scope, key.into());
    readonly(scope, global, "crossOriginIsolated", cross_origin_isolated);
    readonly(scope, global, "isSecureContext", is_secure_context);
}

/// Turns what the engine's setup left on `global` as plain values into the
/// accessors they are on a window. To be called when that is done.
pub(super) fn finish(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let values = ["crypto", "localStorage", "sessionStorage", "trustedTypes"];
    finish_values(scope, global, &values);
    let key = v8_str(scope, "navigator");
    if let Some(navigator) = global.get(scope, key.into()) {
        replaceable(scope, global, "clientInformation", navigator);
    }
    let kept = [
        "devicePixelRatio",
        "performance",
        "screen",
        "visualViewport",
    ];
    finish_replaceable(scope, global, &kept);
    super::window_tree::install(scope, global);
    super::window_event::install(scope, global);
    super::window_browser::install(scope, global);
}

/// Makes the values under `names` read-only accessors.
pub(super) fn finish_values(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    names: &[&str],
) {
    for &name in names {
        let key = v8_str(scope, name);
        let own = global.get_own_property_descriptor(scope, key.into());
        // A sandboxed frame's storage is an accessor already: one that throws.
        let own = own.and_then(|own| v8::Local::<v8::Object>::try_from(own).ok());
        let value = v8_str(scope, "value");
        let value = own.and_then(|own| own.get(scope, value.into()));
        if let Some(value) = value.filter(|value| !value.is_undefined()) {
            let getter = getter(scope, name, read_data, Some(value));
            let undefined = v8::undefined(scope).into();
            define_accessor(scope, global, name, getter, undefined);
        }
    }
}

/// Makes the values under `names` [Replaceable] accessors.
pub(super) fn finish_replaceable(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    names: &[&str],
) {
    for name in names {
        let key = v8_str(scope, name);
        if let Some(value) = global.get(scope, key.into()) {
            replaceable(scope, global, name, value);
        }
    }
}

/// The getter of the attribute `name`.
pub(super) fn getter<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
    data: Option<v8::Local<'s, v8::Value>>,
) -> v8::Local<'s, v8::Function> {
    let mut builder = v8::Function::builder(callback)
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw);
    if let Some(data) = data {
        builder = builder.data(data);
    }
    let getter = builder.build(scope).expect("window getter");
    getter.set_name(v8_str(scope, &format!("get {name}")));
    getter
}

/// Defines `name` on `global` with a getter and a setter, or undefined for
/// none.
pub(super) fn define_accessor(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    getter: v8::Local<v8::Function>,
    setter: v8::Local<v8::Value>,
) {
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter);
    descriptor.set_enumerable(true);
    descriptor.set_configurable(true);
    let key = v8_str(scope, name);
    global.define_property(scope, key.into(), &descriptor);
}

/// Defines `name` on `global` as a getter-only accessor.
pub(super) fn readonly(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let getter = getter(scope, name, callback, None);
    let undefined = v8::undefined(scope).into();
    define_accessor(scope, global, name, getter, undefined);
}

fn cross_origin_isolated(
    _: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set_bool(false);
}

/// Defines `name` on `global` as a [Replaceable] accessor that reads
/// `value`.
pub(super) fn replaceable<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let getter = getter(scope, name, read_data, Some(value));
    define_replaceable(scope, global, name, getter);
}

/// Defines `name` on `global` as a [Replaceable] accessor that calls
/// `callback`.
pub(super) fn replaceable_getter(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let getter = getter(scope, name, callback, None);
    define_replaceable(scope, global, name, getter);
}

fn define_replaceable(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    getter: v8::Local<v8::Function>,
) {
    let key = v8_str(scope, name);
    let setter = v8::Function::builder(replace)
        .data(key.into())
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window setter");
    setter.set_name(v8_str(scope, &format!("set {name}")));
    define_accessor(scope, global, name, getter, setter.into());
}

fn read_data(
    _: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set(args.data());
}

/// [Replaceable]: the assigned value becomes an own data property.
fn replace(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Ok(key) = v8::Local::<v8::Name>::try_from(args.data()) else {
        return;
    };
    let global = scope.get_current_context().global(scope);
    let _ = global.delete(scope, key.into());
    global.create_data_property(scope, key, args.get(0));
}

/// `BarProp`, with `visible` on its prototype; script cannot construct it.
fn bar_prop_interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::ObjectTemplate> {
    let template = v8::FunctionTemplate::new(scope, illegal_constructor);
    let class_name = v8_str(scope, "BarProp");
    template.set_class_name(class_name);
    let visible = v8::FunctionTemplate::builder(visible)
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    visible.set_class_name(v8_str(scope, "get visible"));
    let proto = template.prototype_template(scope);
    proto.set_accessor_property(
        v8_str(scope, "visible").into(),
        Some(visible),
        None,
        v8::PropertyAttribute::NONE,
    );
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    if let Some(constructor) = template.get_function(scope) {
        let mut descriptor =
            v8::PropertyDescriptor::new_from_value_writable(constructor.into(), true);
        descriptor.set_enumerable(false);
        descriptor.set_configurable(true);
        global.define_property(scope, class_name.into(), &descriptor);
    }
    template.instance_template(scope)
}

fn visible(
    _: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set_bool(true);
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let message = v8_str(scope, "Illegal constructor");
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

/// <https://html.spec.whatwg.org/multipage/webappapis.html#secure-context>,
/// for a top-level document: an https/wss/file URL or a loopback host.
fn is_secure_context(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        retval.set_bool(false);
        return;
    };
    retval.set_bool(is_secure(&registry));
}

/// Whether the window of `registry` is a secure context.
pub(super) fn is_secure(registry: &NodeRegistry) -> bool {
    potentially_trustworthy(&registry.origin_url())
}

fn potentially_trustworthy(url: &url::Url) -> bool {
    match url.scheme() {
        "https" | "wss" | "file" => true,
        "http" | "ws" => match url.host() {
            Some(url::Host::Domain(domain)) => {
                domain == "localhost" || domain.ends_with(".localhost")
            }
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::potentially_trustworthy;

    #[test]
    fn secure_contexts_are_https_and_loopback() {
        for (url, secure) in [
            ("https://www.youtube.com/", true),
            ("http://www.youtube.com/", false),
            ("http://127.0.0.1:8771/", true),
            ("http://app.localhost/", true),
            ("http://[::1]/", true),
            ("about:blank", false),
        ] {
            let url = url::Url::parse(url).unwrap();
            assert_eq!(potentially_trustworthy(&url), secure, "{url}");
        }
    }
}
