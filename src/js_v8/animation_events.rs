//! The DOM events of CSS animations and transitions:
//! <https://drafts.csswg.org/css-animations/#events> and
//! <https://drafts.csswg.org/css-transitions/#transition-events>.

use crate::blitz_document::AnimationEvent;
use crate::js_v8::dom_impl::dispatch_trusted_event;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use std::rc::Rc;

pub(super) fn fire(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    event: &AnimationEvent,
) {
    let (constructor, name) = if event.kind.is_transition() {
        ("TransitionEvent", "propertyName")
    } else {
        ("AnimationEvent", "animationName")
    };
    let init = v8::Object::new(scope);
    for (key, value) in [
        ("bubbles", v8::Boolean::new(scope, true).into()),
        (name, v8_str(scope, &event.name).into()),
        ("elapsedTime", v8::Number::new(scope, event.elapsed).into()),
        ("pseudoElement", v8_str(scope, event.pseudo).into()),
    ] {
        let key = v8_str(scope, key);
        init.set(scope, key.into(), value);
    }
    let kind = event.kind.event_type();
    dispatch_trusted_event(scope, registry, &event.target, constructor, kind, init);
}
