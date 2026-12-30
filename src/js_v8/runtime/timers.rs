use std::time::Duration;

use super::super::capture::TimerEntry;
use super::{ctx_registry, ctx_window, v8_str};

fn type_error(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    let message = v8_str(scope, message);
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

pub(super) fn set_timeout(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    add_timer(scope, args, &mut retval, false);
}

pub(super) fn set_interval(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    add_timer(scope, args, &mut retval, true);
}

/// The function to call when a timer is due. Anything but a function is the
/// text of a script, compiled each time it runs.
/// <https://html.spec.whatwg.org/multipage/timers-and-user-prompts.html#timer-initialisation-steps>
fn timer_handler<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    handler: v8::Local<v8::Value>,
) -> Option<v8::Local<'s, v8::Function>> {
    if let Ok(function) = v8::Local::<v8::Function>::try_from(handler) {
        return Some(v8::Local::new(scope, function));
    }
    let source = handler.to_string(scope)?;
    // Compiling natively skips V8's own check for a sandboxed frame.
    if !ctx_registry(scope)?.frame_policy.scripts_allowed {
        return None;
    }
    v8::Function::builder(run_source)
        .data(source.into())
        .build(scope)
}

fn run_source(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    // The caller reports what this throws, a syntax error included.
    if let Ok(source) = v8::Local::<v8::String>::try_from(args.data())
        && let Some(script) = v8::Script::compile(scope, source, None)
    {
        script.run(scope);
    }
}

fn add_timer(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
    is_interval: bool,
) {
    if args.length() == 0 {
        return type_error(scope, "A timer handler is required");
    }
    let Some(callback) = timer_handler(scope, args.get(0)) else {
        return;
    };
    let Some(delay_ms) = args.get(1).int32_value(scope) else {
        return;
    };
    let duration = Duration::from_millis(delay_ms.max(0) as u64);
    let arguments = (2..args.length())
        .map(|i| v8::Global::new(scope, args.get(i)))
        .collect();

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let id = window_rc.borrow_mut().add_timer(TimerEntry {
        callback: v8::Global::new(scope, callback),
        arguments,
        deadline: crate::clock::now() + duration,
        interval: is_interval.then_some(duration),
    });

    retval.set(v8::Integer::new(scope, id as i32).into());
}

pub(super) fn clear_timer(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let Some(id) = args.get(0).int32_value(scope) else {
        return;
    };

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    window_rc.borrow_mut().timers.remove(&(id as u32));
}

pub(super) fn request_animation_frame(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let callback = args.get(0);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return type_error(scope, "Expected an animation frame callback");
    };
    let callback_global = v8::Global::new(scope, callback);

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let mut window = window_rc.borrow_mut();
    let id = loop {
        let id = window.next_raf_id;
        window.next_raf_id = id.wrapping_add(1);
        if !window.animation_frames.contains_key(&id) {
            break id;
        }
    };
    window.animation_frames.insert(id, callback_global);
    retval.set_uint32(id);
}

pub(super) fn cancel_animation_frame(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    if args.length() == 0 {
        return type_error(scope, "An animation frame handle is required");
    }
    let Some(id) = args.get(0).uint32_value(scope) else {
        return;
    };

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    window_rc.borrow_mut().animation_frames.remove(&id);
}
