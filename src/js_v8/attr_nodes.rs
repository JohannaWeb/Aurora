//! `Attr` nodes and the elements that have them.
//!
//! An element keeps its attributes in a list; a node for one is made when
//! script first asks for it, and is the same node from then on, until the
//! element loses the attribute.

use super::dom_impl::set_element_attribute;
use super::registry::NodeRegistry;
use crate::dom::{Attribute, AttributeExt, AttributeList, Node, NodePtr, edit};
use std::rc::Rc;

fn is(node: &NodePtr, (namespace, local_name): (Option<&str>, &str)) -> bool {
    node.attr()
        .is_some_and(|attribute| attribute.is(namespace, local_name))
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
        let node = Node::attr(attribute.clone());
        attach(registry, element, &node);
        node
    })
}

/// The nodes for all attributes of `element`, in order.
pub(super) fn all_of_element(registry: &Rc<NodeRegistry>, element: &NodePtr) -> Vec<NodePtr> {
    let attributes = element.read_attributes(<[_]>::to_vec).unwrap_or_default();
    attributes
        .iter()
        .map(|attribute| of_element(registry, element, attribute))
        .collect()
}

fn attach(registry: &Rc<NodeRegistry>, element: &NodePtr, node: &NodePtr) {
    edit::attach_attr(node, element);
    let id = registry.register(element.clone());
    let mut nodes = registry.attr_nodes.borrow_mut();
    nodes.entry(id).or_default().push(node.clone());
}

/// Gives `element` the attribute of `node`, which no other element has, and
/// makes `node` stand for it.
pub(super) fn set_on_element(registry: &Rc<NodeRegistry>, element: &NodePtr, node: &NodePtr) {
    let Some(attribute) = node.attr() else {
        return;
    };
    let id = registry.register(element.clone());
    let name = (attribute.namespace(), attribute.local_name());
    let find = |attributes: &[Attribute]| attributes.find_ns(name.0, name.1).cloned();
    if let Some(replaced) = element.read_attributes(find).flatten() {
        removed(registry, id, name, Some(&replaced.value));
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
    edit::detach_attr(&node, value.unwrap_or_default().to_string());
}

/// <https://dom.spec.whatwg.org/#set-an-existing-attribute-value>
pub(super) fn set_value(registry: &Rc<NodeRegistry>, node: &NodePtr, value: String) {
    let Some(mut attribute) = node.attr() else {
        return;
    };
    match node.attr_element() {
        Some(element) => {
            attribute.value = value;
            set_element_attribute(registry, &element, attribute);
        }
        None => edit::detach_attr(node, value),
    }
}
