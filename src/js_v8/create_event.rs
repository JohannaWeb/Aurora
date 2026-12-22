//! `document.createEvent()`:
//! <https://dom.spec.whatwg.org/#dom-document-createevent>.

use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// The names it accepts, in any ASCII case, and the interface each stands for.
/// `TouchEvent` joins them only where touch event handlers are exposed.
const INTERFACES: [(&str, &str); 20] = [
    ("beforeunloadevent", "BeforeUnloadEvent"),
    ("compositionevent", "CompositionEvent"),
    ("customevent", "CustomEvent"),
    ("devicemotionevent", "DeviceMotionEvent"),
    ("deviceorientationevent", "DeviceOrientationEvent"),
    ("dragevent", "DragEvent"),
    ("event", "Event"),
    ("events", "Event"),
    ("focusevent", "FocusEvent"),
    ("hashchangeevent", "HashChangeEvent"),
    ("htmlevents", "Event"),
    ("keyboardevent", "KeyboardEvent"),
    ("messageevent", "MessageEvent"),
    ("mouseevent", "MouseEvent"),
    ("mouseevents", "MouseEvent"),
    ("storageevent", "StorageEvent"),
    ("svgevents", "Event"),
    ("textevent", "TextEvent"),
    ("uievent", "UIEvent"),
    ("uievents", "UIEvent"),
];

/// Define the method on `Document.prototype`.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) {
    let prototype = registry
        .interface_prototypes
        .borrow()
        .get("Document")
        .map(|prototype| v8::Local::new(scope, prototype));
    let function = v8::FunctionTemplate::builder(create_event)
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    function.remove_prototype();
    let name = v8_str(scope, "createEvent");
    function.set_class_name(name);
    if let Some(prototype) = prototype
        && let Some(function) = function.get_function(scope)
    {
        prototype.set(scope, name.into(), function.into());
    }
}

fn create_event(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if args.length() < 1 {
        let message = "Failed to execute 'createEvent' on 'Document': 1 argument required, but only 0 present.";
        return super::runtime::type_error(scope, message);
    }
    let Some(kind) = args.get(0).to_string(scope) else {
        return;
    };
    let kind = kind.to_rust_string_lossy(scope);
    // The event classes are script-defined, and ShadyDOM replaces some.
    let global = scope.get_current_context().global(scope);
    let constructor = INTERFACES
        .iter()
        .find(|(name, _)| kind.eq_ignore_ascii_case(name))
        .and_then(|(_, interface)| {
            let interface = v8_str(scope, interface);
            global.get(scope, interface.into())
        })
        .and_then(|constructor| v8::Local::<v8::Function>::try_from(constructor).ok());
    let Some(constructor) = constructor else {
        let message = format!(
            "Failed to execute 'createEvent' on 'Document': The provided event type ('{kind}') is invalid."
        );
        return super::dom_exception::throw_dom_exception(scope, "NotSupportedError", &message);
    };
    let event_type = v8_str(scope, "");
    if let Some(event) = constructor.new_instance(scope, &[event_type.into()]) {
        rv.set(event.into());
    }
}
