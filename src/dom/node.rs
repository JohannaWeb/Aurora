use std::cell::{Ref, RefCell, RefMut};
use std::rc::{Rc, Weak};

use super::{AttrNode, Attribute, Attributes};

/// A node of a page. Clones are the same node, and `==` tells whether two are.
///
/// Its fields are for [`dom`](super) only, so that what is behind it can change.
/// Everything else asks its methods, and changes nodes with [`super::edit`].
#[derive(Debug, Clone)]
pub struct NodePtr(Rc<RefCell<Node>>);

impl NodePtr {
    pub(crate) fn new(node: Node) -> Self {
        Self(Rc::new(RefCell::new(node)))
    }

    pub(super) fn borrow(&self) -> Ref<'_, Node> {
        self.0.borrow()
    }

    pub(super) fn borrow_mut(&self) -> RefMut<'_, Node> {
        self.0.borrow_mut()
    }

    /// Tells nodes apart for as long as they are alive.
    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// The same for selector matching.
    pub(crate) fn opaque(&self) -> selectors::OpaqueElement {
        selectors::OpaqueElement::new(&*self.0)
    }

    pub(crate) fn downgrade(&self) -> WeakNode {
        WeakNode(Rc::downgrade(&self.0))
    }

    /// Whether both have the same content:
    /// <https://dom.spec.whatwg.org/#concept-node-equals>. Elements have no
    /// namespace here yet.
    pub(crate) fn is_equal_node(&self, other: &Self) -> bool {
        let equal = |left: &[Self], right: &[Self]| {
            let mut pairs = left.iter().zip(right);
            left.len() == right.len() && pairs.all(|(left, right)| left.is_equal_node(right))
        };
        match (&*self.borrow(), &*other.borrow()) {
            (Node::Element(left), Node::Element(right)) => {
                left.tag_name == right.tag_name
                    && left.attributes == right.attributes
                    && equal(&left.children, &right.children)
            }
            (Node::Text(left), Node::Text(right)) | (Node::Comment(left), Node::Comment(right)) => {
                left.content == right.content
            }
            (Node::Attr(left), Node::Attr(right)) => left.attribute() == right.attribute(),
            (
                Node::Document { children: left, .. },
                Node::Document {
                    children: right, ..
                },
            ) => equal(left, right),
            _ => false,
        }
    }
}

impl PartialEq for NodePtr {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for NodePtr {}

/// A link to a node that does not keep it alive, such as the one to its parent.
#[derive(Debug, Clone, Default)]
pub struct WeakNode(Weak<RefCell<Node>>);

impl WeakNode {
    pub(crate) fn upgrade(&self) -> Option<NodePtr> {
        self.0.upgrade().map(NodePtr)
    }
}

/// Set `child`'s parent back-pointer to `parent` (no-op for non-element/text children).
pub fn set_parent(child: &NodePtr, parent: &NodePtr) {
    super::version::tree_changed();
    match &mut *child.borrow_mut() {
        Node::Element(el) => el.parent = parent.downgrade(),
        Node::Text(text) | Node::Comment(text) => text.parent = parent.downgrade(),
        _ => {}
    }
}

/// Clear `child`'s parent back-pointer (e.g. when detaching it from the tree).
pub fn clear_parent(child: &NodePtr) {
    super::version::tree_changed();
    match &mut *child.borrow_mut() {
        Node::Element(el) => el.parent = WeakNode::default(),
        Node::Text(text) | Node::Comment(text) => text.parent = WeakNode::default(),
        _ => {}
    }
}

/// Read `node`'s stored parent, if it is an element/text/comment with a live parent pointer.
pub fn parent_ptr(node: &NodePtr) -> Option<NodePtr> {
    match &*node.borrow() {
        Node::Element(el) => el.parent.upgrade(),
        Node::Text(text) | Node::Comment(text) => text.parent.upgrade(),
        _ => None,
    }
}

/// Point every direct child (plus `<template>` content and shadow root
/// subtrees) at its parent using an explicit stack so deep DOM trees cannot
/// overflow the call stack.
pub fn link_children(root: &NodePtr) {
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        let (children, template_contents, shadow_root): (
            Vec<NodePtr>,
            Option<NodePtr>,
            Option<NodePtr>,
        ) = match &*node.borrow() {
            Node::Element(el) => (
                el.children.clone(),
                el.template_contents.clone(),
                el.shadow_root.clone(),
            ),
            Node::Document { children, .. } => (children.clone(), None, None),
            _ => continue,
        };
        for child in &children {
            set_parent(child, &node);
        }
        if let Some(content) = template_contents {
            set_parent(&content, &node);
            stack.push(content);
        }
        if let Some(shadow_root) = shadow_root {
            set_parent(&shadow_root, &node);
            stack.push(shadow_root);
        }
    }
}

/// Iteratively (re)establish parent back-pointers for an entire subtree using
/// an explicit stack (safe for arbitrarily deep DOM trees, including template
/// contents and shadow roots).
pub fn reparent_subtree(root: &NodePtr) {
    super::version::tree_changed();
    let mut stack = vec![root.clone()];
    while let Some(node) = stack.pop() {
        let (children, template_contents, shadow_root): (
            Vec<NodePtr>,
            Option<NodePtr>,
            Option<NodePtr>,
        ) = match &*node.borrow() {
            Node::Element(el) => (
                el.children.clone(),
                el.template_contents.clone(),
                el.shadow_root.clone(),
            ),
            Node::Document { children, .. } => (children.clone(), None, None),
            _ => continue,
        };
        for child in children {
            set_parent(&child, &node);
            stack.push(child);
        }
        if let Some(content) = template_contents {
            set_parent(&content, &node);
            stack.push(content);
        }
        if let Some(shadow_root) = shadow_root {
            set_parent(&shadow_root, &node);
            stack.push(shadow_root);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentMode {
    NoQuirks,
    Quirks,
    LimitedQuirks,
}

/// Enum representing different types of DOM nodes.
#[derive(Debug, Clone)]
pub enum Node {
    /// Document root node containing top-level children.
    Document {
        children: Vec<NodePtr>,
        mode: DocumentMode,
    },
    /// Element node with tag name, attributes, and children.
    Element(ElementNode),
    /// Text node containing raw string content and a parent pointer.
    Text(TextNode),
    /// Comment node (`<!-- … -->`). Shares `TextNode`'s shape (character data
    /// plus a parent pointer) but is a distinct node type: `nodeType` 8, never
    /// rendered, excluded from `textContent` aggregation. Frameworks (Polymer's
    /// dom-if/dom-repeat among them) use comments as insertion markers and
    /// check `nodeType === 8`, so faking these as text nodes corrupts both
    /// their marker logic and sibling indices recorded at template-parse time.
    Comment(TextNode),
    /// Never in a tree: an element's attributes are not its children.
    Attr(AttrNode),
}

/// HTML text node.
#[derive(Debug, Clone)]
pub struct TextNode {
    pub content: String,
    /// Back-pointer to the parent node.
    pub parent: WeakNode,
}

/// HTML element node.
#[derive(Debug, Clone)]
pub struct ElementNode {
    /// HTML tag name, for example `div`, `p`, or `span`.
    pub tag_name: String,
    pub attributes: Attributes,
    /// Child node pointers.
    pub children: Vec<NodePtr>,
    /// Parsed `<template>` contents, stored separately from light DOM children.
    pub template_contents: Option<NodePtr>,
    /// Open shadow root, stored separately from light DOM children.
    pub shadow_root: Option<NodePtr>,
    /// Whether this element is "defined" for the `:defined` selector: false
    /// only for a custom element still in the `undefined` or `failed` state.
    /// Written through by the custom-element registry on every state change.
    pub custom_element_defined: bool,
    /// For `<slot>` elements, the list of light-DOM nodes assigned to this slot
    /// by the distribution algorithm.
    pub assigned_nodes: Vec<NodePtr>,
    /// Back-pointer to the parent node, maintained by the mutation primitives so
    /// connectivity/ancestor queries are O(depth) instead of full-tree scans.
    pub parent: WeakNode,
}

impl Node {
    pub fn as_element(&self) -> Option<&ElementNode> {
        match self {
            Node::Element(el) => Some(el),
            _ => None,
        }
    }

    pub fn as_element_mut(&mut self) -> Option<&mut ElementNode> {
        match self {
            Node::Element(el) => Some(el),
            _ => None,
        }
    }

    /// Create a document node wrapping top-level child nodes.
    #[allow(dead_code)]
    pub fn document(children: Vec<NodePtr>) -> NodePtr {
        Self::document_with_mode(children, DocumentMode::NoQuirks)
    }

    pub fn document_with_mode(children: Vec<NodePtr>, mode: DocumentMode) -> NodePtr {
        let node = NodePtr::new(Self::Document { children, mode });
        link_children(&node);
        node
    }

    pub fn document_fragment(children: Vec<NodePtr>) -> NodePtr {
        Self::element("#document-fragment", children)
    }

    /// Create an element node with tag name, attributes, and children.
    pub fn element_with_attributes(
        tag_name: impl Into<String>,
        attributes: impl Into<Attributes>,
        children: Vec<NodePtr>,
    ) -> NodePtr {
        let node = NodePtr::new(Self::Element(ElementNode {
            tag_name: tag_name.into(),
            attributes: attributes.into(),
            children,
            template_contents: None,
            shadow_root: None,
            custom_element_defined: false,
            assigned_nodes: Vec::new(),
            parent: WeakNode::default(),
        }));
        // Link any children supplied at construction time to this new node.
        link_children(&node);
        node
    }

    /// Create an element node with tag name and children.
    pub fn element(tag_name: impl Into<String>, children: Vec<NodePtr>) -> NodePtr {
        Self::element_with_attributes(tag_name, Attributes::default(), children)
    }

    /// Create a text node containing a string.
    pub fn text(value: impl Into<String>) -> NodePtr {
        NodePtr::new(Self::Text(TextNode {
            content: value.into(),
            parent: WeakNode::default(),
        }))
    }

    /// An `Attr` node for an attribute that no element has.
    pub(crate) fn attr(attribute: Attribute) -> NodePtr {
        NodePtr::new(Self::Attr(AttrNode::new(attribute)))
    }

    /// Create a comment node containing a string.
    pub fn comment(value: impl Into<String>) -> NodePtr {
        NodePtr::new(Self::Comment(TextNode {
            content: value.into(),
            parent: WeakNode::default(),
        }))
    }
}
