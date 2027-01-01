//! What there is to ask about a node.

use std::rc::Rc;

use blitz_dom::{NodeData, NodeId, ShadowRootMode};
use markup5ever::{LocalName, QualName, local_name, ns};

use super::node::Place;
use super::store::Store;
use super::{Attribute, AttributeList, DoctypeData, DocumentMode, NodePtr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeKind {
    Document,
    /// Shadow roots and the contents of templates are fragments too.
    Fragment,
    Element,
    Text,
    Comment,
    Doctype,
    Attr,
}

/// HTML and SVG share a few elements.
fn is_html_or_svg(name: &QualName) -> bool {
    name.ns == ns!(html) || name.ns == ns!(svg)
}

/// The shadow root of an element, unless the browser made it for itself.
fn script_shadow_root(node: &blitz_dom::Node) -> Option<NodeId> {
    let id = node.shadow_root_id()?;
    let root = node.tree().get(id)?.shadow_root_data()?;
    (root.mode != ShadowRootMode::UserAgent).then_some(id)
}

impl NodePtr {
    pub(crate) fn kind(&self) -> NodeKind {
        let kind = |node: &blitz_dom::Node| match &node.data {
            NodeData::Document(_) => NodeKind::Document,
            NodeData::Fragment | NodeData::ShadowRoot(_) => NodeKind::Fragment,
            NodeData::Element(_) | NodeData::AnonymousBlock(_) => NodeKind::Element,
            NodeData::Text(_) => NodeKind::Text,
            NodeData::Comment { .. } => NodeKind::Comment,
            NodeData::Doctype(_) => NodeKind::Doctype,
        };
        self.read(kind).unwrap_or(NodeKind::Attr)
    }

    /// Another node of this page, as this one refers to it.
    fn linked(&self, link: impl FnOnce(&blitz_dom::Node) -> Option<NodeId>) -> Option<Self> {
        let id = self.read(link)??;
        let Place { store, .. } = self.place()?;
        let is_alive = store.document.borrow().get_node(id).is_some();
        is_alive.then(|| store.handle(id))
    }

    pub(crate) fn is_document(&self) -> bool {
        self.kind() == NodeKind::Document
    }

    pub(crate) fn is_fragment(&self) -> bool {
        self.kind() == NodeKind::Fragment
    }

    pub(crate) fn is_element(&self) -> bool {
        self.kind() == NodeKind::Element
    }

    /// `None` for nodes that are not documents.
    pub(crate) fn document_mode(&self) -> Option<DocumentMode> {
        let place = self.place().filter(|_| self.is_document())?;
        Some(place.store.mode(place.id))
    }

    /// The parent, or for a shadow root and the contents of a template, the
    /// element that has them.
    pub(crate) fn parent(&self) -> Option<Self> {
        self.linked(|node| node.parent)
    }

    /// Nodes that cannot have children have none.
    pub(crate) fn children(&self) -> Vec<Self> {
        let Some(Place { store, .. }) = self.place() else {
            return Vec::new();
        };
        let children = self.read(|node| node.children.clone());
        store.handles(&children.unwrap_or_default())
    }

    pub(crate) fn child_count(&self) -> usize {
        self.read(|node| node.children.len()).unwrap_or(0)
    }

    pub(crate) fn child(&self, index: usize) -> Option<Self> {
        self.linked(|node| node.children.get(index).copied())
    }

    /// Where this is among the children of its parent. Shadow roots and the
    /// contents of templates are not among them.
    pub(crate) fn index(&self) -> Option<usize> {
        let Place { store, id } = self.place()?;
        let document = store.document.borrow();
        let siblings = &document.get_node(document.get_node(id)?.parent?)?.children;
        // Whoever walks a list asks for one child after the other
        let last = store.last_index.get();
        let mut near = [last + 1, last, last.saturating_sub(1)].into_iter();
        let index = near
            .find(|index| siblings.get(*index) == Some(&id))
            .or_else(|| siblings.iter().position(|it| *it == id))?;
        store.last_index.set(index);
        Some(index)
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn name(&self) -> Option<QualName> {
        self.read_name(QualName::clone)
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn read_name<R>(&self, read: impl FnOnce(&QualName) -> R) -> Option<R> {
        self.read(|node| node.element_data().map(|element| read(&element.name)))?
    }

    /// The local name of an HTML element. Elements of other namespaces have
    /// none, because what HTML says about a name is not about theirs.
    pub(crate) fn html_name(&self) -> Option<LocalName> {
        self.read_name(|name| (name.ns == ns!(html)).then(|| name.local.clone()))?
    }

    pub(crate) fn is_html(&self) -> bool {
        self.read_name(|name| name.ns == ns!(html)) == Some(true)
    }

    /// Whether this is the HTML element `name`.
    pub(crate) fn is_tag(&self, name: &str) -> bool {
        self.read_name(|it| it.ns == ns!(html) && &*it.local == name) == Some(true)
    }

    /// Whether this is a `<script>`, which SVG has too.
    pub(crate) fn is_script(&self) -> bool {
        let is_script =
            |name: &QualName| name.local == local_name!("script") && is_html_or_svg(name);
        self.read_name(is_script) == Some(true)
    }

    /// Whether this is a hyperlink with somewhere to go: an `<a>`, which SVG
    /// has too, or an `<area>`.
    pub(crate) fn is_link(&self) -> bool {
        let is_anchor = |name: &QualName| name.local == local_name!("a") && is_html_or_svg(name);
        (self.read_name(is_anchor) == Some(true) || self.is_tag("area"))
            && self.has_attribute("href")
    }

    /// The value of the attribute `name`, one without a namespace.
    pub(crate) fn attribute(&self, name: &str) -> Option<String> {
        self.read_attributes(|attributes| attributes.value_of(name).cloned())?
    }

    pub(crate) fn has_attribute(&self, name: &str) -> bool {
        self.read_attributes(|attributes| attributes.value_of(name).is_some()) == Some(true)
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn read_attributes<R>(&self, read: impl FnOnce(&[Attribute]) -> R) -> Option<R> {
        self.read(|node| node.element_data().map(|element| read(&element.attrs)))?
    }

    /// The data of a text node.
    pub(crate) fn text(&self) -> Option<String> {
        self.read(|node| match &node.data {
            NodeData::Text(text) => Some(text.content.clone()),
            _ => None,
        })?
    }

    /// Reads the data of a text node or a comment.
    pub(crate) fn read_data<R>(&self, read: impl FnOnce(&str) -> R) -> Option<R> {
        self.read(|node| match &node.data {
            NodeData::Text(text) => Some(read(&text.content)),
            NodeData::Comment { contents } => Some(read(contents)),
            _ => None,
        })?
    }

    /// `None` for nodes that are not doctypes.
    pub(crate) fn doctype(&self) -> Option<DoctypeData> {
        self.read(|node| match &node.data {
            NodeData::Doctype(doctype) => Some((**doctype).clone()),
            _ => None,
        })?
    }

    /// The attribute an `Attr` node stands for, with its current value.
    pub(crate) fn attr(&self) -> Option<Attribute> {
        self.attr_node().map(|attr| attr.borrow().attribute())
    }

    /// The element that has the attribute of an `Attr` node.
    pub(crate) fn attr_element(&self) -> Option<Self> {
        self.attr_node()?.borrow().element()
    }

    /// The contents of a `<template>`, unless nothing has asked for those of a
    /// script-created one yet.
    pub(crate) fn template_contents(&self) -> Option<Self> {
        self.linked(|node| node.element_data()?.template_contents)
    }

    pub(crate) fn is_custom_element_defined(&self) -> bool {
        let is_defined = |node: &blitz_dom::Node| node.element_data().map(|it| it.is_defined());
        self.read(is_defined).flatten() == Some(true)
    }

    /// What the browser itself shows in an element, such as the label of a
    /// button, is in one too, but not for script.
    pub(crate) fn shadow_root(&self) -> Option<Self> {
        self.linked(script_shadow_root)
    }

    /// This node and everything below it, in tree order.
    pub(crate) fn subtree(&self) -> Subtree {
        let place = self.place();
        Subtree {
            attr: place.is_none().then(|| self.clone()),
            stack: place.iter().map(|place| place.id).collect(),
            store: place.map(|place| place.store),
            with_shadow_trees: false,
        }
    }

    /// The same with shadow trees, each before the children of its host:
    /// <https://dom.spec.whatwg.org/#concept-shadow-including-tree-order>.
    pub(crate) fn subtree_with_shadow_trees(&self) -> Subtree {
        Subtree {
            with_shadow_trees: true,
            ..self.subtree()
        }
    }

    /// The text nodes in here, this one included, put together.
    pub(crate) fn subtree_text(&self) -> String {
        let mut text = String::new();
        self.subtree().find_node(|node| {
            if let NodeData::Text(data) = &node.data {
                text.push_str(&data.content);
            }
            false
        });
        text
    }
}

/// Walks with a stack of its own, so that a deep tree is no problem.
pub(crate) struct Subtree {
    /// An attribute, which has nothing below it.
    attr: Option<NodePtr>,
    store: Option<Rc<Store>>,
    stack: Vec<NodeId>,
    with_shadow_trees: bool,
}

impl Subtree {
    /// Goes on to the next node that `matches`. Faster than asking each
    /// [`NodePtr`], and the page can't be changed in the meantime.
    fn find_node(&mut self, mut matches: impl FnMut(&blitz_dom::Node) -> bool) -> Option<NodePtr> {
        let store = self.store.as_ref()?;
        let document = store.document.borrow();
        while let Some(id) = self.stack.pop() {
            let Some(node) = document.get_node(id) else {
                continue;
            };
            self.stack.extend(node.children.iter().rev());
            if self.with_shadow_trees {
                self.stack.extend(script_shadow_root(node));
            }
            if matches(node) {
                return Some(store.handle(id));
            }
        }
        None
    }

    /// The elements whose name and attributes match.
    pub(crate) fn elements(
        mut self,
        matches: impl Fn(&QualName, &[Attribute]) -> bool,
    ) -> impl Iterator<Item = NodePtr> {
        std::iter::from_fn(move || {
            self.find_node(|node| {
                let element = node.element_data();
                element.is_some_and(|it| matches(&it.name, &it.attrs))
            })
        })
    }
}

impl Iterator for Subtree {
    type Item = NodePtr;

    fn next(&mut self) -> Option<NodePtr> {
        self.attr.take().or_else(|| self.find_node(|_| true))
    }
}
