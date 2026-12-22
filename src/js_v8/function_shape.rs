//! Platform functions shaped like WebIDL's.
//!
//! WebIDL operations and accessors are built-in function objects: not
//! constructors, without a `prototype` property, and named after their
//! member (`fetch`, `get body`, `set body`). Parts of Aurora's platform are
//! JavaScript functions or templates built without the bindings helper, so
//! after bootstrap [`normalize`] replaces each member that is constructible
//! or unnamed with a native function of the right shape that calls it. It
//! also gives interface prototypes their `Symbol.toStringTag`, which is what
//! makes `String(performance)` say `[object Performance]`.

mod lengths;

use super::node_create::v8_str;

/// Constructors of the language itself whose prototypes have no
/// `Symbol.toStringTag` of their own; the others already have it.
#[rustfmt::skip]
const UNLABELLED: [&str; 30] = [
    "AggregateError", "Array", "BigInt64Array", "BigUint64Array", "Boolean", "Date", "Error",
    "EvalError", "Float16Array", "Float32Array", "Float64Array", "Function", "Int16Array",
    "Int32Array", "Int8Array", "Number", "Object", "Proxy", "RangeError", "ReferenceError",
    "RegExp", "String", "SuppressedError", "SyntaxError", "TypeError", "URIError", "Uint16Array",
    "Uint32Array", "Uint8Array", "Uint8ClampedArray",
];

/// Replaces the misshapen members of `window` and of every interface on it
/// (prototype members and static members).
pub(crate) fn normalize(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    let prototype_key = v8_str(scope, "prototype");
    // Before members are wrapped: a wrapper copies its target's length.
    lengths::apply(scope, global);
    for key in own_string_keys(scope, global) {
        let name = key.to_rust_string_lossy(scope);
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            normalize_property(scope, global, key);
            continue;
        }
        // `Function.prototype.caller` and `.arguments` share the unnamed
        // %ThrowTypeError% built-in, which must stay as it is.
        if name == "Function" {
            continue;
        }
        let Some(interface) = data_value(scope, global, key)
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
            continue;
        };
        if interface.get_name(scope).length() == 0 {
            interface.set_name(key);
        }
        if let Some(prototype) = interface
            .get(scope, prototype_key.into())
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
        {
            label(scope, interface, prototype, key);
            for member in own_string_keys(scope, prototype) {
                if member.to_rust_string_lossy(scope) != "constructor" {
                    normalize_property(scope, prototype, member);
                }
            }
        }
        for member in own_string_keys(scope, interface.into()) {
            if member.to_rust_string_lossy(scope) != "prototype" {
                normalize_property(scope, interface.into(), member);
            }
        }
    }
}

/// Gives an interface prototype its class string:
/// <https://webidl.spec.whatwg.org/#dfn-class-string>. An alias or a named
/// constructor (`Image`, `webkitURL`) shares another interface's prototype
/// and must not rename it.
fn label(
    scope: &mut v8::PinScope<'_, '_>,
    interface: v8::Local<v8::Function>,
    prototype: v8::Local<v8::Object>,
    name: v8::Local<v8::String>,
) {
    // Not `get_name`: interfaces made by one script function share that.
    let name_key = v8_str(scope, "name");
    if UNLABELLED.contains(&name.to_rust_string_lossy(scope).as_str())
        || interface
            .get(scope, name_key.into())
            .is_none_or(|value| !value.strict_equals(name.into()))
    {
        return;
    }
    let tag = v8::Symbol::get_to_string_tag(scope);
    if prototype.has_own_property(scope, tag.into()) != Some(false) {
        return;
    }
    let constructor = v8_str(scope, "constructor");
    if prototype
        .get(scope, constructor.into())
        .is_some_and(|value| value.strict_equals(interface.into()))
    {
        let attributes = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM;
        prototype.define_own_property(scope, tag.into(), name.into(), attributes);
    }
}

fn own_string_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Vec<v8::Local<'s, v8::String>> {
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::SKIP_SYMBOLS,
        index_filter: v8::IndexFilter::SkipIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(keys) = object.get_own_property_names(scope, args) else {
        return Vec::new();
    };
    (0..keys.length())
        .filter_map(|index| keys.get_index(scope, index))
        .filter_map(|key| v8::Local::<v8::String>::try_from(key).ok())
        .collect()
}

fn descriptor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::String>,
) -> Option<v8::Local<'s, v8::Object>> {
    object
        .get_own_property_descriptor(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
}

fn field<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    descriptor: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8_str(scope, name);
    descriptor
        .get(scope, key.into())
        .filter(|value| !value.is_undefined())
}

fn data_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::String>,
) -> Option<v8::Local<'s, v8::Value>> {
    let descriptor = descriptor(scope, object, key)?;
    field(scope, descriptor, "value")
}

/// Whether `function` differs from a WebIDL member function called `name`.
/// A class is never misshapen here (it keeps its constructor behaviour); an
/// anonymous one is only given its name.
fn misshapen(
    scope: &mut v8::PinScope<'_, '_>,
    function: v8::Local<v8::Function>,
    name: &str,
) -> bool {
    let prototype_key = v8_str(scope, "prototype");
    let has_prototype = function
        .has_own_property(scope, prototype_key.into())
        .unwrap_or(false);
    let actual = function.get_name(scope).to_rust_string_lossy(scope);
    if has_prototype && is_class(scope, function) {
        if actual.is_empty() {
            function.set_name(v8_str(scope, name));
        }
        return false;
    }
    has_prototype || actual.is_empty() || (actual != name && (actual == "get" || actual == "set"))
}

/// Whether `function` is a real constructor (a class or an interface): its
/// prototype has members besides `constructor`, or inherits from something
/// other than `Object.prototype`. A plain `function` used as a method has
/// neither.
fn is_class(scope: &mut v8::PinScope<'_, '_>, function: v8::Local<v8::Function>) -> bool {
    let prototype_key = v8_str(scope, "prototype");
    let Some(prototype) = function
        .get(scope, prototype_key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    else {
        return false;
    };
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::KeepNumbers,
    };
    if prototype
        .get_own_property_names(scope, args)
        .is_some_and(|keys| keys.length() > 1)
    {
        return true;
    }
    let object_prototype = scope.get_current_context().global(scope);
    let object_key = v8_str(scope, "Object");
    let object_prototype = object_prototype
        .get(scope, object_key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
        .and_then(|object| object.get(scope, prototype_key.into()));
    match (prototype.get_prototype(scope), object_prototype) {
        (Some(parent), Some(object_prototype)) => !parent.strict_equals(object_prototype),
        _ => false,
    }
}

fn normalize_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::String>,
) {
    let Some(descriptor) = descriptor(scope, object, key) else {
        return;
    };
    let configurable = field(scope, descriptor, "configurable").is_some_and(|v| v.is_true());
    if !configurable {
        return;
    }
    let enumerable = field(scope, descriptor, "enumerable").is_some_and(|v| v.is_true());
    let member = key.to_rust_string_lossy(scope);
    let shaped = |scope: &mut v8::PinScope<'s, '_>,
                  value: Option<v8::Local<'s, v8::Value>>,
                  name: &str| {
        let function = value.and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())?;
        if !misshapen(scope, function, name) {
            return None;
        }
        Some((function, wrap(scope, function, name)?))
    };

    let mut changed = false;
    let mut property = if let Some(value) = field(scope, descriptor, "value") {
        let writable = field(scope, descriptor, "writable").is_some_and(|v| v.is_true());
        let Some((_, wrapper)) = shaped(scope, Some(value), &member) else {
            return;
        };
        changed = true;
        v8::PropertyDescriptor::new_from_value_writable(wrapper.into(), writable)
    } else {
        let get = field(scope, descriptor, "get");
        let set = field(scope, descriptor, "set");
        let get_name = format!("get {member}");
        let set_name = format!("set {member}");
        let new_get = match shaped(scope, get, &get_name) {
            Some((_, wrapper)) => {
                changed = true;
                wrapper.into()
            }
            None => get.unwrap_or_else(|| v8::undefined(scope).into()),
        };
        let new_set = match shaped(scope, set, &set_name) {
            Some((_, wrapper)) => {
                changed = true;
                wrapper.into()
            }
            None => set.unwrap_or_else(|| v8::undefined(scope).into()),
        };
        v8::PropertyDescriptor::new_from_get_set(new_get, new_set)
    };
    if !changed {
        return;
    }
    property.set_enumerable(enumerable);
    property.set_configurable(true);
    let _ = object.define_property(scope, key.into(), &property);
}

/// A non-constructible native function called `name` that calls `target`
/// with its receiver and arguments.
fn wrap<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: v8::Local<'s, v8::Function>,
    name: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let length_key = v8_str(scope, "length");
    let length = target
        .get(scope, length_key.into())
        .and_then(|value| value.int32_value(scope))
        .unwrap_or(0);
    let template = v8::FunctionTemplate::builder(forward)
        .data(target.into())
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    template.remove_prototype();
    let function = template.get_function(scope)?;
    function.set_name(v8_str(scope, name));
    Some(function)
}

fn forward(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Ok(target) = v8::Local::<v8::Function>::try_from(args.data()) else {
        return;
    };
    let arguments: Vec<_> = (0..args.length()).map(|index| args.get(index)).collect();
    if let Some(result) = target.call(scope, args.this().into(), &arguments) {
        rv.set(result);
    }
}
