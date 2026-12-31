//! Native `Location`
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-location-interface>
//! and the document's URL it reflects, which `document.URL`, relative URL
//! resolution and the address bar read too.

mod callbacks;

use std::rc::Rc;

use v8::MapFnTo;

use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// The `Location` object, for brand checks.
struct IntrinsicLocation {
    instance: v8::Global<v8::Object>,
}

/// The document's URL.
pub(super) fn url(registry: &NodeRegistry) -> url::Url {
    registry.url.borrow().clone()
}

/// Change the document's URL without a navigation (load, `pushState`,
/// fragment navigations).
pub(super) fn set_url(registry: &NodeRegistry, url: url::Url) {
    *registry.url.borrow_mut() = url;
}

/// URL components with a getter and a setter, in `data` index order.
const COMPONENTS: [&str; 7] = [
    "protocol", "host", "hostname", "port", "pathname", "search", "hash",
];

pub(super) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    registry: &NodeRegistry,
) {
    let (instance, _) = make(scope, global, "Location");

    // [LegacyUnforgeable]: every member is an own, non-configurable property.
    accessor(
        scope,
        instance,
        "href",
        callbacks::href_get.map_fn_to(),
        Some(callbacks::href_set.map_fn_to()),
        None,
        false,
    );
    for (index, name) in COMPONENTS.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32).into();
        accessor(
            scope,
            instance,
            name,
            callbacks::component_get.map_fn_to(),
            Some(callbacks::component_set.map_fn_to()),
            Some(data),
            false,
        );
    }
    accessor(
        scope,
        instance,
        "origin",
        callbacks::origin_get.map_fn_to(),
        None,
        None,
        false,
    );
    method(scope, instance, "assign", 1, callbacks::assign);
    method(scope, instance, "replace", 1, callbacks::replace);
    method(scope, instance, "reload", 0, callbacks::reload);
    method(scope, instance, "toString", 0, callbacks::href_get);
    let origins = v8::Array::new(scope, 0);
    let key = v8_str(scope, "ancestorOrigins");
    instance.define_own_property(
        scope,
        key.into(),
        origins.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE,
    );

    // `window.location` and `document.location`: [PutForwards=href].
    accessor(
        scope,
        global,
        "location",
        callbacks::location_get.map_fn_to(),
        Some(callbacks::href_set.map_fn_to()),
        None,
        false,
    );
    let document_prototype = registry
        .interface_prototypes
        .borrow()
        .get("Document")
        .cloned();
    if let Some(prototype) = document_prototype {
        let prototype = v8::Local::new(scope, prototype);
        accessor(
            scope,
            prototype,
            "location",
            callbacks::location_get.map_fn_to(),
            Some(callbacks::href_set.map_fn_to()),
            None,
            true,
        );
    }
    install_origin(scope, global);
}

/// `WorkerLocation`, which can't navigate:
/// <https://html.spec.whatwg.org/multipage/workers.html#worker-locations>.
pub(super) fn install_for_worker<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
) {
    let (_, prototype) = make(scope, global, "WorkerLocation");
    let href = callbacks::href_get.map_fn_to();
    accessor(scope, prototype, "href", href, None, None, true);
    let origin = callbacks::origin_get.map_fn_to();
    accessor(scope, prototype, "origin", origin, None, None, true);
    for (index, name) in COMPONENTS.iter().enumerate() {
        let data = Some(v8::Integer::new(scope, index as i32).into());
        let component = callbacks::component_get.map_fn_to();
        accessor(scope, prototype, name, component, None, data, true);
    }
    method(scope, prototype, "toString", 0, callbacks::href_get);
    let location = callbacks::location_get.map_fn_to();
    accessor(scope, global, "location", location, None, None, true);
    install_origin(scope, global);
}

/// Makes the current context's location object, and returns it and its
/// prototype.
fn make<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    interface: &str,
) -> (v8::Local<'s, v8::Object>, v8::Local<'s, v8::Object>) {
    let template = interface_template(scope, interface);
    let ctor = template.get_function(scope).expect("location constructor");
    global.set(scope, v8_str(scope, interface).into(), ctor.into());
    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("location instance");
    let key = v8_str(scope, "prototype");
    let prototype = ctor.get(scope, key.into()).expect("location prototype");
    let prototype = prototype.try_into().expect("a prototype is an object");
    let _ = instance.set_prototype(scope, v8::Local::<v8::Object>::into(prototype));
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicLocation {
            instance: v8::Global::new(scope, instance),
        }));
    (instance, prototype)
}

/// `self.origin`: [Replaceable].
fn install_origin<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    accessor(
        scope,
        global,
        "origin",
        callbacks::window_origin_get.map_fn_to(),
        Some(callbacks::replace_own.map_fn_to()),
        None,
        true,
    );
}

/// An interface object that throws when constructed, with its class string.
pub(super) fn interface_template<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let class_name = v8_str(scope, name);
    let template = v8::FunctionTemplate::builder(illegal_constructor)
        .data(class_name.into())
        .build(scope);
    template.set_class_name(class_name);
    template.read_only_prototype();
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    template
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let mut message = "Illegal constructor".to_string();
    if args.is_construct_call() {
        let name = args.data().to_rust_string_lossy(scope);
        message = format!("Failed to construct '{name}': {message}");
    }
    let message = v8_str(scope, &message);
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

/// Define an enumerable accessor property `name` on `object`.
pub(super) fn accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    getter: v8::FunctionCallback,
    setter: Option<v8::FunctionCallback>,
    data: Option<v8::Local<'s, v8::Value>>,
    configurable: bool,
) {
    let function = |scope: &mut v8::PinScope<'s, '_>, kind, callback: v8::FunctionCallback| {
        let mut builder = v8::FunctionTemplate::builder_raw(callback);
        if let Some(data) = data {
            builder = builder.data(data);
        }
        let function = builder
            .build(scope)
            .get_function(scope)
            .expect("accessor function");
        function.set_name(v8_str(scope, &format!("{kind} {name}")));
        function
    };
    let getter = function(scope, "get", getter);
    let setter: v8::Local<v8::Value> = match setter {
        Some(setter) => function(scope, "set", setter).into(),
        None => v8::undefined(scope).into(),
    };
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter);
    descriptor.set_enumerable(true);
    descriptor.set_configurable(configurable);
    let key = v8_str(scope, name);
    object.define_property(scope, key.into(), &descriptor);
}

/// Define an enumerable method `name` on `object`; non-configurable, as
/// for [LegacyUnforgeable] operations.
pub(super) fn method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let function = v8::FunctionTemplate::builder(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .get_function(scope)
        .expect("method function");
    let key = v8_str(scope, name);
    object.define_own_property(
        scope,
        key.into(),
        function.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE,
    );
}

/// The registry, after checking `this` is the `Location` object.
fn this_location(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<NodeRegistry>> {
    let context = scope.get_current_context();
    let is_location = context
        .get_slot::<IntrinsicLocation>()
        .is_some_and(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if !is_location {
        let message = v8_str(scope, "Illegal invocation");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return None;
    }
    context.get_slot::<NodeRegistry>()
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#location-object-navigate>:
/// a fragment navigation when only the fragment changes, else a navigation
/// for the window to perform.
pub(super) fn navigate(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    target: url::Url,
    replace: bool,
) {
    let current = url(registry);
    if target.fragment().is_some() && same_except_fragment(&current, &target) {
        navigate_to_fragment(scope, registry, target, replace);
        return;
    }
    *registry.pending_navigation.borrow_mut() = Some(target.into());
}

fn same_except_fragment(a: &url::Url, b: &url::Url) -> bool {
    a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
}

/// A navigation to `target` within the document, which adds a session
/// history entry (or replaces the current one).
pub(super) fn navigate_to_fragment(
    _scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    target: url::Url,
    replace: bool,
) {
    super::history::navigate_to_fragment(registry, target, replace);
}
