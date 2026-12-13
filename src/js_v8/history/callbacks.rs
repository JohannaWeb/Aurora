use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::location;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime;

use super::navigation::traverse_by;
use super::{Entry, IntrinsicHistory, save_scroll, this_history};

pub(super) fn history_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicHistory>() {
        rv.set(v8::Local::new(scope, &slot.instance).into());
    }
}

pub(super) fn length_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    let length = {
        let history = registry.history.borrow();
        history.before + history.entries.len() + history.after
    };
    rv.set(v8::Number::new(scope, length as f64).into());
}

pub(super) fn state_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    let state = registry.history.borrow().state.clone();
    match state {
        Some(state) => rv.set(v8::Local::new(scope, state)),
        None => rv.set_null(),
    }
}

pub(super) fn scroll_restoration_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    let mode = if registry
        .history
        .borrow_mut()
        .current()
        .manual_scroll_restoration
    {
        "manual"
    } else {
        "auto"
    };
    rv.set(v8_str(scope, mode).into());
}

/// Values outside the `ScrollRestoration` enum are ignored, as WebIDL does
/// for enum attributes.
pub(super) fn scroll_restoration_set(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    let Some(value) = args.get(0).to_string(scope) else {
        return;
    };
    match value.to_rust_string_lossy(scope).as_str() {
        "auto" => {
            registry
                .history
                .borrow_mut()
                .current()
                .manual_scroll_restoration = false
        }
        "manual" => {
            registry
                .history
                .borrow_mut()
                .current()
                .manual_scroll_restoration = true
        }
        _ => {}
    }
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-history-go>:
/// `go(0)` reloads; other deltas queue a traversal.
pub(super) fn go(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    let delta = args.get(0).int32_value(scope).unwrap_or(0);
    traverse_by(&registry, delta);
}

pub(super) fn back(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    traverse_by(&registry, -1);
}

pub(super) fn forward(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    traverse_by(&registry, 1);
}

pub(super) fn push_state(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    shared_history_push_replace_state(scope, args, true);
}

pub(super) fn replace_state(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    shared_history_push_replace_state(scope, args, false);
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#shared-history-push/replace-state-steps>
fn shared_history_push_replace_state(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    push: bool,
) {
    let Some(registry) = this_history(scope, &args) else {
        return;
    };
    if args.length() < 2 {
        let message = v8_str(scope, "2 arguments required, but only fewer present.");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let Some(serialized) = runtime::structured_serialize(scope, args.get(0)) else {
        return;
    };
    let current = location::url(&registry);
    let url_arg = args.get(2);
    let new_url = if url_arg.is_null_or_undefined() {
        current.clone()
    } else {
        let Some(value) = url_arg.to_string(scope) else {
            return;
        };
        let value = value.to_rust_string_lossy(scope);
        let Ok(new_url) = current.join(&value) else {
            throw_dom_exception(
                scope,
                "SecurityError",
                &format!("'{value}' is not a valid URL."),
            );
            return;
        };
        if !can_have_url_rewritten(&current, &new_url) {
            throw_dom_exception(
                scope,
                "SecurityError",
                &format!(
                    "A history state with URL '{new_url}' cannot be created in a document with URL '{current}'."
                ),
            );
            return;
        }
        new_url
    };
    let Some(state) = runtime::structured_deserialize(scope, &serialized) else {
        return;
    };
    let state = v8::Global::new(scope, state);
    if push {
        save_scroll(&registry);
    }
    {
        let mut history = registry.history.borrow_mut();
        if push {
            let manual = history.current().manual_scroll_restoration;
            history.push(Entry {
                manual_scroll_restoration: manual,
                ..Entry::new(new_url.clone(), Some(serialized))
            });
        } else {
            let entry = history.current();
            entry.url = new_url.clone();
            entry.state = Some(serialized);
        }
        history.state = Some(state);
    }
    location::set_url(&registry, new_url);
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#can-have-its-url-rewritten>
fn can_have_url_rewritten(document_url: &url::Url, target: &url::Url) -> bool {
    if document_url[..url::Position::BeforePath] != target[..url::Position::BeforePath] {
        return false;
    }
    if matches!(target.scheme(), "http" | "https") {
        return true;
    }
    if target.scheme() == "file" {
        return document_url.path() == target.path();
    }
    document_url[..url::Position::AfterQuery] == target[..url::Position::AfterQuery]
}
