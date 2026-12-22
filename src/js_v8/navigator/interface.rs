//! What the interfaces of `navigator`'s objects are made with.

use super::super::location::interface_template;
use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;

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
pub(super) fn expose<'s>(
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
pub(super) fn inherit_event_target<'s>(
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
pub(super) fn operation<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
    data: Option<v8::Local<'s, v8::Value>>,
) {
    let mut builder = v8::FunctionTemplate::builder(callback)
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
