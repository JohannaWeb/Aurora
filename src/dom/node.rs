use std::cell::{Ref, RefCell, RefMut};
use std::rc::{Rc, Weak};

use markup5ever::{LocalName, QualName, ns};

use super::{AttrNode, Attribute, Attributes, DoctypeData};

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
    /// <https://dom.spec.whatwg.org/#concept-node-equals>.
    pub(crate) fn is_equal_node(&self, other: &Self) -> bool {
        let equal = |left: &[Self], right: &[Self]| {
            let mut pairs = left.iter().zip(right);
            left.len() == right.len() && pairs.all(|(left, right)| left.is_equal_node(right))
        };
        match (&*self.borrow(), &*other.borrow()) {
            (Node::Element(left), Node::Element(right)) => {
                left.name == right.name
                    && left.attributes == right.attributes
                    && equal(&left.children, &right.children)
            }
            (Node::Text(left), Node::Text(right)) | (Node::Comment(left), Node::Comment(right)) => {
                left.content == right.content
            }
            (Node::Doctype(left), Node::Doctype(right)) => left.data == right.data,
            (Node::Attr(left), Node::Attr(right)) => left.attribute() == right.attribute(),
            (
                Node::Document { children: left, .. },
                Node::Document {
                    children: right, ..
                },
            ) => equal(left, right),
            (Node::Fragment(left), Node::Fragment(right)) => equal(&left.children, &right.children),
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

/// Set `child`'s parent back-pointer to `parent` (no-op for documents and attributes).
pub(super) fn set_parent(child: &NodePtr, parent: &NodePtr) {
    super::version::tree_changed();
    match &mut *child.borrow_mut() {
        Node::Element(el) => el.parent = parent.downgrade(),
        Node::Fragment(fragment) => fragment.owner = parent.downgrade(),
        Node::Text(text) | Node::Comment(text) => text.parent = parent.downgrade(),
        Node::Doctype(doctype) => doctype.parent = parent.downgrade(),
        _ => {}
    }
}

/// Clear `child`'s parent back-pointer (e.g. when detaching it from the tree).
pub(super) fn clear_parent(child: &NodePtr) {
    super::version::tree_changed();
    match &mut *child.borrow_mut() {
        Node::Element(el) => el.parent = WeakNode::default(),
        Node::Fragment(fragment) => fragment.owner = WeakNode::default(),
        Node::Text(text) | Node::Comment(text) => text.parent = WeakNode::default(),
        Node::Doctype(doctype) => doctype.parent = WeakNode::default(),
        _ => {}
    }
}

/// Read `node`'s stored parent, if it has a live parent pointer.
pub(super) fn parent_ptr(node: &NodePtr) -> Option<NodePtr> {
    match &*node.borrow() {
        Node::Element(el) => el.parent.upgrade(),
        Node::Fragment(fragment) => fragment.owner.upgrade(),
        Node::Text(text) | Node::Comment(text) => text.parent.upgrade(),
        Node::Doctype(doctype) => doctype.parent.upgrade(),
        _ => None,
    }
}

fn link_children(node: &NodePtr) {
    for child in node.children() {
        set_parent(&child, node);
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
    /// A document fragment. Shadow roots and the contents of templates are
    /// fragments too.
    Fragment(FragmentNode),
    /// Element node with name, attributes, and children.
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
    /// A `<!DOCTYPE>`, which only a document can have.
    Doctype(DoctypeNode),
    /// Never in a tree: an element's attributes are not its children.
    Attr(AttrNode),
}

/// A document fragment, a shadow root or the contents of a template.
#[derive(Debug, Clone, Default)]
pub struct FragmentNode {
    pub children: Vec<NodePtr>,
    /// The host of a shadow root, or the template whose contents these are.
    pub owner: WeakNode,
    /// The constructed stylesheets of a shadow root (`adoptedStyleSheets`).
    pub adopted_sheets: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct DoctypeNode {
    pub data: DoctypeData,
    /// Back-pointer to the document.
    pub parent: WeakNode,
}

/// HTML text node.
#[derive(Debug, Clone)]
pub struct TextNode {
    pub content: String,
    /// Back-pointer to the parent node.
    pub parent: WeakNode,
}

/// Element node, of HTML or any other namespace.
#[derive(Debug, Clone)]
pub struct ElementNode {
    /// Its namespace, prefix and local name, as Blitz keeps them.
    pub name: QualName,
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
    /// Back-pointer to the parent node, maintained by the mutation primitives so
    /// connectivity/ancestor queries are O(depth) instead of full-tree scans.
    pub parent: WeakNode,
}

impl Node {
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
        let node = NodePtr::new(Self::Fragment(FragmentNode {
            children,
            ..FragmentNode::default()
        }));
        link_children(&node);
        node
    }

    /// Create an HTML element with a local name, attributes, and children.
    pub fn element_with_attributes(
        local_name: impl Into<LocalName>,
        attributes: impl Into<Attributes>,
        children: Vec<NodePtr>,
    ) -> NodePtr {
        let name = QualName::new(None, ns!(html), local_name.into());
        Self::element_named(name, attributes, children)
    }

    /// Create an element of any namespace.
    pub fn element_named(
        name: QualName,
        attributes: impl Into<Attributes>,
        children: Vec<NodePtr>,
    ) -> NodePtr {
        let node = NodePtr::new(Self::Element(ElementNode {
            name,
            attributes: attributes.into(),
            children,
            template_contents: None,
            shadow_root: None,
            custom_element_defined: false,
            parent: WeakNode::default(),
        }));
        // Link any children supplied at construction time to this new node.
        link_children(&node);
        node
    }

    /// Create an HTML element with a local name and children.
    pub fn element(local_name: impl Into<LocalName>, children: Vec<NodePtr>) -> NodePtr {
        Self::element_with_attributes(local_name, Attributes::default(), children)
    }

    /// Create a text node containing a string.
    pub fn text(value: impl Into<String>) -> NodePtr {
        NodePtr::new(Self::Text(TextNode {
            content: value.into(),
            parent: WeakNode::default(),
        }))
    }

    pub(crate) fn doctype(data: DoctypeData) -> NodePtr {
        NodePtr::new(Self::Doctype(DoctypeNode {
            data,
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
