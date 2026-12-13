use std::time::Duration;

use super::ctx_window;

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

fn add_timer(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
    is_interval: bool,
) {
    let callback = args.get(0);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let delay_ms = args.get(1).int32_value(scope).unwrap_or(0).max(0) as u64;
    let duration = Duration::from_millis(delay_ms);

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let mut window = window_rc.borrow_mut();
    let id = window.next_timer_id;
    window.next_timer_id += 1;

    window.timers.push(super::super::capture::TimerEntry {
        id,
        callback: callback_global,
        deadline: crate::clock::now() + duration,
        interval: if is_interval { Some(duration) } else { None },
    });

    retval.set(v8::Integer::new(scope, id as i32).into());
}

pub(super) fn clear_timer(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let id = args.get(0).int32_value(scope).unwrap_or(0) as u32;
    if id == 0 {
        return;
    }

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let mut window = window_rc.borrow_mut();
    window.timers.retain(|t| t.id != id);
}

pub(super) fn request_animation_frame(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let callback = args.get(0);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let mut window = window_rc.borrow_mut();
    let id = window.next_raf_id;
    window.next_raf_id += 1;

    window
        .animation_frames
        .push(super::super::capture::AnimationFrameEntry {
            id,
            callback: callback_global,
        });

    retval.set(v8::Integer::new(scope, id as i32).into());
}

pub(super) fn cancel_animation_frame(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let id = args.get(0).int32_value(scope).unwrap_or(0) as u32;
    if id == 0 {
        return;
    }

    let Some(window_rc) = ctx_window(scope) else {
        return;
    };

    let mut window = window_rc.borrow_mut();
    window.animation_frames.retain(|f| f.id != id);
}
