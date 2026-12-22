//! `Attr` nodes and the elements that have them.
//!
//! An element keeps its attributes in a list; a node for one is made when
//! script first asks for it, and is the same node from then on, until the
//! element loses the attribute.

use super::dom_impl::set_element_attribute;
use super::registry::NodeRegistry;
use crate::dom::{AttrNode, Attribute, Node, NodePtr};
use std::cell::RefCell;
use std::rc::Rc;

/// A new node for an attribute that no element has.
pub(super) fn detached(attribute: Attribute) -> NodePtr {
    Rc::new(RefCell::new(Node::Attr(AttrNode::new(attribute))))
}

fn is(node: &NodePtr, (namespace, local_name): (Option<&str>, &str)) -> bool {
    matches!(&*node.borrow(), Node::Attr(attr) if attr.attribute().is(namespace, local_name))
}

/// The node for `attribute`, one that `element` has.
pub(super) fn of_element(
    registry: &Rc<NodeRegistry>,
    element: &NodePtr,
    attribute: &Attribute,
) -> NodePtr {
    let id = registry.register(element.clone());
    let name = (attribute.namespace(), attribute.local_name());
    let known = {
        let nodes = registry.attr_nodes.borrow();
        let mut nodes = nodes.get(&id).into_iter().flatten();
        nodes.find(|node| is(node, name)).cloned()
    };
    known.unwrap_or_else(|| {
        let node = detached(attribute.clone());
        attach(registry, element, &node);
        node
    })
}

fn attach(registry: &Rc<NodeRegistry>, element: &NodePtr, node: &NodePtr) {
    if let Node::Attr(attr) = &mut *node.borrow_mut() {
        attr.attach(element);
    }
    let id = registry.register(element.clone());
    let mut nodes = registry.attr_nodes.borrow_mut();
    nodes.entry(id).or_default().push(node.clone());
}

/// Gives `element` the attribute of `node`, which no other element has, and
/// makes `node` stand for it.
pub(super) fn set_on_element(registry: &Rc<NodeRegistry>, element: &NodePtr, node: &NodePtr) {
    let Some(attribute) = attribute(node) else {
        return;
    };
    let id = registry.register(element.clone());
    let name = (attribute.namespace(), attribute.local_name());
    let replaced = match &*element.borrow() {
        Node::Element(el) => el.attributes.find_ns(name.0, name.1).cloned(),
        _ => None,
    };
    if let Some(replaced) = replaced {
        removed(registry, id, name, Some(replaced.value()));
    }
    attach(registry, element, node);
    set_element_attribute(registry, element, attribute);
}

/// Element `id` lost the attribute `name` (namespace and local name), which
/// had `value`: its node keeps that value and belongs to no element.
pub(super) fn removed(
    registry: &NodeRegistry,
    id: u32,
    name: (Option<&str>, &str),
    value: Option<&str>,
) {
    let mut nodes = registry.attr_nodes.borrow_mut();
    let Some(of_element) = nodes.get_mut(&id) else {
        return;
    };
    let Some(index) = of_element.iter().position(|node| is(node, name)) else {
        return;
    };
    let node = of_element.swap_remove(index);
    if of_element.is_empty() {
        nodes.remove(&id);
    }
    if let Node::Attr(attr) = &mut *node.borrow_mut() {
        attr.detach(value.unwrap_or_default().to_string());
    }
}

/// The attribute an `Attr` node stands for, with its current value.
pub(super) fn attribute(node: &NodePtr) -> Option<Attribute> {
    match &*node.borrow() {
        Node::Attr(attr) => Some(attr.attribute()),
        _ => None,
    }
}

/// The element that has the attribute.
pub(super) fn element(node: &NodePtr) -> Option<NodePtr> {
    match &*node.borrow() {
        Node::Attr(attr) => attr.element(),
        _ => None,
    }
}

/// <https://dom.spec.whatwg.org/#set-an-existing-attribute-value>
pub(super) fn set_value(registry: &Rc<NodeRegistry>, node: &NodePtr, value: String) {
    let Some(attribute) = attribute(node) else {
        return;
    };
    if let Some(element) = element(node) {
        set_element_attribute(registry, &element, attribute.with_value(value));
    } else if let Node::Attr(attr) = &mut *node.borrow_mut() {
        attr.detach(value);
    }
}
