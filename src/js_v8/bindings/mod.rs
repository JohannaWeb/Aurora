//! Runtime support for the bindings generated from `idl/*.idl` (see
//! `codegen/generate.rs`): interface objects, WebIDL argument conversion,
//! receiver brand checks and exception mapping. Member behaviour lives in
//! `dom_impl`, which implements the generated `<Interface>Members` traits.

mod conv;
mod hooks;
mod to_js;

#[allow(unused_imports)] // Used by generated [CEReactions] members.
use super::custom_elements::CeReactionsGuard;
use super::dom_impl::Dom;
pub(super) use super::node_create::{interface_for, node_from_js, v8_str};
use super::registry::NodeRegistry;
use crate::dom::NodePtr;
use crate::js_v8::collections::Collection;
use std::rc::Rc;

pub(super) use conv::string;
pub(super) use to_js::{ToJs, finish};

include!(concat!(env!("OUT_DIR"), "/web_interfaces.rs"));

/// Why a binding call failed, mapped to the exception WebIDL requires.
#[derive(Debug)]
pub(super) enum Error {
    Type(String),
    Dom {
        name: &'static str,
        message: String,
    },
    /// A JS exception is already pending (e.g. a throwing `toString`).
    Pending,
}

pub(super) type Fallible<T> = Result<T, Error>;

/// A `(Node or DOMString)` argument.
#[derive(Debug)]
pub(super) enum NodeOrString {
    Node(NodePtr),
    String(String),
}

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) {
    // Generated callbacks find the registry here rather than in per-function
    // data, so it lives exactly as long as the context.
    scope.get_current_context().set_slot(registry.clone());
    super::html_all_collection::install(scope);
    super::collections::install(scope, registry);
    install_interfaces(scope, registry);
    window_prototype_chain(scope, registry);
    super::event_handlers::install_on_window(scope);
    super::window_members::install(scope);
    hooks::install_hooks(scope);
    super::node_create::install_internals(scope);
}

fn define_interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &NodeRegistry,
    name: &'static str,
    parent: Option<v8::Local<'s, v8::FunctionTemplate>>,
    members: fn(&mut v8::PinScope<'_, '_>, v8::Local<v8::FunctionTemplate>),
) -> v8::Local<'s, v8::FunctionTemplate> {
    let template = v8::FunctionTemplate::builder(constructor)
        .data(v8_str(scope, name).into())
        .build(scope);
    template.set_class_name(v8_str(scope, name));
    template.read_only_prototype();
    if let Some(parent) = parent {
        template.inherit(parent);
    }
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        v8_str(scope, name).into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    // Templates freeze once instantiated, so members go on first.
    members(scope, template);
    super::node_create::install_prototype_members(scope, name, template.prototype_template(scope));
    super::event_handlers::install_on_prototype(scope, name, template.prototype_template(scope));
    if name == "Document" {
        super::html_all_collection::install_on_document_proto(
            scope,
            template.prototype_template(scope),
        );
    }
    let function = template.get_function(scope).expect("interface constructor");
    if let Some(parent) = parent {
        let parent = parent.get_function(scope).expect("parent constructor");
        function.set_prototype(scope, parent.into());
    }
    let prototype = function
        .get(scope, v8_str(scope, "prototype").into())
        .unwrap();
    let prototype = v8::Local::<v8::Object>::try_from(prototype).unwrap();
    registry
        .interface_prototypes
        .borrow_mut()
        .insert(name, v8::Global::new(scope, prototype));
    scope
        .get_current_context()
        .global(scope)
        .define_own_property(
            scope,
            v8_str(scope, name).into(),
            function.into(),
            v8::PropertyAttribute::DONT_ENUM,
        );
    template
}

/// Puts the global object on its WebIDL prototype chain: `window` ->
/// `Window.prototype` -> the named properties object (`WindowProperties`)
/// -> `EventTarget.prototype`, as in browsers.
fn window_prototype_chain(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) {
    let prototypes = registry.interface_prototypes.borrow();
    let window = v8::Local::new(scope, prototypes.get("Window").expect("Window interface"));
    let event_target = v8::Local::new(scope, prototypes.get("EventTarget").expect("EventTarget"));
    drop(prototypes);
    let properties = super::runtime::frame_properties::named_properties(scope);
    properties.set_prototype(scope, event_target.into());
    properties.define_own_property(
        scope,
        v8::Symbol::get_to_string_tag(scope).into(),
        v8_str(scope, "WindowProperties").into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    window.set_prototype(scope, properties.into());
    let global = scope.get_current_context().global(scope);
    global.set_prototype(scope, window.into());
}

pub(super) fn set_prototype(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    object: v8::Local<v8::Object>,
    interface: &str,
) {
    let prototypes = registry.interface_prototypes.borrow();
    let prototype = v8::Local::new(
        scope,
        prototypes.get(interface).expect("generated interface"),
    );
    object.set_prototype(scope, prototype.into());
}

// Constructor behavior migrates with the members in P2.2–P2.5. Keep the
// custom-element construction stack behind the generated HTMLElement identity.
fn constructor(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    // Of the generated interfaces only EventTarget (`new EventTarget()`, and
    // `super()` from classes extending it) and HTMLElement (custom elements'
    // `super()`) are constructible. The others have no constructor in their
    // IDL, so, as in browsers, calling one throws.
    let name = args.data().to_rust_string_lossy(scope);
    if name == "EventTarget" && args.is_construct_call() {
        return;
    }
    if name != "HTMLElement" {
        let message = if name == "EventTarget" {
            "Failed to construct 'EventTarget': Please use the 'new' operator."
        } else {
            "Illegal constructor"
        };
        let message = v8_str(scope, message);
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let hook = crate::js_v8::internals::get(scope, "__aurora_construct_html_element__");
    if let Some(hook) = hook.and_then(|v| v8::Local::<v8::Function>::try_from(v).ok()) {
        let is_constructor = v8::Boolean::new(scope, args.is_construct_call());
        if let Some(value) = hook.call(
            scope,
            args.this().into(),
            &[args.new_target(), is_constructor.into()],
        ) {
            rv.set(value);
        }
    }
}

// ─── Helpers used by generated code ──────────────────────────────────────────

/// A non-constructor function for an operation or accessor.
/// A non-constructible function for a member, named and sized like the
/// built-ins.
pub(super) fn function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: v8::FunctionCallback,
    name: &str,
    length: i32,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let function = v8::FunctionTemplate::builder_raw(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    function.set_class_name(v8_str(scope, name));
    function.remove_prototype();
    function
}

fn accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
    name: &str,
    length: i32,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let function = v8::FunctionTemplate::builder(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    function.set_class_name(v8_str(scope, name));
    function.remove_prototype();
    function
}

/// Constants live on both the interface object and its prototype.
fn define_constant(
    scope: &mut v8::PinScope<'_, '_>,
    template: v8::Local<v8::FunctionTemplate>,
    proto: v8::Local<v8::ObjectTemplate>,
    name: &str,
    value: v8::Local<v8::Data>,
) {
    let attributes = || v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE;
    template.set_with_attr(v8_str(scope, name).into(), value, attributes());
    proto.set_with_attr(v8_str(scope, name).into(), value, attributes());
}

/// Whether the generated interface `name` is `target` or inherits from it.
pub(super) fn implements(mut name: &str, target: &str) -> bool {
    loop {
        if name == target {
            return true;
        }
        match parent_interface(name) {
            Some(parent) => name = parent,
            None => return false,
        }
    }
}

/// The node behind `value`, if it is a wrapper implementing `interface`.
fn unwrap_node(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    value: v8::Local<v8::Value>,
    interface: &str,
) -> Option<NodePtr> {
    node_from_js(scope, value, registry).filter(|node| implements(interface_for(node), interface))
}

/// `value` as an `Attr` argument.
pub(super) fn attr_argument(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    value: v8::Local<v8::Value>,
) -> Fallible<NodePtr> {
    conv::interface(scope, registry, value, "Attr")
}

pub(super) fn unwrap_this(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    this: v8::Local<v8::Object>,
    interface: &str,
) -> Fallible<NodePtr> {
    unwrap_node(scope, registry, this.into(), interface)
        .ok_or_else(|| Error::Type("Illegal invocation".into()))
}

pub(super) fn check_arity(
    args: &v8::FunctionCallbackArguments,
    required: i32,
    context: &str,
) -> Fallible<()> {
    if args.length() >= required {
        return Ok(());
    }
    let plural = if required == 1 { "" } else { "s" };
    Err(Error::Type(format!(
        "{context}: {required} argument{plural} required, but only {} present.",
        args.length()
    )))
}
