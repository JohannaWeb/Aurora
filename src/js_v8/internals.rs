//! The engine's private object: the hooks that Rust and the engine's own
//! scripts share (`__aurora_dispatch_key__`, `__aurora_fetch_start__`, …).
//!
//! Page scripts can't reach it. It lives in a context slot, and the engine's
//! scripts receive it as their `__aurora` parameter, so `window` carries only
//! standard globals, as in other browsers.

use super::node_create::v8_str;

struct Internals(v8::Global<v8::Object>);

/// Creates the context's private object. Call once, before anything installs
/// a hook.
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, context: v8::Local<v8::Context>) {
    let null = v8::null(scope).into();
    let object = v8::Object::with_prototype_and_properties(scope, null, &[], &[]);
    context.set_slot(std::rc::Rc::new(Internals(v8::Global::new(scope, object))));
}

/// The current context's private object.
pub(crate) fn object<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let slot = scope
        .get_current_context()
        .get_slot::<Internals>()
        .expect("engine internals are installed when the context is created");
    v8::Local::new(scope, &slot.0)
}

/// The value stored under `name`.
pub(crate) fn get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let object = object(scope);
    let key = v8_str(scope, name);
    object.get(scope, key.into())
}

/// The hook function stored under `name`, if the engine's scripts set one.
pub(crate) fn hook<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    get(scope, name).and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
}

/// Stores `value` under `name`.
pub(crate) fn set(scope: &mut v8::PinScope<'_, '_>, name: &str, value: v8::Local<v8::Value>) {
    let object = object(scope);
    let key = v8_str(scope, name);
    object.set(scope, key.into(), value);
}

/// Stores a native function under `name`.
pub(crate) fn set_fn(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let function = v8::FunctionTemplate::new(scope, callback)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    set(scope, name, function.into());
}

/// Runs one of the engine's own scripts with the private object in scope
/// as `__aurora`. Returns the exception message if it threw.
pub(crate) fn run_script(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<v8::HandleScope>>,
    source: &str,
) -> Result<(), String> {
    let wrapped = format!("(function (__aurora) {{\n{source}\n}})");
    let code = v8::String::new(scope, &wrapped).ok_or("script source exceeds V8 string limits")?;
    let function = v8::Script::compile(scope, code, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok());
    let internals = object(scope);
    let global = scope.get_current_context().global(scope);
    let ran =
        function.and_then(|function| function.call(scope, global.into(), &[internals.into()]));
    match ran {
        Some(_) => Ok(()),
        None => Err(super::runtime::exception_message(
            scope,
            "engine script threw",
        )),
    }
}
