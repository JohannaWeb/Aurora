//! Object templates shared by every native object of a kind.
//!
//! Each kind's template is built once per runtime and cached in the registry.
//! Callbacks carry no raw pointers; they read a tagged integer ID from the
//! receiver's internal fields and resolve it against the current V8 context's
//! [`NodeRegistry`] slot. Type and lifetime safety are therefore checked by
//! Rust with zero `unsafe` casts or leaked heap allocations.

use super::node_create::NodeData;
use super::registry::NodeRegistry;
use super::style_class::computed_style::ComputedStyleData;
use super::style_class::style::StyleData;

/// Which shared template an object is instantiated from.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum TemplateKind {
    Element,
    Style,
    ComputedStyle,
    ClassList,
    SandboxList,
    NamedNodeMap,
    ElementInternals,
    Dataset,
    NodeList,
    HtmlCollection,
}

/// What the ID in an object's internal fields refers to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NativeTag {
    /// A node wrapper, `classList`, or `ElementInternals` backed by a
    /// `NodeRegistry` node ID.
    Node = 1,
    /// An element's inline `.style` declaration backed by a node ID.
    Style = 2,
    /// A `getComputedStyle(el, pseudo)` declaration backed by a target ID.
    ComputedStyle = 3,
    /// A `NodeList`, `HTMLCollection` or `NamedNodeMap` backed by its root's
    /// node ID.
    Collection = 4,
}

const ID_FIELD: usize = 0;
const TAG_FIELD: usize = 1;
const FIELD_COUNT: usize = 2;

/// The cached template for `kind`, built by `build` on first use.
pub(super) fn cached<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &NodeRegistry,
    kind: TemplateKind,
    build: impl FnOnce(&mut v8::PinScope<'s, '_>, v8::Local<'s, v8::ObjectTemplate>),
) -> v8::Local<'s, v8::ObjectTemplate> {
    if let Some(global) = registry.templates.borrow().get(&kind) {
        return v8::Local::new(scope, global);
    }
    let template = v8::ObjectTemplate::new(scope);
    template.set_internal_field_count(FIELD_COUNT);
    build(scope, template);
    registry
        .templates
        .borrow_mut()
        .insert(kind, v8::Global::new(scope, template));
    template
}

/// Keeps `template`, which has the fields for an ID, as the one for `kind`.
pub(super) fn store(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    kind: TemplateKind,
    template: v8::Local<v8::ObjectTemplate>,
) {
    let template = v8::Global::new(scope, template);
    registry.templates.borrow_mut().insert(kind, template);
}

/// The template that was kept for `kind`.
pub(super) fn stored<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &NodeRegistry,
    kind: TemplateKind,
) -> v8::Local<'s, v8::ObjectTemplate> {
    v8::Local::new(scope, &registry.templates.borrow()[&kind])
}

fn instantiate_id<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    tag: NativeTag,
    id: u32,
) -> v8::Local<'s, v8::Object> {
    let obj = template
        .new_instance(scope)
        .expect("object template instantiation failed");
    let id_val = v8::Integer::new_from_unsigned(scope, id);
    obj.set_internal_field(ID_FIELD, id_val.into());
    let tag_val = v8::Integer::new(scope, tag as i32);
    obj.set_internal_field(TAG_FIELD, tag_val.into());
    obj
}

fn tagged_id(
    scope: &v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
    expected_tag: NativeTag,
) -> Option<u32> {
    if obj.internal_field_count() < FIELD_COUNT
        || obj.get_creation_context(scope)? != scope.get_current_context()
    {
        return None;
    }
    let stored: v8::Local<v8::Value> = obj.get_internal_field(scope, TAG_FIELD)?.try_into().ok()?;
    if !stored.is_int32() || stored.int32_value(scope)? != expected_tag as i32 {
        return None;
    }
    let id_val: v8::Local<v8::Value> = obj.get_internal_field(scope, ID_FIELD)?.try_into().ok()?;
    id_val.uint32_value(scope)
}

pub(super) fn throw_illegal_invocation(scope: &mut v8::PinScope<'_, '_>) {
    let message = v8::String::new(scope, "Illegal invocation").expect("string allocation");
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

/// Instantiate a DOM node wrapper (or node-backed view such as `classList`,
/// `attributes`, or `ElementInternals`) bound to `node_id`.
pub(super) fn instantiate_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    node_id: u32,
) -> v8::Local<'s, v8::Object> {
    instantiate_id(scope, template, NativeTag::Node, node_id)
}

/// Instantiate a collection of the node `root_id`.
pub(super) fn instantiate_collection<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    root_id: u32,
) -> v8::Local<'s, v8::Object> {
    instantiate_id(scope, template, NativeTag::Collection, root_id)
}

/// The node ID of the root of `obj`, if that is a collection, of any window.
pub(super) fn collection_root(
    scope: &v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
    field_count: usize,
) -> Option<u32> {
    if obj.internal_field_count() != field_count {
        return None;
    }
    let field = |index| -> Option<v8::Local<v8::Value>> {
        obj.get_internal_field(scope, index)?.try_into().ok()
    };
    if field(TAG_FIELD)?.int32_value(scope)? != NativeTag::Collection as i32 {
        return None;
    }
    field(ID_FIELD)?.uint32_value(scope)
}

/// Instantiate an inline `CSSStyleDeclaration` bound to `node_id`.
pub(super) fn instantiate_style<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    node_id: u32,
) -> v8::Local<'s, v8::Object> {
    instantiate_id(scope, template, NativeTag::Style, node_id)
}

/// Instantiate a computed `CSSStyleDeclaration` bound to `target_id`.
pub(super) fn instantiate_computed_style<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    target_id: u32,
) -> v8::Local<'s, v8::Object> {
    instantiate_id(scope, template, NativeTag::ComputedStyle, target_id)
}

/// Extract the internal node ID from a node wrapper without inspecting JS
/// properties.
pub(super) fn node_id(scope: &v8::PinScope<'_, '_>, obj: v8::Local<v8::Object>) -> Option<u32> {
    tagged_id(scope, obj, NativeTag::Node)
}

/// Resolve a checked `NodeData` handle from `obj` against the current context's
/// `NodeRegistry`.
pub(super) fn node_handle(
    scope: &v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<NodeData> {
    let id = tagged_id(scope, obj, NativeTag::Node)?;
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let node = registry.lookup(id)?;
    let document = registry.document.borrow().clone()?;
    Some(NodeData {
        node,
        registry,
        document,
    })
}

/// Resolve a `NodeData` receiver, throwing `TypeError: Illegal invocation` if
/// `obj` is not a native node wrapper.
pub(super) fn node_receiver(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<NodeData> {
    let found = node_handle(scope, obj);
    if found.is_none() {
        throw_illegal_invocation(scope);
    }
    found
}

/// Resolve a `StyleData` receiver, throwing `TypeError: Illegal invocation` if
/// `obj` is not an inline `style` object.
/// Resolve the element behind an inline style object without throwing, for
/// interceptors that must fall through on anything else.
pub(super) fn style_handle(
    scope: &v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<StyleData> {
    let id = tagged_id(scope, obj, NativeTag::Style)?;
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let node = registry.lookup(id)?;
    Some(StyleData { node, registry })
}

pub(super) fn style_receiver(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<StyleData> {
    let found = style_handle(scope, obj);
    if found.is_none() {
        throw_illegal_invocation(scope);
    }
    found
}

/// Resolve a checked `ComputedStyleData` handle without throwing.
pub(super) fn computed_style_handle(
    scope: &v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<ComputedStyleData> {
    let id = tagged_id(scope, obj, NativeTag::ComputedStyle)?;
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let target = registry.lookup_computed_style_target(id)?;
    Some(ComputedStyleData { target, registry })
}

/// Resolve a `ComputedStyleData` receiver, throwing `TypeError: Illegal
/// invocation` if `obj` is not a computed style object.
pub(super) fn computed_style_receiver(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<ComputedStyleData> {
    let found = computed_style_handle(scope, obj);
    if found.is_none() {
        throw_illegal_invocation(scope);
    }
    found
}
