//! Event handler IDL attributes (`onclick`, `onload`, ...):
//! <https://html.spec.whatwg.org/multipage/webappapis.html#event-handler-idl-attributes>.
//!
//! Each is an accessor pair; the value lives under a V8 private key on the
//! target, so it is invisible to script. Event dispatch reads the attribute
//! through the property, so an assigned handler runs like a listener, and so
//! does the text of a content attribute (`inline_handlers`).

use super::inline_handlers;
use super::node_create::{private_key, v8_str};
use crate::js_v8::receiver::in_own_window;

/// `GlobalEventHandlers` as desktop Chrome exposes it on `HTMLElement`,
/// `SVGElement`, `Document` and `Window` (touch handlers only exist on
/// touch devices, so they are left out).
const GLOBAL: &[&str] = &[
    "onabort",
    "onanimationend",
    "onanimationiteration",
    "onanimationstart",
    "onauxclick",
    "onbeforecopy",
    "onbeforecut",
    "onbeforeinput",
    "onbeforematch",
    "onbeforepaste",
    "onbeforetoggle",
    "onbeforexrselect",
    "onblur",
    "oncancel",
    "oncanplay",
    "oncanplaythrough",
    "onchange",
    "onclick",
    "onclose",
    "oncontentvisibilityautostatechange",
    "oncontextlost",
    "oncontextmenu",
    "oncontextrestored",
    "oncopy",
    "oncuechange",
    "oncut",
    "ondblclick",
    "ondrag",
    "ondragend",
    "ondragenter",
    "ondragleave",
    "ondragover",
    "ondragstart",
    "ondrop",
    "ondurationchange",
    "onemptied",
    "onended",
    "onerror",
    "onfocus",
    "onformdata",
    "ongotpointercapture",
    "oninput",
    "oninvalid",
    "onkeydown",
    "onkeypress",
    "onkeyup",
    "onload",
    "onloadeddata",
    "onloadedmetadata",
    "onloadstart",
    "onlostpointercapture",
    "onmousedown",
    "onmouseenter",
    "onmouseleave",
    "onmousemove",
    "onmouseout",
    "onmouseover",
    "onmouseup",
    "onmousewheel",
    "onpaste",
    "onpause",
    "onplay",
    "onplaying",
    "onpointercancel",
    "onpointerdown",
    "onpointerenter",
    "onpointerleave",
    "onpointermove",
    "onpointerout",
    "onpointerover",
    "onpointerrawupdate",
    "onpointerup",
    "onprogress",
    "onratechange",
    "onreset",
    "onresize",
    "onscroll",
    "onscrollend",
    "onsearch",
    "onsecuritypolicyviolation",
    "onseeked",
    "onseeking",
    "onselect",
    "onselectionchange",
    "onselectstart",
    "onslotchange",
    "onstalled",
    "onsubmit",
    "onsuspend",
    "ontimeupdate",
    "ontoggle",
    "ontransitioncancel",
    "ontransitionend",
    "ontransitionrun",
    "ontransitionstart",
    "onvolumechange",
    "onwaiting",
    "onwebkitanimationend",
    "onwebkitanimationiteration",
    "onwebkitanimationstart",
    "onwebkittransitionend",
    "onwheel",
];

/// `WindowEventHandlers` plus the window-only handlers Chrome has.
pub(super) const WINDOW: &[&str] = &[
    "onafterprint",
    "onappinstalled",
    "onbeforeinstallprompt",
    "onbeforeprint",
    "onbeforeunload",
    "ondevicemotion",
    "ondeviceorientation",
    "ondeviceorientationabsolute",
    "onhashchange",
    "onlanguagechange",
    "onmessage",
    "onmessageerror",
    "onoffline",
    "ononline",
    "onpagehide",
    "onpagereveal",
    "onpageshow",
    "onpageswap",
    "onpopstate",
    "onrejectionhandled",
    "onstorage",
    "onunhandledrejection",
    "onunload",
];

/// Document-only handlers.
const DOCUMENT: &[&str] = &[
    "onfreeze",
    "onpointerlockchange",
    "onpointerlockerror",
    "onprerenderingchange",
    "onreadystatechange",
    "onresume",
    "onvisibilitychange",
];

/// The handler names an interface's prototype carries.
fn names_for(interface: &str) -> Option<Vec<&'static str>> {
    match interface {
        "HTMLElement" | "SVGElement" => Some(GLOBAL.to_vec()),
        "Document" => Some(GLOBAL.iter().chain(DOCUMENT).copied().collect()),
        _ => None,
    }
}

/// Puts `interface`'s event handler attributes on its prototype template.
pub(super) fn install_on_prototype(
    scope: &mut v8::PinScope<'_, '_>,
    interface: &str,
    prototype: v8::Local<v8::ObjectTemplate>,
) {
    let Some(names) = names_for(interface) else {
        return;
    };
    for name in names {
        let (getter, setter) = accessor_templates(scope, name);
        prototype.set_accessor_property(
            v8_str(scope, name).into(),
            Some(getter),
            Some(setter),
            v8::PropertyAttribute::NONE,
        );
    }
}

/// Puts the window's event handler attributes on the global object, where
/// the window's own members live.
pub(super) fn install_on_window(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    for &name in GLOBAL.iter().chain(WINDOW) {
        let (getter, setter) = accessor_templates(scope, name);
        let getter = getter.get_function(scope).expect("handler getter");
        let setter = setter.get_function(scope).expect("handler setter");
        let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter.into());
        descriptor.set_enumerable(true);
        descriptor.set_configurable(true);
        let key = v8_str(scope, name);
        global.define_property(scope, key.into(), &descriptor);
    }
}

fn accessor_templates<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> (
    v8::Local<'s, v8::FunctionTemplate>,
    v8::Local<'s, v8::FunctionTemplate>,
) {
    let data = v8_str(scope, name);
    let getter = v8::FunctionTemplate::builder_raw(in_own_window(get_handler))
        .data(data.into())
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    getter.set_class_name(v8_str(scope, &format!("get {name}")));
    let setter = v8::FunctionTemplate::builder_raw(in_own_window(set_handler))
        .data(data.into())
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    setter.set_class_name(v8_str(scope, &format!("set {name}")));
    (getter, setter)
}

fn get_handler(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let name = args.data().to_rust_string_lossy(scope);
    let target = inline_handlers::handler_target(scope, args.this(), &name);
    let key = private_key(scope, &format!("aurora.handler.{name}"));
    let mut value = target
        .get_private(scope, key)
        .filter(|value| value.is_object());
    let source = inline_handlers::source(scope, target, &name);
    // The attribute counts if it changed after the handler was set.
    if (source.is_some() || value.is_some()) && source != seen_source(scope, target, &name) {
        if !inline_handlers::may_run(scope, target) {
            return retval.set_null();
        }
        value = source
            .as_deref()
            .and_then(|source| inline_handlers::compile(scope, target, &name, source))
            .map(Into::into);
        store(scope, target, &name, value, source);
    }
    match value {
        Some(value) => retval.set(value),
        None => retval.set_null(),
    }
}

/// [LegacyTreatNonObjectAsNull]: any object is kept, anything else clears.
fn set_handler(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let name = args.data().to_rust_string_lossy(scope);
    let target = inline_handlers::handler_target(scope, args.this(), &name);
    let value = Some(args.get(0)).filter(|value| value.is_object());
    let source = inline_handlers::source(scope, target, &name);
    store(scope, target, &name, value, source);
}

/// Keeps `value` as the handler, and the attribute's text it goes with.
fn store(
    scope: &mut v8::PinScope<'_, '_>,
    target: v8::Local<v8::Object>,
    name: &str,
    value: Option<v8::Local<v8::Value>>,
    source: Option<String>,
) {
    let null: v8::Local<v8::Value> = v8::null(scope).into();
    let key = private_key(scope, &format!("aurora.handler.{name}"));
    let value = value.map_or(null, |value| v8::Local::new(scope, value));
    target.set_private(scope, key, value);
    let key = private_key(scope, &format!("aurora.handler-source.{name}"));
    let source = source.map_or(null, |source| v8_str(scope, &source).into());
    target.set_private(scope, key, source);
}

/// The attribute's text when the handler was last set or compiled.
fn seen_source(
    scope: &mut v8::PinScope<'_, '_>,
    target: v8::Local<v8::Object>,
    name: &str,
) -> Option<String> {
    let key = private_key(scope, &format!("aurora.handler-source.{name}"));
    let source = target.get_private(scope, key)?;
    source
        .is_string()
        .then(|| source.to_rust_string_lossy(scope))
}
