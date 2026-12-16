//! `Function.prototype.toString` for a platform whose parts are partly
//! written in JavaScript. Functions from the engine's own scripts are
//! platform functions, so like the browser's built-ins they show
//! `function name() { [native code] }` instead of their source. Page
//! functions keep V8's behaviour.

use super::node_create::v8_str;

const ORIGINAL: &str = "__aurora_function_to_string__";

/// Replaces `Function.prototype.toString`, keeping V8's own for page code.
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, context: v8::Local<v8::Context>) {
    let global = context.global(scope);
    let function_key = v8_str(scope, "Function");
    let Some(function_ctor) = global
        .get(scope, function_key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    else {
        return;
    };
    let prototype_key = v8_str(scope, "prototype");
    let Some(prototype) = function_ctor
        .get(scope, prototype_key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    else {
        return;
    };
    let name = v8_str(scope, "toString");
    let Some(original) = prototype.get(scope, name.into()) else {
        return;
    };
    super::internals::set(scope, ORIGINAL, original);
    let Some(replacement) = v8::FunctionTemplate::builder(to_string)
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .get_function(scope)
    else {
        return;
    };
    replacement.set_name(name);
    prototype.define_own_property(
        scope,
        name.into(),
        replacement.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
}

fn to_string(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let this = args.this();
    if let Ok(function) = v8::Local::<v8::Function>::try_from(this)
        && super::internals::is_engine_function(scope, function)
    {
        let name = function.get_name(scope).to_rust_string_lossy(scope);
        let source = format!("function {name}() {{ [native code] }}");
        retval.set(v8_str(scope, &source).into());
        return;
    }
    let Some(original) = super::internals::hook(scope, ORIGINAL) else {
        return;
    };
    let mut arguments = Vec::with_capacity(args.length() as usize);
    for index in 0..args.length() {
        arguments.push(args.get(index));
    }
    if let Some(result) = original.call(scope, this.into(), &arguments) {
        retval.set(result);
    }
}

/// Names the engine's unnamed functions after the property that holds
/// them, as WebIDL names operations and accessors (`fetch`, `get body`),
/// on the global object and on the prototypes of its interfaces.
pub(crate) fn name_engine_functions(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    name_properties(scope, global);
    let Some(keys) = global.get_own_property_names(scope, Default::default()) else {
        return;
    };
    let prototype_key = v8_str(scope, "prototype");
    for index in 0..keys.length() {
        let Some(key) = keys.get_index(scope, index) else {
            continue;
        };
        let Some(value) = global
            .get_own_property_descriptor(scope, key.cast())
            .and_then(|descriptor| v8::Local::<v8::Object>::try_from(descriptor).ok())
            .and_then(|descriptor| {
                let value_key = v8_str(scope, "value");
                descriptor.get(scope, value_key.into())
            })
        else {
            continue;
        };
        let Ok(constructor) = v8::Local::<v8::Function>::try_from(value) else {
            continue;
        };
        if !super::internals::is_engine_function(scope, constructor) {
            continue;
        }
        if let Some(prototype) = constructor
            .get(scope, prototype_key.into())
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
        {
            name_properties(scope, prototype);
        }
        name_properties(scope, constructor.into());
    }
}

fn name_properties(scope: &mut v8::PinScope<'_, '_>, object: v8::Local<v8::Object>) {
    let Some(keys) = object.get_own_property_names(scope, Default::default()) else {
        return;
    };
    for index in 0..keys.length() {
        let Some(key) = keys.get_index(scope, index) else {
            continue;
        };
        let Ok(key) = v8::Local::<v8::String>::try_from(key) else {
            continue;
        };
        let Some(descriptor) = object
            .get_own_property_descriptor(scope, key.into())
            .and_then(|descriptor| v8::Local::<v8::Object>::try_from(descriptor).ok())
        else {
            continue;
        };
        let name = key.to_rust_string_lossy(scope);
        for (field, prefix) in [("value", ""), ("get", "get "), ("set", "set ")] {
            let field_key = v8_str(scope, field);
            let Some(function) = descriptor
                .get(scope, field_key.into())
                .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
            else {
                continue;
            };
            if super::internals::is_engine_function(scope, function)
                && function.get_name(scope).length() == 0
            {
                let full = v8_str(scope, &format!("{prefix}{name}"));
                function.set_name(full);
            }
        }
    }
}
