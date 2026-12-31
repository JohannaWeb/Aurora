//! Native `Navigator`
//! <https://html.spec.whatwg.org/multipage/system-state.html#the-navigator-object>:
//! the interface object, its prototype's attributes and `window.navigator`.
//!
//! Members the spec defines elsewhere and Aurora still builds in script
//! (`mediaSession`, `serviceWorker`)
//! stay own properties of the instance until they move here too.

mod beacon;
pub(super) mod clipboard;
mod connection;
pub(super) mod interface;
mod media_capabilities;
pub(super) mod media_devices;
mod permissions;
mod plugins;
pub(super) mod user_activation;

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::location::{accessor, interface_template};
use super::node_create::v8_str;
use crate::fetch::http::LANGUAGES;
use interface::{illegal_invocation, operation};

/// The `Navigator` object, for brand checks, and its `languages` array,
/// which is the same frozen array on every read until the languages change.
struct IntrinsicNavigator {
    instance: v8::Global<v8::Object>,
    languages: v8::Global<v8::Array>,
    plugins: v8::Global<v8::Object>,
    mime_types: v8::Global<v8::Object>,
    /// In the order of [`OBJECTS`].
    objects: [v8::Global<v8::Object>; OBJECTS.len()],
}

/// A read-only attribute's value.
enum Value {
    Str(&'static str),
    Bool(bool),
    Number(f64),
    UserAgent,
    AppVersion,
    HardwareConcurrency,
}

/// Read-only attributes of `Navigator.prototype` and its mixins, in Chrome's
/// order; the getter's `data` is the index here.
const ATTRIBUTES: [(&str, Value); 17] = [
    ("vendorSub", Value::Str("")),
    ("productSub", Value::Str("20030107")),
    ("vendor", Value::Str("Google Inc.")),
    ("maxTouchPoints", Value::Number(0.0)),
    ("pdfViewerEnabled", Value::Bool(false)),
    ("hardwareConcurrency", Value::HardwareConcurrency),
    ("cookieEnabled", Value::Bool(true)),
    ("appCodeName", Value::Str("Mozilla")),
    ("appName", Value::Str("Netscape")),
    ("appVersion", Value::AppVersion),
    ("platform", Value::Str("Linux x86_64")),
    ("product", Value::Str("Gecko")),
    ("userAgent", Value::UserAgent),
    ("language", Value::Str(LANGUAGES[0])),
    ("onLine", Value::Bool(true)),
    ("webdriver", Value::Bool(false)),
    ("deviceMemory", Value::Number(8.0)),
];

/// Attributes holding one object each, in [`object_get`]'s `data` order.
const OBJECTS: [&str; 4] = [
    "userActivation",
    "connection",
    "mediaCapabilities",
    "permissions",
];

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let name = if super::worker::is_worker(scope) {
        "WorkerNavigator"
    } else {
        "Navigator"
    };
    let template = interface_template(scope, name);
    let ctor = template.get_function(scope).expect("Navigator constructor");
    global.set(scope, v8_str(scope, name).into(), ctor.into());
    let key = v8_str(scope, "prototype");
    let Some(prototype) = ctor
        .get(scope, key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok())
    else {
        return;
    };
    for (index, (name, _)) in ATTRIBUTES.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            prototype,
            name,
            in_own_window(attribute_get),
            None,
            Some(data.into()),
            true,
        );
    }
    accessor(
        scope,
        prototype,
        "languages",
        in_own_window(languages_get),
        None,
        None,
        true,
    );
    accessor(
        scope,
        prototype,
        "doNotTrack",
        in_own_window(do_not_track_get),
        None,
        None,
        true,
    );
    for (index, name) in ["plugins", "mimeTypes"].into_iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        accessor(
            scope,
            prototype,
            name,
            in_own_window(plugin_list_get),
            None,
            Some(data.into()),
            true,
        );
    }
    operation(scope, prototype, "javaEnabled", 0, java_enabled, None);
    operation(scope, prototype, "sendBeacon", 1, beacon::send_beacon, None);
    for (index, name) in OBJECTS.into_iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        let getter = in_own_window(object_get);
        accessor(
            scope,
            prototype,
            name,
            getter,
            None,
            Some(data.into()),
            true,
        );
    }
    let (plugins, mime_types) = plugins::install(scope, global);
    let objects = [
        user_activation::install(scope, global),
        connection::install(scope, global),
        media_capabilities::install(scope, global),
        permissions::install(scope, global),
    ];

    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("navigator instance");
    let _ = instance.set_prototype(scope, prototype.into());
    let languages = frozen_languages(scope);
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicNavigator {
            instance: v8::Global::new(scope, instance),
            languages: v8::Global::new(scope, languages),
            plugins: v8::Global::new(scope, plugins),
            mime_types: v8::Global::new(scope, mime_types),
            objects: objects.map(|object| v8::Global::new(scope, object)),
        }));
    accessor(
        scope,
        global,
        "navigator",
        in_own_window(navigator_get),
        None,
        None,
        true,
    );
    media_devices::expose_if_secure(scope);
    clipboard::expose_if_secure(scope);
}

fn frozen_languages<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Array> {
    let elements: Vec<v8::Local<v8::Value>> = LANGUAGES
        .iter()
        .map(|language| v8_str(scope, language).into())
        .collect();
    let array = v8::Array::new_with_elements(scope, &elements);
    let _ = array.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    array
}

/// The current window's `Navigator.prototype`.
fn prototype_of<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicNavigator>()?;
    let prototype = v8::Local::new(scope, &slot.instance).get_prototype(scope)?;
    prototype.try_into().ok()
}

/// Whether `this` is the `Navigator`; throws a TypeError if not.
fn this_navigator(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<IntrinsicNavigator>> {
    let slot = scope
        .get_current_context()
        .get_slot::<IntrinsicNavigator>()
        .filter(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if slot.is_none() {
        illegal_invocation(scope);
    }
    slot
}

fn navigator_get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicNavigator>() {
        rv.set(v8::Local::new(scope, &slot.instance).into());
    }
}

fn attribute_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_none() {
        return;
    }
    let Some((_, value)) = args
        .data()
        .int32_value(scope)
        .and_then(|index| ATTRIBUTES.get(usize::try_from(index).ok()?))
    else {
        return;
    };
    let value: v8::Local<v8::Value> = match value {
        Value::Str(text) => v8_str(scope, text).into(),
        Value::Bool(flag) => v8::Boolean::new(scope, *flag).into(),
        Value::Number(number) => v8::Number::new(scope, *number).into(),
        Value::UserAgent => v8_str(scope, crate::fetch::http::USER_AGENT).into(),
        Value::AppVersion => v8_str(scope, app_version(crate::fetch::http::USER_AGENT)).into(),
        Value::HardwareConcurrency => v8::Number::new(scope, hardware_concurrency()).into(),
    };
    rv.set(value);
}

/// `plugins` (`data` 0) or `mimeTypes` (1).
fn plugin_list_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(slot) = this_navigator(scope, &args) else {
        return;
    };
    let list = match args.data().int32_value(scope) {
        Some(0) => &slot.plugins,
        _ => &slot.mime_types,
    };
    rv.set(v8::Local::new(scope, list).into());
}

/// One of the [`OBJECTS`], by `data` index.
fn object_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(slot) = this_navigator(scope, &args) else {
        return;
    };
    let object = args
        .data()
        .int32_value(scope)
        .and_then(|index| slot.objects.get(usize::try_from(index).ok()?));
    if let Some(object) = object {
        rv.set(v8::Local::new(scope, object).into());
    }
}

fn languages_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(slot) = this_navigator(scope, &args) {
        rv.set(v8::Local::new(scope, &slot.languages).into());
    }
}

/// `doNotTrack` is null until the user turns the preference on.
fn do_not_track_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_some() {
        rv.set_null();
    }
}

fn java_enabled(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_some() {
        rv.set_bool(false);
    }
}

/// <https://html.spec.whatwg.org/multipage/system-state.html#dom-navigator-appversion>:
/// the user agent after `Mozilla/`.
fn app_version(user_agent: &str) -> &str {
    user_agent.strip_prefix("Mozilla/").unwrap_or("4.0")
}

/// <https://html.spec.whatwg.org/multipage/workers.html#dom-navigator-hardwareconcurrency>:
/// the logical processors available to the user agent.
fn hardware_concurrency() -> f64 {
    std::thread::available_parallelism().map_or(1, usize::from) as f64
}
