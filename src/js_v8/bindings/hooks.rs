use crate::js_v8::dom_impl;
use crate::js_v8::editing;
use crate::js_v8::node_create::node_from_js;
use crate::js_v8::registry::NodeRegistry;

pub(super) fn install_hooks(scope: &mut v8::PinScope<'_, '_>) {
    use crate::js_v8::internals::set_fn;
    set_fn(scope, "__aurora_focus_from_click__", focus_from_click);
    // Native hooks the v8_post.js UI-event glue calls.
    set_fn(scope, "__aurora_navigate__", navigate);
    set_fn(scope, "__aurora_activate__", activate);
}

/// `__aurora_navigate__(url)`: navigation requested by script (location,
/// v8_post.js); the window performs it.
fn navigate(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let url = args.get(0).to_rust_string_lossy(scope);
    let ok = dom_impl::request_navigation(scope, &registry, &url);
    rv.set(v8::Boolean::new(scope, ok).into());
}

/// `__aurora_activate__(element)`: a click's activation behaviour after the
/// click was not cancelled (v8_post.js `__aurora_dispatch_click__`).
fn activate(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    if let Some(target) = node_from_js(scope, args.get(0), &registry) {
        dom_impl::activate(scope, &registry, &target);
    }
}

/// `__aurora_focus_from_click__(element, clientX, clientY, modifiers, clicks)`:
/// what a mousedown does if the page lets it (v8_post.js
/// `__aurora_dispatch_mouse_down__`): it moves the focus and the caret.
fn focus_from_click(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    if let Some(target) = node_from_js(scope, args.get(0), &registry) {
        dom_impl::focus_from_click(scope, &registry, &target);
        let number = |index| args.get(index).number_value(scope).unwrap_or(0.0);
        let point = (number(1) as f32, number(2) as f32);
        let (shift, clicks) = (number(3) as u32 & 1 != 0, number(4) as u32);
        editing::press(scope, &registry, point, clicks, shift);
    }
}
