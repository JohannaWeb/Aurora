//! `navigator.clipboard`, a `Clipboard`
//! <https://w3c.github.io/clipboard-apis/#clipboard-interface>, on secure
//! pages.
//!
//! A page can write text right after the user pressed something, as a copy
//! button does. It can't read: that would take a permission, which there is
//! no way to give yet, and pasting works without.

use std::rc::Rc;

use super::super::location::accessor;
use super::super::registry::NodeRegistry;
use super::super::window_members::is_secure;
use super::interface::{Failure, inherit_event_target, interface, operation, settle};
use super::{prototype_of, this_navigator, user_activation};
use crate::js_v8::receiver::in_own_window;

/// The `Clipboard` object, for brand checks.
struct IntrinsicClipboard {
    instance: v8::Global<v8::Object>,
}

/// Defines `clipboard` and its interface if the current window is a secure
/// context and doesn't have them yet. To be called when its URL is known.
pub(in crate::js_v8) fn expose_if_secure(scope: &mut v8::PinScope<'_, '_>) {
    let context = scope.get_current_context();
    let secure = context
        .get_slot::<NodeRegistry>()
        .is_some_and(|registry| is_secure(&registry));
    if !secure || context.get_slot::<IntrinsicClipboard>().is_some() {
        return;
    }
    let global = context.global(scope);
    let (template, prototype) = interface(scope, global, "Clipboard");
    let instance = template.instance_template(scope).new_instance(scope);
    let (Some(instance), Some(prototype), Some(navigator)) =
        (instance, prototype, prototype_of(scope))
    else {
        return;
    };
    inherit_event_target(scope, global, prototype, "Clipboard");
    operation(scope, prototype, "readText", 0, read_text, None);
    operation(scope, prototype, "writeText", 1, write_text, None);
    let _ = instance.set_prototype(scope, prototype.into());
    context.set_slot(Rc::new(IntrinsicClipboard {
        instance: v8::Global::new(scope, instance),
    }));
    let getter = in_own_window(clipboard_get);
    accessor(scope, navigator, "clipboard", getter, None, None, true);
}

fn clipboard<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicClipboard>()?;
    Some(v8::Local::new(scope, &slot.instance))
}

fn clipboard_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_some()
        && let Some(instance) = clipboard(scope)
    {
        rv.set(instance.into());
    }
}

/// `Err` unless `this` is the `Clipboard`.
fn check_this(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Result<(), Failure> {
    if clipboard(scope) == Some(args.this()) {
        return Ok(());
    }
    Err(Failure::Type("Illegal invocation".into()))
}

fn read_text<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    rv: v8::ReturnValue,
) {
    settle(scope, rv, "'readText' on 'Clipboard'", |scope| {
        check_this(scope, &args)?;
        Err(Failure::Dom("NotAllowedError", "Read permission denied."))
    });
}

fn write_text<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    rv: v8::ReturnValue,
) {
    settle(scope, rv, "'writeText' on 'Clipboard'", |scope| {
        check_this(scope, &args)?;
        if args.length() == 0 {
            let message = "1 argument required, but only 0 present.";
            return Err(Failure::Type(message.into()));
        }
        let text = args.get(0).to_string(scope).ok_or(Failure::Thrown)?;
        let allowed = scope
            .get_current_context()
            .get_slot::<NodeRegistry>()
            .is_some_and(|registry| user_activation::is_transient(&registry));
        if !allowed {
            return Err(Failure::Dom("NotAllowedError", "Write permission denied."));
        }
        crate::clipboard::write_text(text.to_rust_string_lossy(scope));
        Ok(v8::undefined(scope).into())
    });
}
