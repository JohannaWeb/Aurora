//! Native `Location`
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-location-interface>
//! and the document's URL it reflects, which `document.URL`, relative URL
//! resolution and the address bar read too.

use std::rc::Rc;

use v8::MapFnTo;

use super::dom_exception::throw_dom_exception;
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
const COMPONENTS: [&str; 7] = ["protocol", "host", "hostname", "port", "pathname", "search", "hash"];

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>, registry: &NodeRegistry) {
    let template = interface_template(scope, "Location");
    let ctor = template.get_function(scope).expect("Location constructor");
    global.set(scope, v8_str(scope, "Location").into(), ctor.into());
    let instance = template.instance_template(scope).new_instance(scope).expect("location instance");
    let key = v8_str(scope, "prototype");
    if let Some(prototype) = ctor.get(scope, key.into()) {
        let _ = instance.set_prototype(scope, prototype);
    }

    // [LegacyUnforgeable]: every member is an own, non-configurable property.
    accessor(scope, instance, "href", href_get.map_fn_to(), Some(href_set.map_fn_to()), None, false);
    for (index, name) in COMPONENTS.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32).into();
        accessor(scope, instance, name, component_get.map_fn_to(), Some(component_set.map_fn_to()), Some(data), false);
    }
    accessor(scope, instance, "origin", origin_get.map_fn_to(), None, None, false);
    method(scope, instance, "assign", 1, assign);
    method(scope, instance, "replace", 1, replace);
    method(scope, instance, "reload", 0, reload);
    method(scope, instance, "toString", 0, href_get);
    let origins = v8::Array::new(scope, 0);
    let key = v8_str(scope, "ancestorOrigins");
    instance.define_own_property(
        scope,
        key.into(),
        origins.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE,
    );
    scope.get_current_context().set_slot(Rc::new(IntrinsicLocation {
        instance: v8::Global::new(scope, instance),
    }));

    // `window.location` and `document.location`: [PutForwards=href].
    accessor(scope, global, "location", location_get.map_fn_to(), Some(href_set.map_fn_to()), None, false);
    let document_prototype = registry.interface_prototypes.borrow().get("Document").cloned();
    if let Some(prototype) = document_prototype {
        let prototype = v8::Local::new(scope, prototype);
        accessor(scope, prototype, "location", location_get.map_fn_to(), Some(href_set.map_fn_to()), None, true);
    }
    // `self.origin`: [Replaceable].
    accessor(scope, global, "origin", origin_get.map_fn_to(), Some(replace_own.map_fn_to()), None, true);
}

/// An interface object that throws when constructed, with its class string.
pub(super) fn interface_template<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::FunctionTemplate> {
    let template = v8::FunctionTemplate::new(scope, illegal_constructor);
    let class_name = v8_str(scope, name);
    template.set_class_name(class_name);
    template.read_only_prototype();
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    template
}

fn illegal_constructor(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let message = v8_str(scope, "Illegal constructor");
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
    let function = |scope: &mut v8::PinScope<'s, '_>, callback: v8::FunctionCallback| {
        let mut builder = v8::FunctionTemplate::builder_raw(callback);
        if let Some(data) = data {
            builder = builder.data(data);
        }
        builder.build(scope).get_function(scope).expect("accessor function")
    };
    let getter = function(scope, getter);
    let setter: v8::Local<v8::Value> = match setter {
        Some(setter) => function(scope, setter).into(),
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
fn this_location(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> Option<Rc<NodeRegistry>> {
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

fn location_get(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicLocation>() {
        rv.set(v8::Local::new(scope, &slot.instance).into());
    }
}

fn href_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
    rv.set(v8_str(scope, url(&registry).as_str()).into());
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-location-href>
/// setter, also reached through `window.location` and `document.location`.
fn href_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else { return };
    let Some(target) = parse_argument(scope, &registry, &args) else { return };
    navigate(scope, &registry, target, false);
}

fn component_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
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
fn component_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
    let Some(value) = args.get(0).to_string(scope) else { return };
    let value = value.to_rust_string_lossy(scope);
    let current = url(&registry);
    let mut copy = current.clone();
    let index = component_index(scope, &args);
    let cannot_be_a_base = copy.cannot_be_a_base();
    match index {
        0 => {
            if url::quirks::set_protocol(&mut copy, &value).is_err() || !matches!(copy.scheme(), "http" | "https") {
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

fn origin_get(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else { return };
    rv.set(v8_str(scope, &url::quirks::origin(&url(&registry))).into());
}

/// A [Replaceable] setter: shadow the accessor with an own data property.
fn replace_own(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let key = v8_str(scope, "origin");
    let _ = args.this().create_data_property(scope, key.into(), args.get(0));
}

fn assign(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
    let Some(target) = parse_argument(scope, &registry, &args) else { return };
    navigate(scope, &registry, target, false);
}

fn replace(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
    let Some(target) = parse_argument(scope, &registry, &args) else { return };
    navigate(scope, &registry, target, true);
}

fn reload(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_location(scope, &args) else { return };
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
            throw_dom_exception(scope, "SyntaxError", &format!("'{value}' is not a valid URL."));
            None
        }
    }
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#location-object-navigate>:
/// a fragment navigation when only the fragment changes, else a navigation
/// for the window to perform.
pub(super) fn navigate(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry, target: url::Url, replace: bool) {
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

/// <https://html.spec.whatwg.org/multipage/browsing-the-web.html#scroll-to-fragid>
/// after a navigation to `target` within the document.
pub(super) fn navigate_to_fragment(_scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry, target: url::Url, _replace: bool) {
    let fragment = target.fragment().unwrap_or_default().to_string();
    set_url(registry, target);
    super::dom_impl::scroll_to_document_fragment(registry, &fragment);
}
