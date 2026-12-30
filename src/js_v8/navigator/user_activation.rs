//! `navigator.userActivation`, a `UserActivation`
//! <https://html.spec.whatwg.org/multipage/interaction.html#the-useractivation-interface>:
//! whether the user has pressed the mouse or a key in this window.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::super::location::accessor;
use super::super::registry::NodeRegistry;
use super::super::runtime::frames;
use super::interface::{illegal_invocation, interface};

/// How long a press counts as recent; the spec asks for "at most a few
/// seconds" and browsers take five.
const TRANSIENT: Duration = Duration::from_secs(5);

/// The `UserActivation` object, for brand checks.
struct IntrinsicUserActivation {
    instance: v8::Global<v8::Object>,
}

/// The user pressed the mouse or a key in the window of `registry`:
/// <https://html.spec.whatwg.org/multipage/interaction.html#activation-notification>.
/// Input always goes to the top window, so there are no ancestors to tell.
pub(in crate::js_v8) fn notify(registry: &NodeRegistry) {
    let now = Some(Instant::now());
    registry.last_activation.set(now);
    let top = registry.origin_url();
    for frame in frames::descendants(registry) {
        let frame = &frame.registry;
        let url = frame.origin_url();
        // A frame that inherited its URL also shares an opaque origin, which
        // otherwise equals nothing: that of `file:` and `about:` pages.
        let same_origin = url == top || url.origin() == top.origin();
        if same_origin && !frame.frame_policy.opaque_origin {
            frame.last_activation.set(now);
        }
    }
}

/// Whether the user pressed something in the window of `registry` just now,
/// which some things take that pages could abuse.
pub(in crate::js_v8) fn is_transient(registry: &NodeRegistry) -> bool {
    let last = registry.last_activation.get();
    last.is_some_and(|last| last.elapsed() < TRANSIENT)
}

/// Install `UserActivation` and return its instance.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Object> {
    let (template, prototype) = interface(scope, global, "UserActivation");
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("UserActivation instance");
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicUserActivation {
            instance: v8::Global::new(scope, instance),
        }));
    if let Some(prototype) = prototype {
        for (name, getter) in [
            ("hasBeenActive", in_own_window(has_been_active)),
            ("isActive", in_own_window(is_active)),
        ] {
            accessor(scope, prototype, name, getter, None, None, true);
        }
        let _ = instance.set_prototype(scope, prototype.into());
    }
    instance
}

/// When the user last pressed something in this window; throws if `this`
/// is not its `UserActivation`.
fn last_activation(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Option<Instant>> {
    let context = scope.get_current_context();
    let is_ours = context
        .get_slot::<IntrinsicUserActivation>()
        .is_some_and(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if !is_ours {
        illegal_invocation(scope);
        return None;
    }
    Some(context.get_slot::<NodeRegistry>()?.last_activation.get())
}

fn has_been_active(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(last) = last_activation(scope, &args) {
        rv.set_bool(last.is_some());
    }
}

fn is_active(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(last) = last_activation(scope, &args) {
        rv.set_bool(last.is_some_and(|last| last.elapsed() < TRANSIENT));
    }
}
