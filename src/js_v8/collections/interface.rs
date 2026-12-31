//! The `NodeList`, `HTMLCollection` and `NamedNodeMap` interface objects.

use v8::MapFnTo;

use super::super::node_create::{install_map_methods, v8_str};
use super::super::registry::NodeRegistry;
use super::super::runtime::type_error;
use super::super::templates::{self, TemplateKind};
use super::{FIELD_COUNT, handlers, nodes};

/// Defines the interfaces on the current context's global.
pub(in crate::js_v8) fn install(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) {
    let iterable = ["entries", "keys", "values", "forEach"];
    define(
        scope,
        registry,
        TemplateKind::NodeList,
        "NodeList",
        &iterable,
    );
    define(
        scope,
        registry,
        TemplateKind::HtmlCollection,
        "HTMLCollection",
        &[],
    );
    define(
        scope,
        registry,
        TemplateKind::NamedNodeMap,
        "NamedNodeMap",
        &[],
    );
}

/// `shared` are the methods that are `Array.prototype`'s own.
fn define(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    kind: TemplateKind,
    name: &'static str,
    shared: &[&str],
) {
    let class_name = v8_str(scope, name);
    let interface = v8::FunctionTemplate::builder(illegal_constructor)
        .data(class_name.into())
        .build(scope);
    interface.set_class_name(class_name);
    interface.read_only_prototype();
    let instance = interface.instance_template(scope);
    instance.set_internal_field_count(FIELD_COUNT);
    instance.set_indexed_property_handler(handlers::indexed());
    if kind != TemplateKind::NodeList {
        instance.set_named_property_handler(handlers::named());
    }
    templates::store(scope, registry, kind, instance);

    let interface = interface.get_function(scope).expect("interface object");
    let key = v8_str(scope, "prototype");
    let prototype = interface.get(scope, key.into());
    let prototype = v8::Local::<v8::Object>::try_from(prototype.expect("prototype"))
        .expect("an interface's prototype is an object");
    let global = scope.get_current_context().global(scope);
    let array = get(scope, global, "Array");
    let array = get(scope, array, "prototype");
    for method in shared {
        let key = v8_str(scope, method);
        if let Some(function) = array.get(scope, key.into()) {
            prototype.set(scope, key.into(), function);
        }
    }
    let getter = function(scope, name, "get length", 0, length);
    let undefined = v8::undefined(scope).into();
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), undefined);
    descriptor.set_enumerable(true);
    descriptor.set_configurable(true);
    let key = v8_str(scope, "length");
    prototype.define_property(scope, key.into(), &descriptor);
    let method = function(scope, name, "item", 1, item);
    let key = v8_str(scope, "item");
    prototype.set(scope, key.into(), method.into());
    if kind == TemplateKind::HtmlCollection {
        let method = function(scope, name, "namedItem", 1, named_item);
        let key = v8_str(scope, "namedItem");
        prototype.set(scope, key.into(), method.into());
    }
    if kind == TemplateKind::NamedNodeMap {
        install_map_methods(scope, prototype);
    }
    use v8::PropertyAttribute as Attribute;
    let key = v8_str(scope, "values");
    let iterator = v8::Symbol::get_iterator(scope);
    if let Some(values) = array.get(scope, key.into()) {
        prototype.define_own_property(scope, iterator.into(), values, Attribute::DONT_ENUM);
    }
    let tag = v8::Symbol::get_to_string_tag(scope);
    let read_only = Attribute::DONT_ENUM | Attribute::READ_ONLY;
    prototype.define_own_property(scope, tag.into(), class_name.into(), read_only);
    global.define_own_property(
        scope,
        class_name.into(),
        interface.into(),
        Attribute::DONT_ENUM,
    );
}

fn get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    name: &str,
) -> v8::Local<'s, v8::Object> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
        .expect("Array is still V8's own")
}

/// A method whose data is the interface's name, for its error messages.
fn function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    interface: &str,
    name: &str,
    length: i32,
    callback: impl MapFnTo<v8::FunctionCallback>,
) -> v8::Local<'s, v8::Function> {
    let data = v8_str(scope, interface).into();
    let function = v8::Function::builder(callback)
        .data(data)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("native function");
    function.set_name(v8_str(scope, name));
    function
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if args.is_construct_call() {
        let interface = args.data().to_rust_string_lossy(scope);
        let message = format!("Failed to construct '{interface}': Illegal constructor");
        return type_error(scope, &message);
    }
    type_error(scope, "Illegal constructor");
}

/// The receiver's nodes and the first argument of `method`, which it needs.
fn receiver<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    method: &str,
) -> Option<v8::Local<'s, v8::Array>> {
    let Some(nodes) = nodes(scope, args.this()) else {
        type_error(scope, "Illegal invocation");
        return None;
    };
    if !method.is_empty() && args.length() == 0 {
        let interface = args.data().to_rust_string_lossy(scope);
        let message = format!(
            "Failed to execute '{method}' on '{interface}': 1 argument required, but only 0 present."
        );
        type_error(scope, &message);
        return None;
    }
    Some(nodes)
}

fn length<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if let Some(nodes) = receiver(scope, &args, "") {
        rv.set_uint32(nodes.length());
    }
}

fn item<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(nodes) = receiver(scope, &args, "item") else {
        return;
    };
    let Some(index) = args.get(0).uint32_value(scope) else {
        return;
    };
    rv.set_null();
    if index < nodes.length()
        && let Some(node) = nodes.get_index(scope, index)
    {
        rv.set(node);
    }
}

fn named_item<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut rv: v8::ReturnValue,
) {
    if receiver(scope, &args, "namedItem").is_none() {
        return;
    }
    let Some(name) = args.get(0).to_string(scope) else {
        return;
    };
    let name = name.to_rust_string_lossy(scope);
    match handlers::find(scope, args.this(), &name) {
        Some(node) => rv.set(node),
        None => rv.set_null(),
    }
}
