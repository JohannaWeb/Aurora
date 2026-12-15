//! `navigator.plugins` and `navigator.mimeTypes`
//! <https://html.spec.whatwg.org/multipage/system-state.html#pdf-viewing-support>.
//!
//! Aurora has no PDF viewer, so `pdfViewerEnabled` is false and both lists are
//! empty, as the spec requires. `Plugin` and `MimeType` exist as interfaces
//! with no instances.

use std::rc::Rc;

use v8::MapFnTo;

use super::super::location::{accessor, interface_template};
use super::super::node_create::v8_str;
use super::{illegal_invocation, operation};

/// The two list objects, for brand checks.
struct IntrinsicPluginLists {
    plugins: v8::Global<v8::Object>,
    mime_types: v8::Global<v8::Object>,
}

/// Which interface a callback serves, as its `data`.
const PLUGIN_ARRAY: i32 = 0;
const MIME_TYPE_ARRAY: i32 = 1;
/// `Plugin` and `MimeType`: no object passes their brand check.
const NO_INSTANCES: i32 = 2;

/// Install the four interfaces and return `plugins` and `mimeTypes`.
pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) -> (v8::Local<'s, v8::Object>, v8::Local<'s, v8::Object>) {
    let plugins = list_interface(scope, global, "PluginArray", PLUGIN_ARRAY, true);
    let mime_types = list_interface(scope, global, "MimeTypeArray", MIME_TYPE_ARRAY, false);
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicPluginLists {
            plugins: v8::Global::new(scope, plugins),
            mime_types: v8::Global::new(scope, mime_types),
        }));

    if let Some(prototype) = interface(scope, global, "Plugin").1 {
        for name in ["name", "filename", "description", "length"] {
            no_instance_accessor(scope, prototype, name);
        }
        list_operations(scope, prototype, NO_INSTANCES);
    }
    if let Some(prototype) = interface(scope, global, "MimeType").1 {
        for name in ["type", "description", "suffixes", "enabledPlugin"] {
            no_instance_accessor(scope, prototype, name);
        }
    }
    (plugins, mime_types)
}

/// The interface object `name` on `global`, its template and its prototype.
fn interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    name: &str,
) -> (
    v8::Local<'s, v8::FunctionTemplate>,
    Option<v8::Local<'s, v8::Object>>,
) {
    let template = interface_template(scope, name);
    let ctor = template.get_function(scope).expect("interface object");
    global.set(scope, v8_str(scope, name).into(), ctor.into());
    let key = v8_str(scope, "prototype");
    let prototype = ctor
        .get(scope, key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok());
    (template, prototype)
}

/// `PluginArray` or `MimeTypeArray` and its one, empty, instance.
fn list_interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    name: &str,
    kind: i32,
    refresh: bool,
) -> v8::Local<'s, v8::Object> {
    let (template, prototype) = interface(scope, global, name);
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("plugin list instance");
    let Some(prototype) = prototype else {
        return instance;
    };
    let data = v8::Integer::new(scope, kind);
    accessor(
        scope,
        prototype,
        "length",
        length_get.map_fn_to(),
        None,
        Some(data.into()),
        true,
    );
    list_operations(scope, prototype, kind);
    if refresh {
        operation(
            scope,
            prototype,
            "refresh",
            0,
            refresh_op,
            Some(data.into()),
        );
    }
    let _ = instance.set_prototype(scope, prototype.into());
    instance
}

fn list_operations<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    kind: i32,
) {
    let data = v8::Integer::new(scope, kind);
    operation(scope, prototype, "item", 1, lookup, Some(data.into()));
    operation(scope, prototype, "namedItem", 1, lookup, Some(data.into()));
}

fn no_instance_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
) {
    let data = v8::Integer::new(scope, NO_INSTANCES);
    accessor(
        scope,
        prototype,
        name,
        no_instance_get.map_fn_to(),
        None,
        Some(data.into()),
        true,
    );
}

/// Whether `this` is the list the callback's `data` names; throws if not.
fn check_receiver(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> bool {
    let kind = args.data().int32_value(scope).unwrap_or(NO_INSTANCES);
    let lists = scope
        .get_current_context()
        .get_slot::<IntrinsicPluginLists>();
    let expected = lists.and_then(|lists| match kind {
        PLUGIN_ARRAY => Some(v8::Local::new(scope, &lists.plugins)),
        MIME_TYPE_ARRAY => Some(v8::Local::new(scope, &lists.mime_types)),
        _ => None,
    });
    if expected.is_some_and(|expected| expected == args.this()) {
        return true;
    }
    illegal_invocation(scope);
    false
}

fn length_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if check_receiver(scope, &args) {
        rv.set_uint32(0);
    }
}

/// `item(index)` and `namedItem(name)`: the lists are empty, so null.
fn lookup(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !check_receiver(scope, &args) {
        return;
    }
    if args.length() < 1 {
        let message = v8_str(scope, "1 argument required, but only 0 present.");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    rv.set_null();
}

fn refresh_op(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    check_receiver(scope, &args);
}

fn no_instance_get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    check_receiver(scope, &args);
}
