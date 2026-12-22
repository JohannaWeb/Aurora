//! Window's indexed access to its child browsing contexts, and named access
//! to those and to elements.
use std::rc::Rc;

use crate::dom::{Node, NodePtr};

use super::super::bindings::ToJs;
use super::super::collections::{Collection, View};
use super::{NodeRegistry, frames::Frame, v8_str};

pub(super) fn new_context<'s>(scope: &mut v8::PinScope<'s, '_, ()>) -> v8::Local<'s, v8::Context> {
    let template = global_template(scope);
    v8::Context::new(
        scope,
        v8::ContextOptions {
            global_template: Some(template),
            ..Default::default()
        },
    )
}

pub(super) fn global_template<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
) -> v8::Local<'s, v8::ObjectTemplate> {
    let template = v8::ObjectTemplate::new(scope);
    template.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new()
            .getter(indexed_get)
            .query(indexed_query)
            .enumerator(indexed_keys),
    );
    template
}

/// The named properties object, which `Window.prototype` inherits from.
/// <https://webidl.spec.whatwg.org/#named-properties-object>
pub(in crate::js_v8) fn named_properties<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> v8::Local<'s, v8::Object> {
    let template = v8::ObjectTemplate::new(scope);
    // Non-masking: a name never hides what the window has or inherits.
    template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_get)
            .setter(named_set)
            .definer(named_define)
            .flags(
                v8::PropertyHandlerFlags::NON_MASKING
                    | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
            ),
    );
    template.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new()
            .getter(numbered_get)
            .flags(v8::PropertyHandlerFlags::NON_MASKING),
    );
    template
        .new_instance(scope)
        .expect("a template without a constructor makes an object")
}

pub(super) fn install_length(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let key = v8_str(scope, "length");
    let getter = v8::Function::builder(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("Window.length getter");
    getter.set_name(v8_str(scope, "get length"));
    let setter = v8::Function::builder(super::super::window_members::replace)
        .data(key.into())
        .length(1)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("Window.length setter");
    setter.set_name(v8_str(scope, "set length"));
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), setter.into());
    descriptor.set_enumerable(true);
    descriptor.set_configurable(true);
    global.define_property(scope, key.into(), &descriptor);
}

/// The target name (`window.name`) of a frame about to be created for
/// `element`: navigating keeps it, a new frame takes the element's `name`.
pub(super) fn initial_name(element: &NodePtr, previous: Option<&Frame>) -> Option<String> {
    match (previous, &*element.borrow()) {
        (Some(previous), _) => previous.registry.target_name.borrow().clone(),
        (None, Node::Element(el)) => Some(el.attributes.get("name").cloned().unwrap_or_default()),
        (None, _) => None,
    }
}

impl Frame {
    /// The frame's element changed or lost its `name` attribute.
    pub(in crate::js_v8) fn renamed(&self, name: Option<&str>) {
        if let Some(target_name) = &mut *self.registry.target_name.borrow_mut() {
            *target_name = name.unwrap_or_default().to_string();
        }
    }
}

fn owner(scope: &v8::PinScope<'_, '_>, window: v8::Local<v8::Object>) -> Option<Rc<NodeRegistry>> {
    window.get_creation_context(scope)?.get_slot()
}

/// Window enumeration follows the document tree. A shadow tree's children
/// have browsing contexts but are outside the document tree.
fn ordered_frames(registry: &NodeRegistry) -> Vec<(NodePtr, Rc<Frame>)> {
    let frames = registry.frames.borrow();
    let mut result = Vec::new();
    if frames.is_empty() {
        return result;
    }
    let mut nodes: Vec<_> = registry.document.borrow().iter().cloned().collect();
    while let Some(node) = nodes.pop() {
        let borrowed = node.borrow();
        match &*borrowed {
            Node::Element(el) => {
                if el.tag_name == "iframe"
                    && let Some(frame) = registry.node_id(&node).and_then(|id| frames.get(&id))
                {
                    result.push((node.clone(), frame.clone()));
                }
                nodes.extend(el.children.iter().rev().cloned());
            }
            Node::Document { children, .. } => nodes.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
    result
}

fn length(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(registry) = owner(scope, args.this()) {
        retval.set_uint32(ordered_frames(&registry).len() as u32);
    }
}

fn indexed_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(frame) = owner(scope, args.holder())
        .and_then(|registry| ordered_frames(&registry).into_iter().nth(index as usize))
        .map(|(_, frame)| frame)
    else {
        return v8::Intercepted::kNo;
    };
    retval.set(v8::Local::new(scope, &frame.context).global(scope).into());
    v8::Intercepted::kYes
}

fn indexed_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if !owner(scope, args.holder())
        .is_some_and(|registry| (index as usize) < ordered_frames(&registry).len())
    {
        return v8::Intercepted::kNo;
    }
    retval.set(v8::Integer::new(
        scope,
        (v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM).as_u32() as i32,
    ));
    v8::Intercepted::kYes
}

fn indexed_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(registry) = owner(scope, args.holder()) else {
        return;
    };
    let count = ordered_frames(&registry).len() as u32;
    let keys = v8::Array::new(scope, count as i32);
    for index in 0..count {
        let value = v8::Integer::new_from_unsigned(scope, index);
        keys.set_index(scope, index, value.into());
    }
    retval.set(keys);
}

fn named_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let name = name.to_rust_string_lossy(scope);
    get_named(scope, &name, args.holder(), retval)
}

/// A number past the child browsing contexts is a name like any other.
fn numbered_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    get_named(scope, &index.to_string(), args.holder(), retval)
}

fn named_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _: v8::Local<'s, v8::Name>,
    _: v8::Local<'s, v8::Value>,
    _: v8::PropertyCallbackArguments<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    refuse(scope)
}

fn named_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _: v8::Local<'s, v8::Name>,
    _: &v8::PropertyDescriptor,
    _: v8::PropertyCallbackArguments<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    refuse(scope)
}

/// Script can't add properties to the named properties object.
fn refuse(scope: &mut v8::PinScope<'_, '_>) -> v8::Intercepted {
    super::type_error(scope, "Named properties object cannot be changed");
    v8::Intercepted::kYes
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#named-access-on-the-window-object>
fn get_named(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    holder: v8::Local<v8::Object>,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(registry) = owner(scope, holder).filter(|_| !name.is_empty()) else {
        return v8::Intercepted::kNo;
    };
    for (_, frame) in ordered_frames(&registry) {
        if frame.registry.target_name.borrow().as_deref() == Some(name) {
            retval.set(v8::Local::new(scope, &frame.context).global(scope).into());
            return v8::Intercepted::kYes;
        }
    }
    // Scripts look for globals that don't exist all the time.
    if !crate::dom::may_be_named(name) {
        return v8::Intercepted::kNo;
    }
    let Some(document) = registry.document.borrow().clone() else {
        return v8::Intercepted::kNo;
    };
    let mut elements = named_elements(&document, name);
    let value = match elements.len() {
        0 => return v8::Intercepted::kNo,
        1 => elements.remove(0).to_js(scope, &registry),
        _ => Collection::named(View::OnWindow, &document, name.into()).to_js(scope, &registry),
    };
    retval.set(value);
    v8::Intercepted::kYes
}

/// The document's elements with that `id`, and those of the kinds that may be
/// found by their `name`.
pub(in crate::js_v8) fn named_elements(document: &NodePtr, name: &str) -> Vec<NodePtr> {
    let mut found = Vec::new();
    let mut nodes = vec![document.clone()];
    while let Some(node) = nodes.pop() {
        match &*node.borrow() {
            Node::Element(el) => {
                let has = |attribute| el.attributes.get(attribute).is_some_and(|v| v == name);
                let by_name = matches!(el.tag_name.as_str(), "embed" | "form" | "img" | "object");
                if has("id") || by_name && has("name") {
                    found.push(node.clone());
                }
                nodes.extend(el.children.iter().rev().cloned());
            }
            Node::Document { children, .. } => nodes.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
    found
}
