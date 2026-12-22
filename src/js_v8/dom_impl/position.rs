//! `Node.compareDocumentPosition()`.
//! <https://dom.spec.whatwg.org/#dom-node-comparedocumentposition>

use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::attr_nodes;
use crate::js_v8::node_create::child_nodes_of;

use super::tree_helpers::ancestors_from_root;

const DISCONNECTED: u16 = 0x01;
const PRECEDING: u16 = 0x02;
const FOLLOWING: u16 = 0x04;
const CONTAINS: u16 = 0x08;
const CONTAINED_BY: u16 = 0x10;
const IMPLEMENTATION_SPECIFIC: u16 = 0x20;

/// Where `other` is, seen from `this`.
pub(super) fn compare(this: &NodePtr, other: &NodePtr) -> u16 {
    if Rc::ptr_eq(this, other) {
        return 0;
    }
    // An attribute is where its element is.
    let element = |node: &NodePtr| match &*node.borrow() {
        Node::Attr(attr) => (true, attr.element()),
        _ => (false, Some(node.clone())),
    };
    let (this_is_attr, this_node) = element(this);
    let (other_is_attr, other_node) = element(other);
    let (Some(this_node), Some(other_node)) = (this_node, other_node) else {
        return disconnected(this, other);
    };
    if Rc::ptr_eq(&this_node, &other_node) {
        return match (this_is_attr, other_is_attr) {
            (true, true) => IMPLEMENTATION_SPECIFIC | attribute_order(&this_node, this, other),
            (true, false) => CONTAINS | PRECEDING, // `other` is the element
            (false, _) => CONTAINED_BY | FOLLOWING, // `other` is an attribute
        };
    }
    let this_chain = ancestors_from_root(&this_node);
    let other_chain = ancestors_from_root(&other_node);
    if !Rc::ptr_eq(&this_chain[0], &other_chain[0]) {
        return disconnected(this, other);
    }
    let shared = this_chain
        .iter()
        .zip(&other_chain)
        .take_while(|(a, b)| Rc::ptr_eq(a, b))
        .count();
    if shared == other_chain.len() {
        // `other`, or the element it is an attribute of, is an ancestor.
        return if other_is_attr {
            PRECEDING
        } else {
            CONTAINS | PRECEDING
        };
    }
    if shared == this_chain.len() {
        return if this_is_attr {
            FOLLOWING
        } else {
            CONTAINED_BY | FOLLOWING
        };
    }
    // Siblings under the deepest common ancestor decide tree order.
    let siblings = child_nodes_of(&this_chain[shared - 1]);
    let index = |node: &NodePtr| siblings.iter().position(|n| Rc::ptr_eq(n, node));
    match (index(&this_chain[shared]), index(&other_chain[shared])) {
        (Some(mine), Some(theirs)) if theirs < mine => PRECEDING,
        _ => FOLLOWING,
    }
}

/// Different trees: ordered consistently by address.
fn disconnected(this: &NodePtr, other: &NodePtr) -> u16 {
    let order = if Rc::as_ptr(other) < Rc::as_ptr(this) {
        PRECEDING
    } else {
        FOLLOWING
    };
    DISCONNECTED | IMPLEMENTATION_SPECIFIC | order
}

/// Two attributes of `element` are in the order of its list.
fn attribute_order(element: &NodePtr, this: &NodePtr, other: &NodePtr) -> u16 {
    let index = |node: &NodePtr| {
        let attribute = attr_nodes::attribute(node)?;
        match &*element.borrow() {
            Node::Element(el) => el
                .attributes
                .as_slice()
                .iter()
                .position(|a| *a == attribute),
            _ => None,
        }
    };
    if index(other) < index(this) {
        PRECEDING
    } else {
        FOLLOWING
    }
}
