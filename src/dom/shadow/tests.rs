use std::collections::BTreeMap;

use super::super::{Node, NodePtr, edit};

/// A new shadow root of `host` with `children`.
fn attach(host: &NodePtr, children: Vec<NodePtr>) -> NodePtr {
    let root = Node::document_fragment(children);
    edit::attach_shadow(host, &root);
    root
}

/// An element with one attribute, `name` or `slot`.
fn element_with(tag: &str, attribute: &str, value: &str) -> NodePtr {
    let attributes = BTreeMap::from([(attribute.to_string(), value.to_string())]);
    Node::element_with_attributes(tag, attributes, Vec::new())
}

#[test]
fn a_shadow_root_knows_its_host() {
    let light = Node::element("p", Vec::new());
    let leaf = Node::element("span", Vec::new());
    let host = Node::element("my-el", vec![light.clone()]);
    let root = attach(&host, vec![Node::element("div", vec![leaf.clone()])]);

    assert!(root.is_shadow_root());
    assert!(root.shadow_host() == Some(host.clone()));
    assert!(host.shadow_root() == Some(root.clone()));
    assert!(host.children() == [light.clone()]);

    assert!(leaf.containing_shadow_root() == Some(root.clone()));
    assert!(root.containing_shadow_root() == Some(root));
    assert!(host.containing_shadow_root().is_none());
    assert!(light.containing_shadow_root().is_none());
}

#[test]
fn other_fragments_are_not_shadow_roots() {
    let stray = Node::document_fragment(Vec::new());
    assert!(!stray.is_shadow_root());

    // A template in a shadow tree has a tree of its own as its contents
    let inner = Node::element("slot", Vec::new());
    let template = Node::element("template", Vec::new());
    let contents = Node::document_fragment(vec![inner.clone()]);
    edit::set_template_contents(&template, contents.clone());
    let host = Node::element("my-el", vec![Node::text("light")]);
    attach(&host, vec![template]);

    assert!(!contents.is_shadow_root());
    assert!(inner.containing_shadow_root().is_none());
    assert!(inner.assigned_nodes().is_empty());
}

#[test]
fn children_of_a_host_go_to_the_slot_of_their_name() {
    let plain = Node::element("p", Vec::new());
    let footer = element_with("span", "slot", "footer");
    let text = Node::text("hi");
    let empty_name = element_with("b", "slot", "");
    let nowhere = element_with("i", "slot", "other");
    let comment = Node::comment("not shown");
    let host = Node::element(
        "my-el",
        vec![
            plain.clone(),
            footer.clone(),
            text.clone(),
            empty_name.clone(),
            nowhere.clone(),
            comment.clone(),
        ],
    );
    let default_slot = Node::element("slot", Vec::new());
    let footer_slot = element_with("slot", "name", "footer");
    let second_default = Node::element("slot", Vec::new());
    attach(
        &host,
        vec![
            default_slot.clone(),
            footer_slot.clone(),
            second_default.clone(),
        ],
    );

    assert!(default_slot.assigned_nodes() == [plain.clone(), text.clone(), empty_name]);
    assert!(footer_slot.assigned_nodes() == [footer.clone()]);
    assert!(second_default.assigned_nodes().is_empty());

    assert!(plain.assigned_slot() == Some(default_slot.clone()));
    assert!(text.assigned_slot() == Some(default_slot));
    assert!(footer.assigned_slot() == Some(footer_slot));
    assert!(nowhere.assigned_slot().is_none());
    assert!(comment.assigned_slot().is_none());
}

#[test]
fn an_empty_slot_shows_its_own_children() {
    let fallback = Node::element("span", vec![Node::text("fallback")]);
    let nested_text = Node::text("nested");
    let nested = Node::element("slot", vec![nested_text.clone(), Node::comment("no")]);
    let slot = Node::element("slot", vec![fallback.clone(), nested]);
    let host = Node::element("my-el", Vec::new());
    attach(&host, vec![slot.clone()]);

    assert!(slot.assigned_nodes().is_empty());
    assert!(slot.flattened_assigned_nodes() == [fallback, nested_text]);
}

#[test]
fn a_slot_that_is_assigned_to_a_slot_is_flattened() {
    let shown = Node::text("shown");
    let outer_slot = Node::element("slot", Vec::new());
    let inner_host = Node::element("inner-el", vec![outer_slot.clone()]);
    let outer_host = Node::element("outer-el", vec![shown.clone()]);
    attach(&outer_host, vec![inner_host.clone()]);
    let inner_slot = Node::element("slot", Vec::new());
    attach(&inner_host, vec![inner_slot.clone()]);

    assert!(inner_slot.assigned_nodes() == [outer_slot]);
    assert!(inner_slot.flattened_assigned_nodes() == [shown]);
}

#[test]
fn a_slot_outside_of_shadow_trees_shows_nothing() {
    let slot = Node::element("slot", vec![Node::text("text")]);
    assert!(slot.assigned_nodes().is_empty());
    assert!(slot.flattened_assigned_nodes().is_empty());
}
