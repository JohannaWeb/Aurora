//! Native `Screen` (`window.screen`) and `ScreenOrientation` interfaces.
//!
//! <https://drafts.csswg.org/cssom-view/#the-screen-interface>. The screen
//! is the display the window is on, not the window: Aurora reports a
//! 1920×1080 display with no taskbar, or the viewport where that is larger,
//! since a window does not outgrow its screen.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::location::accessor;
use super::navigator::interface::interface;
use super::node_create::v8_str;

/// The display Aurora reports, in CSS pixels.
const DISPLAY: (f64, f64) = (1920.0, 1080.0);

/// Screen attributes in [`screen_get`]'s `data` order.
const SCREEN_ATTRIBUTES: [&str; 8] = [
    "availWidth",
    "availHeight",
    "width",
    "height",
    "colorDepth",
    "pixelDepth",
    "availLeft",
    "availTop",
];

struct IntrinsicScreen {
    screen: v8::Global<v8::Object>,
    orientation: v8::Global<v8::Object>,
}

/// Installs `Screen`, `ScreenOrientation` and `window.screen`.
pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let (screen_template, Some(screen_prototype)) = interface(scope, global, "Screen") else {
        return;
    };
    for (index, name) in SCREEN_ATTRIBUTES.into_iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            screen_prototype,
            name,
            in_own_window(screen_get),
            None,
            Some(data.into()),
            true,
        );
    }
    accessor(
        scope,
        screen_prototype,
        "orientation",
        in_own_window(orientation_get),
        None,
        None,
        true,
    );
    accessor(
        scope,
        screen_prototype,
        "isExtended",
        in_own_window(is_extended_get),
        None,
        None,
        true,
    );

    let (orientation_template, Some(orientation_prototype)) =
        interface(scope, global, "ScreenOrientation")
    else {
        return;
    };
    for (index, name) in ["type", "angle"].into_iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            orientation_prototype,
            name,
            in_own_window(orientation_attribute_get),
            None,
            Some(data.into()),
            true,
        );
    }

    let Some(screen) = instance(scope, screen_template, screen_prototype) else {
        return;
    };
    let Some(orientation) = instance(scope, orientation_template, orientation_prototype) else {
        return;
    };
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicScreen {
            screen: v8::Global::new(scope, screen),
            orientation: v8::Global::new(scope, orientation),
        }));
    accessor(
        scope,
        global,
        "screen",
        in_own_window(window_screen_get),
        None,
        None,
        true,
    );
}

fn instance<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::FunctionTemplate>,
    prototype: v8::Local<'s, v8::Object>,
) -> Option<v8::Local<'s, v8::Object>> {
    let object = template.instance_template(scope).new_instance(scope)?;
    let _ = object.set_prototype(scope, prototype.into());
    Some(object)
}

/// The screen's size in CSS pixels: the display, grown to the viewport.
fn screen_size(scope: &mut v8::PinScope<'_, '_>) -> (f64, f64) {
    let viewport = scope
        .get_current_context()
        .get_slot::<super::registry::NodeRegistry>()
        .and_then(|registry| registry.viewport_size())
        .map(|(width, height)| (f64::from(width), f64::from(height)))
        .unwrap_or_default();
    (DISPLAY.0.max(viewport.0), DISPLAY.1.max(viewport.1))
}

/// The intrinsic objects, if `this` is `which` of them; otherwise throws.
fn this_is(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    which: fn(&IntrinsicScreen) -> &v8::Global<v8::Object>,
) -> bool {
    let ours = scope
        .get_current_context()
        .get_slot::<IntrinsicScreen>()
        .is_some_and(|slot| v8::Local::new(scope, which(&slot)) == args.this());
    if !ours {
        let message = v8_str(scope, "Illegal invocation");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
    }
    ours
}

fn window_screen_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicScreen>() {
        retval.set(v8::Local::new(scope, &slot.screen).into());
    }
}

fn screen_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !this_is(scope, &args, |slot| &slot.screen) {
        return;
    }
    let (width, height) = screen_size(scope);
    let value = match args.data().int32_value(scope) {
        Some(0 | 2) => width,
        Some(1 | 3) => height,
        Some(4 | 5) => 24.0,
        _ => 0.0,
    };
    retval.set(v8::Integer::new(scope, value as i32).into());
}

fn is_extended_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_is(scope, &args, |slot| &slot.screen) {
        retval.set(v8::Boolean::new(scope, false).into());
    }
}

fn orientation_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !this_is(scope, &args, |slot| &slot.screen) {
        return;
    }
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicScreen>() {
        retval.set(v8::Local::new(scope, &slot.orientation).into());
    }
}

/// <https://w3c.github.io/screen-orientation/#screenorientation-interface>:
/// a desktop display's natural orientation is landscape, at angle 0.
fn orientation_attribute_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !this_is(scope, &args, |slot| &slot.orientation) {
        return;
    }
    if args.data().int32_value(scope) == Some(1) {
        retval.set(v8::Integer::new(scope, 0).into());
        return;
    }
    let (width, height) = screen_size(scope);
    let kind = if width >= height {
        "landscape-primary"
    } else {
        "portrait-primary"
    };
    retval.set(v8_str(scope, kind).into());
}
