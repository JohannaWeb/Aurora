//! What there is to ask about a node.

use markup5ever::{LocalName, QualName, local_name, ns};

use super::{Attribute, AttributeList, DoctypeData, DocumentMode, Node, NodePtr};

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

impl NodePtr {
    pub(crate) fn kind(&self) -> NodeKind {
        match &*self.borrow() {
            Node::Document { .. } => NodeKind::Document,
            Node::Fragment(_) => NodeKind::Fragment,
            Node::Element(_) => NodeKind::Element,
            Node::Text(_) => NodeKind::Text,
            Node::Comment(_) => NodeKind::Comment,
            Node::Doctype(_) => NodeKind::Doctype,
            Node::Attr(_) => NodeKind::Attr,
        }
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
        match &*self.borrow() {
            Node::Document { mode, .. } => Some(*mode),
            _ => None,
        }
    }

    /// The parent, or for a shadow root and the contents of a template, the
    /// element that has them.
    pub(crate) fn parent(&self) -> Option<Self> {
        super::parent_ptr(self)
    }

    pub(crate) fn children(&self) -> Vec<Self> {
        self.read_children(<[Self]>::to_vec)
    }

    /// Nodes that cannot have children have none.
    pub(crate) fn read_children<R>(&self, read: impl FnOnce(&[Self]) -> R) -> R {
        match &*self.borrow() {
            Node::Element(el) => read(&el.children),
            Node::Fragment(fragment) => read(&fragment.children),
            Node::Document { children, .. } => read(children),
            _ => read(&[]),
        }
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn name(&self) -> Option<QualName> {
        self.read_name(QualName::clone)
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn read_name<R>(&self, read: impl FnOnce(&QualName) -> R) -> Option<R> {
        match &*self.borrow() {
            Node::Element(el) => Some(read(&el.name)),
            _ => None,
        }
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
        match &*self.borrow() {
            Node::Element(el) => Some(read(&el.attributes)),
            _ => None,
        }
    }

    /// The data of a text node.
    pub(crate) fn text(&self) -> Option<String> {
        match &*self.borrow() {
            Node::Text(text) => Some(text.content.clone()),
            _ => None,
        }
    }

    /// Reads the data of a text node or a comment.
    pub(crate) fn read_data<R>(&self, read: impl FnOnce(&str) -> R) -> Option<R> {
        match &*self.borrow() {
            Node::Text(text) | Node::Comment(text) => Some(read(&text.content)),
            _ => None,
        }
    }

    /// `None` for nodes that are not doctypes.
    pub(crate) fn doctype(&self) -> Option<DoctypeData> {
        match &*self.borrow() {
            Node::Doctype(doctype) => Some(doctype.data.clone()),
            _ => None,
        }
    }

    /// The attribute an `Attr` node stands for, with its current value.
    pub(crate) fn attr(&self) -> Option<Attribute> {
        match &*self.borrow() {
            Node::Attr(attr) => Some(attr.attribute()),
            _ => None,
        }
    }

    /// The element that has the attribute of an `Attr` node.
    pub(crate) fn attr_element(&self) -> Option<Self> {
        match &*self.borrow() {
            Node::Attr(attr) => attr.element(),
            _ => None,
        }
    }

    /// The contents of a `<template>`, unless nothing has asked for those of a
    /// script-created one yet.
    pub(crate) fn template_contents(&self) -> Option<Self> {
        match &*self.borrow() {
            Node::Element(el) => el.template_contents.clone(),
            _ => None,
        }
    }

    pub(crate) fn is_custom_element_defined(&self) -> bool {
        matches!(&*self.borrow(), Node::Element(el) if el.custom_element_defined)
    }

    pub(crate) fn shadow_root(&self) -> Option<Self> {
        match &*self.borrow() {
            Node::Element(el) => el.shadow_root.clone(),
            _ => None,
        }
    }

    /// This node and everything below it, in tree order.
    pub(crate) fn subtree(&self) -> Subtree {
        Subtree {
            stack: vec![self.clone()],
            with_shadow_trees: false,
        }
    }

    /// The same with shadow trees, each before the children of its host:
    /// <https://dom.spec.whatwg.org/#concept-shadow-including-tree-order>.
    pub(crate) fn subtree_with_shadow_trees(&self) -> Subtree {
        Subtree {
            stack: vec![self.clone()],
            with_shadow_trees: true,
        }
    }
}

/// Walks with a stack of its own, so that a deep tree is no problem.
pub(crate) struct Subtree {
    stack: Vec<NodePtr>,
    with_shadow_trees: bool,
}

impl Iterator for Subtree {
    type Item = NodePtr;

    fn next(&mut self) -> Option<NodePtr> {
        let node = self.stack.pop()?;
        node.read_children(|children| self.stack.extend(children.iter().rev().cloned()));
        if self.with_shadow_trees {
            self.stack.extend(node.shadow_root());
        }
        Some(node)
    }
}
