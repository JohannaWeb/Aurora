//! `window.name`: the target name of the window's navigable.
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-name>
//!
//! A frame starts with its element's `name` and keeps what script assigns
//! when it navigates. A top-level page starts with an empty name: Aurora
//! builds a new window for each navigation and does not carry names over.

use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// Defines the `name` accessor on the current context's global object.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let getter = v8::Function::builder(get)
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window.name getter");
    getter.set_name(v8_str(scope, "get name"));
    let setter = v8::Function::builder(set)
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window.name setter");
    setter.set_name(v8_str(scope, "set name"));
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter.into());
    descriptor.set_enumerable(true);
    descriptor.set_configurable(true);
    let key = v8_str(scope, "name");
    global.define_property(scope, key.into(), &descriptor);
}

fn get(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>();
    let name = registry.and_then(|registry| registry.target_name.borrow().clone());
    rv.set(v8_str(scope, &name.unwrap_or_default()).into());
}

fn set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    // Converting to a string may run script, so it comes before the borrow.
    let Some(value) = args.get(0).to_string(scope) else {
        return;
    };
    let value = value.to_rust_string_lossy(scope);
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>()
        && let Some(name) = &mut *registry.target_name.borrow_mut()
    {
        *name = value;
    }
}
