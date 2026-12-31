//! What the interfaces of `navigator`'s objects are made with.

use super::super::dom_exception;
use super::super::location::{accessor, interface_template};
use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use crate::js_v8::receiver::{Callback, in_own_window};

/// The interface object `name` on `global`, its template and its prototype.
pub(in crate::js_v8) fn interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    name: &str,
) -> (
    v8::Local<'s, v8::FunctionTemplate>,
    Option<v8::Local<'s, v8::Object>>,
) {
    let template = interface_template(scope, name);
    let prototype = expose(scope, global, template, name);
    (template, prototype)
}

/// Puts the interface object of a finished `template` on `global` and returns
/// its prototype.
pub(in crate::js_v8) fn expose<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    template: v8::Local<'s, v8::FunctionTemplate>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let ctor = template.get_function(scope).expect("interface object");
    let key = v8_str(scope, name);
    let hidden = v8::PropertyAttribute::DONT_ENUM;
    global.define_own_property(scope, key.into(), ctor.into(), hidden);
    let key = v8_str(scope, "prototype");
    ctor.get(scope, key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok())
}

/// Chain the interface object `name` and its prototype to `EventTarget`'s.
pub(in crate::js_v8) fn inherit_event_target<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(parent) = registry
        .interface_prototypes
        .borrow()
        .get("EventTarget")
        .map(|parent| v8::Local::new(scope, parent))
    else {
        return;
    };
    let _ = prototype.set_prototype(scope, parent.into());
    let key = v8_str(scope, name);
    let (Some(ctor), Some(parent_ctor)) = (
        global.get(scope, key.into()),
        global.get(scope, v8_str(scope, "EventTarget").into()),
    ) else {
        return;
    };
    if let Ok(ctor) = v8::Local::<v8::Object>::try_from(ctor) {
        let _ = ctor.set_prototype(scope, parent_ctor);
    }
}

pub(super) fn illegal_invocation(scope: &mut v8::PinScope<'_, '_>) {
    let message = v8_str(scope, "Illegal invocation");
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

/// Define a configurable, writable operation `name` on `prototype`.
pub(in crate::js_v8) fn operation<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
    length: i32,
    callback: impl Callback,
    data: Option<v8::Local<'s, v8::Value>>,
) {
    let mut builder = v8::FunctionTemplate::builder_raw(in_own_window(callback))
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw);
    if let Some(data) = data {
        builder = builder.data(data);
    }
    let function = builder
        .build(scope)
        .get_function(scope)
        .expect("operation function");
    let key = v8_str(scope, name);
    prototype.define_own_property(
        scope,
        key.into(),
        function.into(),
        v8::PropertyAttribute::NONE,
    );
}

/// Why an operation that returns a promise fails.
pub(in crate::js_v8) enum Failure {
    /// With a `TypeError`; the message follows "Failed to execute …".
    Type(String),
    /// With a `DOMException` of this name and message.
    Dom(&'static str, &'static str),
    /// With what script just threw.
    Thrown,
}

/// Returns a promise for what `steps` answer; it also carries their errors,
/// as WebIDL asks. `operation` is like `'query' on 'Permissions'`.
pub(in crate::js_v8) fn settle<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    mut rv: v8::ReturnValue,
    operation: &str,
    steps: impl for<'a> FnOnce(&mut v8::PinScope<'s, 'a>) -> Result<v8::Local<'s, v8::Value>, Failure>,
) {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    rv.set(resolver.get_promise(scope).into());
    let outcome = {
        v8::tc_scope!(let tc, scope);
        steps(tc).map_err(|failure| {
            let thrown = tc.exception();
            (failure, thrown.map(|thrown| v8::Global::new(tc, thrown)))
        })
    };
    let error = match outcome {
        Ok(value) => {
            resolver.resolve(scope, value);
            return;
        }
        Err((Failure::Type(message), _)) => {
            let message = format!("Failed to execute {operation}: {message}");
            let message = v8_str(scope, &message);
            Some(v8::Exception::type_error(scope, message))
        }
        Err((Failure::Dom(name, message), _)) => dom_exception::create(scope, name, message),
        Err((Failure::Thrown, thrown)) => thrown.map(|thrown| v8::Local::new(scope, thrown)),
    };
    if let Some(error) = error {
        resolver.reject(scope, error);
    }
}

/// An event handler IDL attribute, whose value each object keeps privately.
pub(in crate::js_v8) struct EventHandler<'s>(v8::Local<'s, v8::String>);

/// Defines the event handler `name` on the `prototype` of `interface`.
pub(in crate::js_v8) fn event_handler<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    interface: &str,
    name: &str,
) -> EventHandler<'s> {
    let key = EventHandler::new(scope, interface, name);
    let getter = in_own_window(handler_get);
    let setter = Some(in_own_window(handler_set));
    accessor(
        scope,
        prototype,
        name,
        getter,
        setter,
        Some(key.0.into()),
        true,
    );
    key
}

impl<'s> EventHandler<'s> {
    pub(in crate::js_v8) fn new(
        scope: &mut v8::PinScope<'s, '_>,
        interface: &str,
        name: &str,
    ) -> Self {
        Self(v8_str(scope, &format!("{interface}.{name}")))
    }

    /// Gives `object` the attribute; other objects are no valid `this`.
    pub(in crate::js_v8) fn start(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        object: v8::Local<v8::Object>,
    ) {
        let key = v8::Private::for_api(scope, Some(self.0));
        let none = v8::null(scope);
        object.set_private(scope, key, none.into());
    }
}

/// The current value of the attribute in `data`, and its key; throws if
/// `this` doesn't have it.
fn handler<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
) -> Option<(v8::Local<'s, v8::Private>, v8::Local<'s, v8::Value>)> {
    let name = v8::Local::<v8::String>::try_from(args.data()).ok()?;
    let key = v8::Private::for_api(scope, Some(name));
    let value = args.this().get_private(scope, key)?;
    if value.is_undefined() {
        illegal_invocation(scope);
        return None;
    }
    Some((key, value))
}

pub(in crate::js_v8) fn handler_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some((_, value)) = handler(scope, &args) {
        rv.set(value);
    }
}

/// An object is kept, anything else clears the handler.
pub(in crate::js_v8) fn handler_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if let Some((key, _)) = handler(scope, &args) {
        let value = match args.get(0) {
            value if value.is_object() => value,
            _ => v8::null(scope).into(),
        };
        args.this().set_private(scope, key, value);
    }
}
