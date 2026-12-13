use crate::js_v8::dom_impl;
use crate::js_v8::node_create::{node_from_js, v8_str};
use crate::js_v8::registry::NodeRegistry;

pub(super) fn install_hooks(scope: &mut v8::PinScope<'_, '_>) {
    let focus_from_click = v8::FunctionTemplate::new(scope, focus_from_click);
    let focus_from_click = focus_from_click.get_function(scope).expect("focus hook");
    let global = scope.get_current_context().global(scope);
    let key = v8_str(scope, "__aurora_focus_from_click__");
    global.define_own_property(
        scope,
        key.into(),
        focus_from_click.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    // Native hooks the v8_post.js UI-event glue calls.
    macro_rules! hook {
        ($name:literal, $callback:ident) => {{
            let function = v8::FunctionTemplate::new(scope, $callback);
            let function = function.get_function(scope).expect("native hook");
            let key = v8_str(scope, $name);
            global.define_own_property(
                scope,
                key.into(),
                function.into(),
                v8::PropertyAttribute::DONT_ENUM,
            );
        }};
    }
    hook!("__aurora_edit_text_input__", edit_text_input);
    hook!("__aurora_navigate__", navigate);
    hook!("__aurora_implicit_submit__", implicit_submit);
    hook!("__aurora_activate__", activate);
}

/// `__aurora_edit_text_input__(element, operation, data)`: a keyboard edit
/// of a focused text control (v8_post.js `__aurora_dispatch_key__`).
/// `operation` "check" only reports whether the element is a text control.
fn edit_text_input(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(target) = node_from_js(scope, args.get(0), &registry) else {
        rv.set(v8::Boolean::new(scope, false).into());
        return;
    };
    let operation = args.get(1).to_rust_string_lossy(scope);
    let data = args.get(2).to_rust_string_lossy(scope);
    let result = if operation == "check" {
        dom_impl::is_text_control(&target)
    } else {
        dom_impl::edit_text_input(&registry, &target, &operation, &data)
    };
    rv.set(v8::Boolean::new(scope, result).into());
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

/// `__aurora_implicit_submit__(field)`: Enter in a text field (v8_post.js
/// `__aurora_dispatch_key__`).
fn implicit_submit(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    if let Some(field) = node_from_js(scope, args.get(0), &registry) {
        dom_impl::implicit_submission(scope, &registry, &field);
    }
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

/// `__aurora_focus_from_click__(element)`: the focus part of a click's
/// mousedown default action (v8_post.js `__aurora_dispatch_click__`).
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
    }
}
