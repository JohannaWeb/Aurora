//! `window.event`, the event whose listener is running:
//! <https://dom.spec.whatwg.org/#window-current-event>.

use std::cell::RefCell;
use std::rc::Rc;

use super::node_create::node_from_js;
use super::registry::NodeRegistry;
use super::window_members::replaceable_getter;
use crate::dom::{ShadowTreeBackend, SyntheticShadowTreeBackend};

type Event = Option<v8::Global<v8::Value>>;

/// The current context's current event.
#[derive(Default)]
struct CurrentEvent(RefCell<Event>);

/// Installs `event` on the current context's global object.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    scope
        .get_current_context()
        .set_slot(Rc::new(CurrentEvent::default()));
    replaceable_getter(scope, global, "event", get);
}

fn get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let slot = scope.get_current_context().get_slot::<CurrentEvent>();
    if let Some(event) = slot.and_then(|slot| slot.0.borrow().clone()) {
        retval.set(v8::Local::new(scope, event));
    }
}

/// Makes `event` the current one of the window that `listener` is from,
/// while `run` calls it for `target`. Windows don't learn about events
/// inside shadow trees.
pub(super) fn during(
    scope: &mut v8::PinScope<'_, '_>,
    listener: v8::Local<v8::Object>,
    target: v8::Local<v8::Value>,
    event: v8::Local<v8::Value>,
    run: impl FnOnce(&mut v8::PinScope<'_, '_>),
) {
    let slot = listener
        .get_creation_context(scope)
        .and_then(|context| context.get_slot::<CurrentEvent>());
    let Some(slot) = slot else {
        return run(scope);
    };
    let registry = scope.get_current_context().get_slot::<NodeRegistry>();
    let in_shadow_tree = registry
        .and_then(|registry| node_from_js(scope, target, &registry))
        .is_some_and(|node| {
            SyntheticShadowTreeBackend
                .nearest_shadow_root(&node)
                .is_some()
        });
    let previous = slot.0.borrow().clone();
    if !in_shadow_tree {
        *slot.0.borrow_mut() = Some(v8::Global::new(scope, event));
    }
    run(scope);
    *slot.0.borrow_mut() = previous;
}
