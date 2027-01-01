use std::cell::RefCell;
use std::fmt;
use std::ptr::NonNull;
use std::rc::Rc;

use blitz_dom::{ElementData, NodeData, NodeId, TextNodeData};
use markup5ever::{LocalName, QualName, ns};

use super::store::Store;
use super::{AttrNode, Attribute, Attributes, DoctypeData, edit};

/// A node of a page. Clones are the same node, and `==` tells whether two are.
///
/// What is behind it is for [`dom`](super) only. Everything else asks its
/// methods, and changes nodes with [`super::edit`].
#[derive(Clone)]
pub struct NodePtr(Rc<Handle>);

/// What all clones of a [`NodePtr`] share. A node has at most one.
pub(super) enum Handle {
    Stored(RefCell<Place>),
    /// Never in a tree: an element's attributes are not its children.
    Attr(RefCell<AttrNode>),
}

/// Where a node is. It changes when the node moves to the document of another
/// page.
#[derive(Clone)]
pub(super) struct Place {
    pub store: Rc<Store>,
    pub id: NodeId,
}

impl Handle {
    pub fn move_to(&self, place: Place) {
        if let Self::Stored(known) = self {
            known.replace(place);
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Self::Stored(place) = self {
            let place = place.get_mut();
            place.store.release(place.id);
        }
    }
}

impl From<Rc<Handle>> for NodePtr {
    fn from(handle: Rc<Handle>) -> Self {
        Self(handle)
    }
}

impl NodePtr {
    /// `None` for `Attr` nodes.
    pub(super) fn place(&self) -> Option<Place> {
        match &*self.0 {
            Handle::Stored(place) => Some(place.borrow().clone()),
            Handle::Attr(_) => None,
        }
    }

    pub(super) fn attr_node(&self) -> Option<&RefCell<AttrNode>> {
        match &*self.0 {
            Handle::Stored(_) => None,
            Handle::Attr(attr) => Some(attr),
        }
    }

    /// `None` for `Attr` nodes. The page can't be changed while `read` runs.
    pub(super) fn read<R>(&self, read: impl FnOnce(&blitz_dom::Node) -> R) -> Option<R> {
        let Handle::Stored(place) = &*self.0 else {
            return None;
        };
        let place = place.borrow();
        let document = place.store.document.borrow();
        document.get_node(place.id).map(read)
    }

    /// `None` for `Attr` nodes. The page can't be read while `write` runs.
    pub(super) fn write<R>(&self, write: impl FnOnce(&mut blitz_dom::Node) -> R) -> Option<R> {
        let Handle::Stored(place) = &*self.0 else {
            return None;
        };
        let place = place.borrow();
        let mut document = place.store.document.borrow_mut();
        document.get_node_mut(place.id).map(write)
    }

    /// Tells nodes apart for as long as something holds them.
    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// Tells the nodes of a page apart for selector matching, also when
    /// nothing holds them in between.
    pub(crate) fn opaque(&self) -> selectors::OpaqueElement {
        let id = self.place().map_or(0, |place| place.id.as_u64());
        let id = NonNull::new((id as usize).wrapping_add(1) as *mut ());
        selectors::OpaqueElement::from_ptr(id.unwrap_or(NonNull::dangling()))
    }

    #[cfg(test)]
    pub(crate) fn downgrade(&self) -> WeakNode {
        WeakNode(Rc::downgrade(&self.0))
    }

    /// Whether both have the same content:
    /// <https://dom.spec.whatwg.org/#concept-node-equals>.
    pub(crate) fn is_equal_node(&self, other: &Self) -> bool {
        if self.kind() != other.kind()
            || self.name() != other.name()
            || self.attr() != other.attr()
            || self.doctype() != other.doctype()
            || self.read_data(str::to_string) != other.read_data(str::to_string)
        {
            return false;
        }
        let attributes = |node: &Self| node.read_attributes(|it| Attributes::from(it));
        let (left, right) = (self.children(), other.children());
        let mut pairs = left.iter().zip(&right);
        attributes(self) == attributes(other)
            && left.len() == right.len()
            && pairs.all(|(left, right)| left.is_equal_node(right))
    }
}

impl PartialEq for NodePtr {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for NodePtr {}

impl fmt::Debug for NodePtr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.kind())?;
        match self.read_name(|name| name.local.clone()) {
            Some(name) => write!(f, " <{name}>"),
            None => Ok(()),
        }
    }
}

/// Finds out whether something still holds a node.
#[cfg(test)]
pub(crate) struct WeakNode(std::rc::Weak<Handle>);

#[cfg(test)]
impl WeakNode {
    pub(crate) fn upgrade(&self) -> Option<NodePtr> {
        self.0.upgrade().map(NodePtr)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentMode {
    NoQuirks,
    Quirks,
    LimitedQuirks,
}

/// Makes nodes for a page.
impl NodePtr {
    fn create(&self, data: NodeData) -> NodePtr {
        let place = self.place();
        place.map_or_else(Store::loose, |it| it.store).create(data)
    }

    /// A document that is not shown.
    pub(crate) fn new_document(&self, mode: DocumentMode) -> NodePtr {
        let document = self.create(NodeData::Document(Box::default()));
        edit::set_document_mode(&document, mode);
        document
    }

    pub(crate) fn new_fragment(&self) -> NodePtr {
        self.create(NodeData::Fragment)
    }

    pub(crate) fn new_element(&self, name: QualName, attributes: Attributes) -> NodePtr {
        self.create(Node::element_data(name, attributes))
    }

    pub(crate) fn new_html_element(
        &self,
        local_name: impl Into<LocalName>,
        attributes: impl Into<Attributes>,
    ) -> NodePtr {
        let name = QualName::new(None, ns!(html), local_name.into());
        self.new_element(name, attributes.into())
    }

    pub(crate) fn new_text(&self, data: impl Into<String>) -> NodePtr {
        self.create(NodeData::Text(TextNodeData::new(data.into())))
    }

    pub(crate) fn new_comment(&self, data: impl Into<String>) -> NodePtr {
        self.create(NodeData::Comment {
            contents: data.into(),
        })
    }

    pub(crate) fn new_doctype(&self, data: DoctypeData) -> NodePtr {
        self.create(NodeData::Doctype(Box::new(data)))
    }
}

/// Makes pages, and what is in none. [`NodePtr::new_element`] and the like make
/// the nodes of a page.
pub enum Node {}

impl Node {
    fn element_data(name: QualName, attributes: Attributes) -> NodeData {
        NodeData::Element(Box::new(ElementData::new(name, attributes.into_vec())))
    }

    fn with_children(node: NodePtr, children: Vec<NodePtr>) -> NodePtr {
        edit::adopt_children(&node, children);
        node
    }

    /// Create a document node wrapping top-level child nodes.
    #[allow(dead_code)]
    pub fn document(children: Vec<NodePtr>) -> NodePtr {
        Self::document_with_mode(children, DocumentMode::NoQuirks)
    }

    /// The document of a new page.
    pub fn document_with_mode(children: Vec<NodePtr>, mode: DocumentMode) -> NodePtr {
        let document = Store::new().root();
        edit::set_document_mode(&document, mode);
        Self::with_children(document, children)
    }

    /// An `Attr` node for an attribute that no element has.
    pub(crate) fn attr(attribute: Attribute) -> NodePtr {
        let attr = RefCell::new(AttrNode::new(attribute));
        NodePtr(Rc::new(Handle::Attr(attr)))
    }
}

/// Makes nodes without a page, which move to one when they are put into it.
#[cfg(test)]
impl Node {
    pub fn document_fragment(children: Vec<NodePtr>) -> NodePtr {
        Self::with_children(Store::loose().create(NodeData::Fragment), children)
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
        let data = Self::element_data(name, attributes.into());
        Self::with_children(Store::loose().create(data), children)
    }

    /// Create an HTML element with a local name and children.
    pub fn element(local_name: impl Into<LocalName>, children: Vec<NodePtr>) -> NodePtr {
        Self::element_with_attributes(local_name, Attributes::default(), children)
    }

    /// Create a text node containing a string.
    pub fn text(value: impl Into<String>) -> NodePtr {
        Store::loose().create(NodeData::Text(TextNodeData::new(value.into())))
    }

    /// Create a comment node containing a string.
    pub fn comment(value: impl Into<String>) -> NodePtr {
        Store::loose().create(NodeData::Comment {
            contents: value.into(),
        })
    }
}
