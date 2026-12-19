use super::{IntrinsicLocation, navigate, this_location, url};
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

pub(super) fn location_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicLocation>() {
        rv.set(v8::Local::new(scope, &slot.instance).into());
    }
}

pub(super) fn href_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    rv.set(v8_str(scope, url(&registry).as_str()).into());
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-location-href>
/// setter, also reached through `window.location` and `document.location`.
pub(super) fn href_set(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(target) = parse_argument(scope, &registry, &args) else {
        return;
    };
    navigate(scope, &registry, target, false);
}

pub(super) fn component_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    let url = url(&registry);
    let value = match component_index(scope, &args) {
        0 => url::quirks::protocol(&url),
        1 => url::quirks::host(&url),
        2 => url::quirks::hostname(&url),
        3 => url::quirks::port(&url),
        4 => url::quirks::pathname(&url),
        5 => url::quirks::search(&url),
        _ => url::quirks::hash(&url),
    }
    .to_string();
    rv.set(v8_str(scope, &value).into());
}

/// The component setters: change a copy of the URL, then navigate to it.
pub(super) fn component_set(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    let Some(value) = args.get(0).to_string(scope) else {
        return;
    };
    let value = value.to_rust_string_lossy(scope);
    let current = url(&registry);
    let mut copy = current.clone();
    let index = component_index(scope, &args);
    let cannot_be_a_base = copy.cannot_be_a_base();
    match index {
        0 => {
            if url::quirks::set_protocol(&mut copy, &value).is_err()
                || !matches!(copy.scheme(), "http" | "https")
            {
                return;
            }
        }
        1..=4 if cannot_be_a_base => return,
        1 => {
            let _ = url::quirks::set_host(&mut copy, &value);
        }
        2 => {
            let _ = url::quirks::set_hostname(&mut copy, &value);
        }
        3 => {
            let _ = url::quirks::set_port(&mut copy, &value);
        }
        4 => url::quirks::set_pathname(&mut copy, &value),
        5 => url::quirks::set_search(&mut copy, &value),
        _ => {
            copy.set_fragment(Some(value.strip_prefix('#').unwrap_or(&value)));
            if copy.fragment() == current.fragment() {
                return;
            }
        }
    }
    navigate(scope, &registry, copy, false);
}

fn component_index(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> i32 {
    args.data().int32_value(scope).unwrap_or(0)
}

/// Window.origin reflects the document origin, which can differ from
/// location.origin for an initial about:blank frame.
pub(super) fn window_origin_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() {
        rv.set(v8_str(scope, &url::quirks::origin(&registry.origin_url())).into());
    }
}

pub(super) fn origin_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    rv.set(v8_str(scope, &url::quirks::origin(&url(&registry))).into());
}

/// A [Replaceable] setter: shadow the accessor with an own data property.
pub(super) fn replace_own(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let key = v8_str(scope, "origin");
    let _ = args
        .this()
        .create_data_property(scope, key.into(), args.get(0));
}

pub(super) fn assign(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    let Some(target) = parse_argument(scope, &registry, &args) else {
        return;
    };
    navigate(scope, &registry, target, false);
}

pub(super) fn replace(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    let Some(target) = parse_argument(scope, &registry, &args) else {
        return;
    };
    navigate(scope, &registry, target, true);
}

pub(super) fn reload(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = this_location(scope, &args) else {
        return;
    };
    *registry.pending_navigation.borrow_mut() = Some(url(&registry).into());
}

/// The first argument as a URL relative to the document's, or `None` with a
/// `SyntaxError` pending.
fn parse_argument(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    args: &v8::FunctionCallbackArguments,
) -> Option<url::Url> {
    let value = args.get(0).to_string(scope)?.to_rust_string_lossy(scope);
    match url(registry).join(&value) {
        Ok(target) => Some(target),
        Err(_) => {
            throw_dom_exception(
                scope,
                "SyntaxError",
                &format!("'{value}' is not a valid URL."),
            );
            None
        }
    }
}
