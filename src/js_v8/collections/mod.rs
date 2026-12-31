//! `NodeList`, `HTMLCollection` and `NamedNodeMap`.
//! <https://dom.spec.whatwg.org/#old-style-collections>
//!
//! A collection's object holds what it shows and of which node. The nodes
//! themselves are an array it keeps until the document changes.

mod handlers;
mod interface;

use std::rc::Rc;

use super::bindings::ToJs;
use super::dom_impl::collected;
use super::node_create::{NodeData, v8_str};
use super::registry::NodeRegistry;
use super::templates::{self, TemplateKind};
use crate::dom::{AttributeExt, NodePtr, version};

pub(super) use interface::install;

/// What a collection shows of its root.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(super) enum View {
    /// Nodes that never change, as from `querySelectorAll()`.
    Fixed,
    ChildNodes,
    ByName,
    Children,
    ByTag,
    ByClass,
    Anchors,
    Applets,
    Embeds,
    Forms,
    /// What `form.elements` has.
    FormControls,
    Images,
    Links,
    Scripts,
    /// What `window[name]` finds when that is more than one element.
    OnWindow,
    /// The same for `document.all[name]`.
    OnAll,
    /// The attribute nodes of an element.
    Attributes,
}

impl View {
    const ALL: [View; 17] = [
        View::Fixed,
        View::ChildNodes,
        View::ByName,
        View::Children,
        View::ByTag,
        View::ByClass,
        View::Anchors,
        View::Applets,
        View::Embeds,
        View::Forms,
        View::FormControls,
        View::Images,
        View::Links,
        View::Scripts,
        View::OnWindow,
        View::OnAll,
        View::Attributes,
    ];

    fn template(self) -> TemplateKind {
        match self {
            View::Fixed | View::ChildNodes | View::ByName => TemplateKind::NodeList,
            View::Attributes => TemplateKind::NamedNodeMap,
            _ => TemplateKind::HtmlCollection,
        }
    }

    /// Which changes give the collection other nodes.
    fn version(self) -> u64 {
        version(!matches!(
            self,
            View::ChildNodes | View::Children | View::ByTag
        ))
    }

    fn nodes(self, registry: &Rc<NodeRegistry>, root: &NodePtr, name: &str) -> Vec<NodePtr> {
        match self {
            View::Attributes => super::attr_nodes::all_of_element(registry, root),
            View::Fixed => Vec::new(),
            View::ChildNodes => super::node_create::child_nodes_of(root),
            View::ByName => collected::by_name(root, name),
            View::Children => collected::element_children(root).collect(),
            View::ByTag => collected::elements_by_tag_name(root, name),
            View::ByClass => collected::elements_by_class_name(root, name),
            View::Anchors => collected::anchors(root),
            View::Applets => Vec::new(),
            View::Embeds => collected::html_elements(root, |tag, _| tag == "embed"),
            View::Forms => collected::html_elements(root, |tag, _| tag == "form"),
            View::FormControls => collected::listed_elements(root),
            View::Images => collected::html_elements(root, |tag, _| tag == "img"),
            View::Links => collected::links(root),
            View::Scripts => collected::html_elements(root, |tag, _| tag == "script"),
            View::OnWindow => super::runtime::frame_properties::named_elements(root, name),
            View::OnAll => super::html_all_collection::named_matches(root, name),
        }
    }
}

/// A collection on its way to script.
pub(super) struct Collection {
    view: View,
    root: NodePtr,
    name: String,
    fixed: Vec<NodePtr>,
}

impl Collection {
    pub(super) fn live(view: View, root: &NodePtr) -> Self {
        Self::named(view, root, String::new())
    }

    /// A live collection that also depends on a name the page gave.
    pub(super) fn named(view: View, root: &NodePtr, name: String) -> Self {
        Self {
            view,
            root: root.clone(),
            name,
            fixed: Vec::new(),
        }
    }

    pub(super) fn fixed(root: &NodePtr, nodes: Vec<NodePtr>) -> Self {
        Self {
            fixed: nodes,
            ..Self::live(View::Fixed, root)
        }
    }
}

/// Live collections by root, view and name, while script holds them: asking
/// again gives the same object.
pub(super) type Live = std::collections::HashMap<(u32, View, Box<str>), v8::Weak<v8::Object>>;

// Internal fields after the two that every native object has.
const VIEW: usize = 2;
const ROOT: usize = 3;
const NAME: usize = 4;
const NODES: usize = 5;
const VERSION: usize = 6;
const FIELD_COUNT: usize = 7;

impl ToJs for Collection {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        registry: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        let root = self.root.clone().to_js(scope, registry);
        let id = registry.register(self.root);
        let key = (id, self.view, self.name.into_boxed_str());
        if self.view != View::Fixed
            && let Some(known) = registry.collections.borrow().get(&key)
            && let Some(known) = known.to_local(scope)
        {
            return known.into();
        }
        let template = templates::stored(scope, registry, self.view.template());
        let object = templates::instantiate_collection(scope, template, id);
        let view = v8::Integer::new(scope, self.view as i32);
        object.set_internal_field(VIEW, view.into());
        object.set_internal_field(ROOT, root.into());
        let name = v8_str(scope, &key.2);
        object.set_internal_field(NAME, name.into());
        let nodes = array(scope, registry, self.fixed);
        object.set_internal_field(NODES, nodes.into());
        let version = v8::Number::new(scope, -1.0);
        object.set_internal_field(VERSION, version.into());
        if self.view != View::Fixed {
            let mut live = registry.collections.borrow_mut();
            // Forget the collected ones before the table grows.
            if live.len() == live.capacity() {
                live.retain(|_, object| !object.is_empty());
            }
            live.insert(key, v8::Weak::new(scope, object));
        }
        object.into()
    }
}

fn array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &Rc<NodeRegistry>,
    nodes: Vec<NodePtr>,
) -> v8::Local<'s, v8::Array> {
    let nodes: Vec<_> = nodes
        .into_iter()
        .map(|node| node.to_js(scope, registry))
        .collect();
    v8::Array::new_with_elements(scope, &nodes)
}

/// The current nodes of the collection `object`, or `None` if it is none.
fn nodes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
) -> Option<v8::Local<'s, v8::Array>> {
    let id = templates::collection_root(scope, object, FIELD_COUNT)?;
    let field = |scope: &mut v8::PinScope<'s, '_>, index| -> Option<v8::Local<'s, v8::Value>> {
        object.get_internal_field(scope, index)?.try_into().ok()
    };
    let view = View::ALL[field(scope, VIEW)?.uint32_value(scope)? as usize];
    let known: v8::Local<v8::Array> = field(scope, NODES)?.try_into().ok()?;
    if view == View::Fixed {
        return Some(known);
    }
    // The window whose collection this is may not be the one asking.
    let context = object.get_creation_context(scope)?;
    let registry = context.get_slot::<NodeRegistry>()?;
    let root = registry.lookup(id)?;
    let name = field(scope, NAME)?.to_rust_string_lossy(scope);
    let version = view.version() as f64;
    if field(scope, VERSION)?.number_value(scope)? == version {
        #[cfg(debug_assertions)]
        check(
            scope,
            &registry,
            known,
            &view.nodes(&registry, &root, &name),
        );
        return Some(known);
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let nodes = array(scope, &registry, view.nodes(&registry, &root, &name));
    object.set_internal_field(NODES, nodes.into());
    // Asked again: wrapping a `<template>` links its contents to it.
    let version = v8::Number::new(scope, view.version() as f64);
    object.set_internal_field(VERSION, version.into());
    Some(nodes)
}

/// The view that the collection `object` has.
fn view_of(scope: &v8::PinScope<'_, '_>, object: v8::Local<v8::Object>) -> Option<View> {
    templates::collection_root(scope, object, FIELD_COUNT)?;
    let view: v8::Local<v8::Value> = object.get_internal_field(scope, VIEW)?.try_into().ok()?;
    View::ALL.get(view.uint32_value(scope)? as usize).copied()
}

/// The element whose attributes `object`, of the current window, shows.
pub(super) fn attributes_element(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
) -> Option<NodeData> {
    let id = templates::collection_root(scope, object, FIELD_COUNT)?;
    if view_of(scope, object)? != View::Attributes
        || object.get_creation_context(scope)? != scope.get_current_context()
    {
        return None;
    }
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let node = registry.lookup(id)?;
    let document = registry.document.borrow().clone()?;
    Some(NodeData {
        node,
        registry,
        document,
    })
}

/// The names a collection's nodes can be found by: an attribute's own, or an
/// element's `id`, and its `name` if it is an HTML element.
fn names(node: &NodePtr) -> Vec<String> {
    if let Some(attribute) = node.attr() {
        let name = attribute.qualified_name().into_owned();
        // Of an HTML element, only names in lowercase count.
        let hidden = name.bytes().any(|byte| byte.is_ascii_uppercase())
            && node.attr_element().is_some_and(|element| element.is_html());
        return if hidden { Vec::new() } else { vec![name] };
    }
    let name = node.attribute("name").filter(|_| node.is_html());
    let mut names: Vec<_> = node.attribute("id").into_iter().chain(name).collect();
    names.dedup();
    names.retain(|name| !name.is_empty());
    names
}

/// Tests notice when a change of the document wasn't counted.
#[cfg(debug_assertions)]
fn check(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    known: v8::Local<v8::Array>,
    nodes: &[NodePtr],
) {
    let mut same = known.length() as usize == nodes.len();
    for (index, node) in nodes.iter().enumerate() {
        let wrapper = registry
            .node_id(node)
            .and_then(|id| registry.lookup_js_wrapper(scope, id));
        same &= wrapper
            .is_some_and(|wrapper| known.get_index(scope, index as u32) == Some(wrapper.into()));
    }
    assert!(same, "a collection missed a change of the document");
}
