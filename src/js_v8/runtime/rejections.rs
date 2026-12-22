//! Rejected promises nobody handles: `unhandledrejection`,
//! `rejectionhandled`, and a line in the log.
//! <https://html.spec.whatwg.org/multipage/webappapis.html#unhandled-promise-rejections>

use std::cell::RefCell;

use super::super::capture::TimerEntry;
use super::super::history::fire_at_window;
use super::ctx_window;
use v8::MapFnTo;

/// A window's rejected promises.
#[derive(Default)]
pub(super) struct Rejections {
    /// Without a handler so far; the window hears about them in a task.
    pending: RefCell<Vec<v8::Global<v8::Promise>>>,
    /// The window heard about these, which may still get a handler.
    reported: RefCell<Vec<v8::Weak<v8::Promise>>>,
}

/// <https://html.spec.whatwg.org/multipage/webappapis.html#the-hostpromiserejectiontracker-implementation>
pub(super) unsafe extern "C" fn track(message: v8::PromiseRejectMessage) {
    v8::callback_scope!(unsafe scope, &message);
    v8::scope!(let scope, scope);
    let promise = message.get_promise();
    let Some(context) = promise.get_creation_context(scope) else {
        return;
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    let Some(rejections) = context.get_slot::<Rejections>() else {
        return;
    };
    match message.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
            let mut pending = rejections.pending.borrow_mut();
            if pending.is_empty() {
                queue_task(scope, notify, Vec::new());
            }
            pending.push(v8::Global::new(scope, promise));
        }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
            rejections.pending.borrow_mut().retain(|p| *p != promise);
            let mut reported = rejections.reported.borrow_mut();
            let known = reported
                .iter()
                .position(|p| p.to_local(scope).is_some_and(|p| p == promise));
            if let Some(index) = known {
                reported.swap_remove(index);
                let promise: v8::Local<v8::Value> = promise.into();
                let promise = v8::Global::new(scope, promise);
                queue_task(scope, handled, vec![promise]);
            }
        }
        _ => {}
    }
}

/// Runs `callback` as a task of its own, after the microtasks.
fn queue_task(
    scope: &mut v8::PinScope<'_, '_>,
    callback: impl MapFnTo<v8::FunctionCallback>,
    arguments: Vec<v8::Global<v8::Value>>,
) {
    if let Some(function) = v8::Function::new(scope, callback)
        && let Some(window) = ctx_window(scope)
    {
        window.borrow_mut().add_timer(TimerEntry {
            callback: v8::Global::new(scope, function),
            arguments,
            deadline: crate::clock::now(),
            interval: None,
        });
    }
}

/// Tells the window about the rejections that still have no handler.
fn notify(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(rejections) = scope.get_current_context().get_slot::<Rejections>() else {
        return;
    };
    let pending = rejections.pending.take();
    rejections.reported.borrow_mut().retain(|p| !p.is_empty());
    for promise in pending {
        let promise = v8::Local::new(scope, promise);
        if promise.has_handler() {
            continue;
        }
        if fire(scope, "unhandledrejection", promise, true) {
            let reason = promise.result(scope);
            let reason = describe(scope, reason);
            log::warn!(target: "aurora::js", "[JS] unhandled rejection: {reason}");
        }
        if !promise.has_handler() {
            let promise = v8::Weak::new(scope, promise);
            rejections.reported.borrow_mut().push(promise);
        }
    }
}

/// A rejection the window heard about has a handler now.
fn handled(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Ok(promise) = v8::Local::<v8::Promise>::try_from(args.get(0)) {
        fire(scope, "rejectionhandled", promise, false);
    }
}

/// Returns false if a listener cancelled the event.
fn fire(
    scope: &mut v8::PinScope<'_, '_>,
    event_type: &str,
    promise: v8::Local<v8::Promise>,
    cancelable: bool,
) -> bool {
    let reason = promise.result(scope);
    let promise = v8::Local::new(scope, promise);
    let cancelable = v8::Boolean::new(scope, cancelable);
    let init = [
        ("promise", promise.into()),
        ("reason", reason),
        ("cancelable", cancelable.into()),
    ];
    fire_at_window(scope, "PromiseRejectionEvent", event_type, &init)
}

/// An error's stack, or the value as text.
pub(super) fn describe(scope: &mut v8::PinScope<'_, '_>, reason: v8::Local<v8::Value>) -> String {
    v8::tc_scope!(let scope, scope);
    let key = super::v8_str(scope, "stack");
    v8::Local::<v8::Object>::try_from(reason)
        .ok()
        .filter(|_| reason.is_native_error())
        .and_then(|error| error.get(scope, key.into()))
        .filter(|stack| stack.is_string())
        .or_else(|| reason.to_detail_string(scope).map(Into::into))
        .map(|text| text.to_rust_string_lossy(scope))
        .unwrap_or_default()
}
