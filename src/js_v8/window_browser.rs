//! Window members that ask something of the browser around the page:
//! `status`, `stop()`, `print()`, `moveTo()` and its kin, `external`.
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-window-object>
//!
//! Most do nothing, by the standard or because Aurora has no such thing:
//! no status text or printing, and pages don't move the user's window.

use super::location::interface_template;
use super::node_create::v8_str;
use super::registry::NodeRegistry;
use super::runtime::type_error;
use super::window_members::{define_accessor, getter, readonly, replaceable};

/// Installs the members on the current context's global object.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let status_getter = getter(scope, "status", status, None);
    let setter = v8::Function::builder(set_status)
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window.status setter");
    setter.set_name(v8_str(scope, "set status"));
    define_accessor(scope, global, "status", status_getter, setter.into());
    readonly(scope, global, "originAgentCluster", origin_agent_cluster);
    operation(scope, global, "stop", 0, stop);
    for name in ["print", "captureEvents", "releaseEvents"] {
        operation(scope, global, name, 0, nothing);
    }
    for name in ["moveTo", "moveBy", "resizeTo", "resizeBy"] {
        operation(scope, global, name, 2, move_window);
    }
    if let Some(external) = external(scope, global) {
        replaceable(scope, global, "external", external.into());
    }
}

fn operation(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let key = v8_str(scope, name);
    let function = v8::Function::builder(callback)
        .data(key.into())
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window operation");
    function.set_name(key);
    object.set(scope, key.into(), function.into());
}

fn nothing(_: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {}

/// `moveTo()` and the others, whose name is the data: tabs can't move their
/// window, but the arguments count.
fn move_window(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if args.length() < 2 {
        let name = args.data().to_rust_string_lossy(scope);
        let message = format!(
            "Failed to execute '{name}' on 'Window': 2 arguments required, but only {} present.",
            args.length()
        );
        return type_error(scope, &message);
    }
    // Converting them may run script, and throw.
    let _ = args
        .get(0)
        .int32_value(scope)
        .and_then(|_| args.get(1).int32_value(scope));
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-window-stop>:
/// calls off a navigation that has been asked for.
fn stop(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() {
        registry.pending_navigation.borrow_mut().take();
    }
}

fn status(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() {
        retval.set(v8_str(scope, &registry.status.borrow()).into());
    }
}

/// `status` keeps its text, which nobody sees.
fn set_status(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    // Converting to a string may run script, so it comes before the borrow.
    let Some(text) = args.get(0).to_string(scope) else {
        return;
    };
    let text = text.to_rust_string_lossy(scope);
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() {
        *registry.status.borrow_mut() = text;
    }
}

/// Aurora never lets pages of different origins reach each other, whatever
/// they set `document.domain` to, so its agent clusters are origin-keyed.
fn origin_agent_cluster(
    _: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set_bool(true);
}

/// The `External` object, whose two methods do nothing by the standard, and
/// its interface.
fn external<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<v8::Object>,
) -> Option<v8::Local<'s, v8::Object>> {
    let template = interface_template(scope, "External");
    let interface = template.get_function(scope)?;
    let key = v8_str(scope, "External");
    let hidden = v8::PropertyAttribute::DONT_ENUM;
    global.define_own_property(scope, key.into(), interface.into(), hidden);
    let key = v8_str(scope, "prototype");
    let prototype = interface.get(scope, key.into())?;
    let prototype = v8::Local::<v8::Object>::try_from(prototype).ok()?;
    for name in ["AddSearchProvider", "IsSearchProviderInstalled"] {
        operation(scope, prototype, name, 0, nothing);
    }
    let external = template.instance_template(scope).new_instance(scope)?;
    external.set_prototype(scope, prototype.into());
    Some(external)
}
