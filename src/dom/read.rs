//! What there is to ask about a node.

use super::{Attributes, Node, NodePtr};

impl NodePtr {
    pub(crate) fn is_document(&self) -> bool {
        matches!(&*self.borrow(), Node::Document { .. })
    }

    /// Whether it is a document fragment, which shadow roots and the contents
    /// of templates are too.
    pub(crate) fn is_fragment(&self) -> bool {
        self.is_tag("#document-fragment")
    }

    pub(crate) fn is_element(&self) -> bool {
        matches!(&*self.borrow(), Node::Element(el) if el.tag_name != "#document-fragment")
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
            Node::Document { children, .. } => read(children),
            _ => read(&[]),
        }
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn tag_name(&self) -> Option<String> {
        match &*self.borrow() {
            Node::Element(el) => Some(el.tag_name.clone()),
            _ => None,
        }
    }

    pub(crate) fn is_tag(&self, name: &str) -> bool {
        matches!(&*self.borrow(), Node::Element(el) if el.tag_name == name)
    }

    /// The value of the attribute `name`, one without a namespace.
    pub(crate) fn attribute(&self, name: &str) -> Option<String> {
        self.read_attributes(|attributes| attributes.get(name).cloned())?
    }

    /// `None` for nodes that are not elements.
    pub(crate) fn read_attributes<R>(&self, read: impl FnOnce(&Attributes) -> R) -> Option<R> {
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
