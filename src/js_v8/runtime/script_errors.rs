//! Exceptions nobody caught: the window's `error` event and `reportError()`.
//! <https://html.spec.whatwg.org/multipage/webappapis.html#report-an-exception>

use std::cell::Cell;

use super::super::history::fire_at;
use super::super::registry::NodeRegistry;
use super::super::{window_event, worker};
use super::{ctx_registry, type_error, v8_str};

/// Set while a window hears about an exception, so that one thrown by its
/// `error` listeners is only logged.
#[derive(Default)]
pub(super) struct Reporting(Cell<bool>);

/// Where an exception was thrown, and whether the page may see it.
#[derive(Clone, Default)]
struct Origin {
    url: String,
    line: usize,
    column: usize,
    muted: bool,
}

/// Whether a script from `url` may tell the document about its errors.
pub(super) fn is_same_origin(registry: &NodeRegistry, url: &str) -> bool {
    let document = super::super::location::url(registry);
    document.as_str() == url
        || url::Url::parse(url).is_ok_and(|url| url.origin() == document.origin())
}

/// Calls a page's callback; the window hears about what it throws.
pub(in crate::js_v8) fn call<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: v8::Local<v8::Function>,
    receiver: v8::Local<v8::Value>,
    arguments: &[v8::Local<v8::Value>],
) -> Option<v8::Local<'s, v8::Value>> {
    v8::tc_scope!(let scope, scope);
    scope.set_verbose(true);
    callback.call(scope, receiver, arguments)
}

/// V8 calls this for an exception that no script caught, unless a `TryCatch`
/// that isn't verbose did.
pub(super) unsafe extern "C" fn on_message(
    message: v8::Local<v8::Message>,
    error: v8::Local<v8::Value>,
) {
    v8::callback_scope!(unsafe scope, message);
    v8::scope!(let scope, scope);
    let text = message.get(scope).to_rust_string_lossy(scope);
    let origin = origin(scope, message);
    report(scope, &text, origin, error);
}

/// Logs an exception and fires `error` at the window for it.
fn report(
    scope: &mut v8::PinScope<'_, '_>,
    text: &str,
    origin: Origin,
    error: v8::Local<v8::Value>,
) {
    let stack = super::rejections::describe(scope, error);
    let Origin {
        url, line, column, ..
    } = &origin;
    log::warn!(target: "aurora::js", "{text} ({url}:{line}:{column})\n{stack}");
    if origin.muted {
        let null = v8::null(scope).into();
        fire(scope, "Script error.", &Origin::default(), null);
    } else {
        fire(scope, text, &origin, error);
    }
}

/// Fires `error` at the window for a problem without an exception.
pub(super) fn report_text(scope: &mut v8::PinScope<'_, '_>, text: &str) {
    let url = ctx_registry(scope)
        .map(|registry| super::super::location::url(&registry).to_string())
        .unwrap_or_default();
    let null = v8::null(scope).into();
    let origin = Origin {
        url,
        ..Default::default()
    };
    fire(scope, text, &origin, null);
}

fn origin(scope: &mut v8::PinScope<'_, '_>, message: v8::Local<v8::Message>) -> Origin {
    let mut origin = Origin {
        line: message.get_line_number(scope).unwrap_or(0),
        column: message.get_start_column() + 1,
        ..Default::default()
    };
    let name = message
        .get_script_resource_name(scope)
        .filter(|name| name.is_string());
    if let Some(name) = name {
        origin.url = name.to_rust_string_lossy(scope);
        origin.muted = !message.is_shared_cross_origin();
        return origin;
    }
    // Code from a string, or one of the engine's scripts: it acts for the
    // page script that called it.
    let Some(registry) = ctx_registry(scope) else {
        return origin;
    };
    origin.url = super::super::location::url(&registry).to_string();
    let Some(stack) = message.get_stack_trace(scope) else {
        return origin;
    };
    for index in 0..stack.get_frame_count() {
        if let Some(frame) = stack.get_frame(scope, index)
            && let Some(name) = frame.get_script_name(scope)
        {
            let url = name.to_rust_string_lossy(scope);
            origin.muted = !is_same_origin(&registry, &url);
            if message.is_opaque() {
                origin.url = url;
                origin.line = frame.get_line_number();
                origin.column = frame.get_column();
            }
            break;
        }
    }
    origin
}

/// Fires `error` at the current window or worker. The parent of a worker hears
/// about it too if the worker doesn't cancel the event.
fn fire(
    scope: &mut v8::PinScope<'_, '_>,
    text: &str,
    origin: &Origin,
    error: v8::Local<v8::Value>,
) {
    let Some(reporting) = scope.get_current_context().get_slot::<Reporting>() else {
        return;
    };
    if reporting.0.replace(true) {
        return;
    }
    let target = scope.get_current_context().global(scope);
    let is_unhandled = fire_at_target(scope, target, text, origin, error);
    reporting.0.set(false);
    if is_unhandled && let Some(parent) = worker::parent(scope) {
        let (text, origin) = (text.to_string(), origin.clone());
        parent.post(move |scope, worker| {
            let null = v8::null(scope).into();
            if fire_at_target(scope, worker, &text, &origin, null) {
                fire(scope, &text, &origin, null);
            }
        });
    }
}

/// Returns whether no listener cancelled the event.
fn fire_at_target<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: v8::Local<'s, v8::Object>,
    text: &str,
    origin: &Origin,
    error: v8::Local<v8::Value>,
) -> bool {
    let init = [
        ("message", v8_str(scope, text).into()),
        ("filename", v8_str(scope, &origin.url).into()),
        ("lineno", v8::Number::new(scope, origin.line as f64).into()),
        ("colno", v8::Number::new(scope, origin.column as f64).into()),
        ("error", v8::Local::new(scope, error)),
        ("cancelable", v8::Boolean::new(scope, true).into()),
    ];
    fire_at(scope, target, "ErrorEvent", "error", &init)
}

/// `reportError(e)`, also what the engine's scripts report with.
pub(super) fn report_error(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if args.length() == 0 {
        return type_error(
            scope,
            "Failed to execute 'reportError' on 'Window': 1 argument required, but only 0 present.",
        );
    }
    let error = args.get(0);
    let text = format!("Uncaught {}", error.to_rust_string_lossy(scope));
    let message = v8::Exception::create_message(scope, error);
    let mut origin = origin(scope, message);
    let created =
        v8::Exception::get_stack_trace(scope, error).and_then(|stack| stack.get_frame(scope, 0));
    if let Some(created) = created {
        origin.line = created.get_line_number();
        origin.column = created.get_column();
    }
    report(scope, &text, origin, error);
}

/// <https://html.spec.whatwg.org/multipage/timers-and-user-prompts.html#microtask-queuing>
pub(super) fn queue_microtask(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if args.get(0).is_function() {
        let task = v8::Function::builder(run_microtask).data(args.get(0));
        if let Some(task) = task.build(scope) {
            scope.enqueue_microtask(task);
        }
        return;
    }
    let problem = match args.length() {
        0 => "1 argument required, but only 0 present.",
        _ => "parameter 1 is not of type 'Function'.",
    };
    type_error(
        scope,
        &format!("Failed to execute 'queueMicrotask' on 'Window': {problem}"),
    );
}

fn run_microtask(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Ok(callback) = v8::Local::<v8::Function>::try_from(args.data()) {
        let receiver = v8::undefined(scope).into();
        call(scope, callback, receiver, &[]);
    }
}

/// `invoke(callback, receiver, ...arguments)` for the engine's scripts: calls
/// a page's function, or the `handleEvent` of its listener object.
pub(super) fn invoke(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let arguments: Vec<_> = (2..args.length()).map(|index| args.get(index)).collect();
    if let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) {
        call(scope, callback, args.get(1), &arguments);
        return;
    }
    v8::tc_scope!(let scope, scope);
    scope.set_verbose(true);
    let key = v8_str(scope, "handleEvent");
    let method = v8::Local::<v8::Object>::try_from(args.get(0))
        .ok()
        .and_then(|listener| listener.get(scope, key.into()))
        .and_then(|method| v8::Local::<v8::Function>::try_from(method).ok());
    if let Some(method) = method {
        method.call(scope, args.get(0), &arguments);
    }
}

/// `invokeListener(listener, target, event)`: [`invoke`], with `event` as the
/// `window.event` meanwhile.
pub(super) fn invoke_listener(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    if let Ok(listener) = v8::Local::<v8::Object>::try_from(args.get(0)) {
        window_event::during(scope, listener, args.get(1), args.get(2), |scope| {
            invoke(scope, args, retval);
        });
    }
}

/// `invokeHandler(handler, target, event)`: runs an `on…` handler. Returns
/// whether it cancels the event.
/// <https://html.spec.whatwg.org/multipage/webappapis.html#the-event-handler-processing-algorithm>
pub(super) fn invoke_handler(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let (Ok(handler), Ok(event)) = (
        v8::Local::<v8::Function>::try_from(args.get(0)),
        v8::Local::<v8::Object>::try_from(args.get(2)),
    ) else {
        return;
    };
    let kind = field(scope, event, "type").to_rust_string_lossy(scope);
    let global = scope.get_current_context().global(scope);
    // The window's `onerror` takes the event apart, and cancels with `true`.
    if kind == "error" && args.get(1) == global && is_error_event(scope, event) {
        let arguments = ["message", "filename", "lineno", "colno", "error"]
            .map(|name| field(scope, event, name));
        let result = call(scope, handler, args.get(1), &arguments);
        retval.set_bool(result.is_some_and(|result| result.is_true()));
        return;
    }
    let mut result = None;
    window_event::during(scope, handler.into(), args.get(1), event.into(), |scope| {
        let result_here = call(scope, handler, args.get(1), &[event.into()]);
        result = result_here.map(|result| v8::Global::new(scope, result));
    });
    let result = result.map(|result| v8::Local::new(scope, result));
    retval.set_bool(kind != "beforeunload" && result.is_some_and(|result| result.is_false()));
}

fn is_error_event(scope: &mut v8::PinScope<'_, '_>, event: v8::Local<v8::Object>) -> bool {
    let global = scope.get_current_context().global(scope);
    v8::Local::<v8::Object>::try_from(field(scope, global, "ErrorEvent"))
        .ok()
        .and_then(|interface| event.instance_of(scope, interface))
        .unwrap_or(false)
}

fn field<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> v8::Local<'s, v8::Value> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .unwrap_or_else(|| v8::undefined(scope).into())
}
