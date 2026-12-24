//! Which window a platform function runs in.
//!
//! A script may take a function from one window and call it on an object of
//! another: `frame.contentWindow.Node.prototype.appendChild.call(node, …)`.
//! Web IDL then works on the object's own window: that is where its node is
//! registered and where the objects it returns belong. Callbacks look both up
//! in the current context, so the wrapper here enters the object's first.

use v8::MapFnTo;

/// A native function that V8 can call.
pub(crate) trait Callback:
    Copy
    + for<'s, 'i> Fn(
        &mut v8::PinScope<'s, 'i>,
        v8::FunctionCallbackArguments<'s>,
        v8::ReturnValue<'s, v8::Value>,
    )
{
}

impl<F> Callback for F where
    F: Copy
        + for<'s, 'i> Fn(
            &mut v8::PinScope<'s, 'i>,
            v8::FunctionCallbackArguments<'s>,
            v8::ReturnValue<'s, v8::Value>,
        )
{
}

/// `callback`, run in the window its receiver belongs to.
pub(crate) fn in_own_window<F: Callback>(callback: F) -> v8::FunctionCallback {
    as_callback(move |scope: &mut v8::PinScope<'_, '_>, args, rv| {
        match other_window(scope, args.this()) {
            Some(window) => {
                let scope = &mut v8::ContextScope::new(scope, window);
                callback(scope, args, rv);
            }
            None => callback(scope, args, rv),
        }
    })
    .map_fn_to()
}

/// Has the compiler accept a closure for every pair of scope lifetimes.
fn as_callback<F>(callback: F) -> F
where
    F: for<'s, 'i> Fn(
        &mut v8::PinScope<'s, 'i>,
        v8::FunctionCallbackArguments<'s>,
        v8::ReturnValue<'s, v8::Value>,
    ),
{
    callback
}

/// The window `object` belongs to, if that isn't the current one and has the
/// same origin.
fn other_window<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Context>> {
    let current = scope.get_current_context();
    let window = object.get_creation_context(scope)?;
    (window != current
        && window.get_security_token(scope) == current.get_security_token(scope)
        && window.get_slot::<super::registry::NodeRegistry>().is_some())
    .then_some(window)
}
