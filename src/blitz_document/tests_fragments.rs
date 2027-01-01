use blitz_dom::{NodeData, NodeId, QualName, ShadowRootMode, local_name, ns};

use super::BlitzDocument;
use super::tests_page::{document_with_body_children, test_identity};

fn empty_document() -> BlitzDocument {
    let dom = document_with_body_children(Vec::new());
    BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap()
}

/// A `<template>` with a paragraph saying `text`: it and its contents.
fn template(document: &BlitzDocument, text: &str) -> (NodeId, NodeId) {
    let mut document = document.inner_mut();
    let mut mutator = document.mutate();
    let name = |local| QualName::new(None, ns!(html), local);
    let template = mutator.create_element(name(local_name!("template")), Vec::new());
    let contents = mutator.template_contents(template);
    let paragraph = mutator.create_element(name(local_name!("p")), Vec::new());
    let text = mutator.create_text_node(text);
    mutator.append_children(paragraph, &[text]);
    mutator.append_children(contents, &[paragraph]);
    (template, contents)
}

fn contents_of(document: &BlitzDocument, template: NodeId) -> Option<NodeId> {
    let document = document.inner();
    let node = document.get_node(template)?;
    node.element_data()?.template_contents
}

#[test]
fn template_contents_are_a_fragment() {
    let document = empty_document();
    let (_, contents) = template(&document, "inside");
    let document = document.inner();
    let contents = document.get_node(contents).unwrap();
    assert!(matches!(contents.data, NodeData::Fragment));
    assert!(contents.element_data().is_none());
    assert_eq!(contents.text_content(), "inside");
}

#[test]
fn only_a_loose_fragment_becomes_the_shadow_root_of_an_element() {
    let mut document = empty_document();
    let body = document.inner().find_body_node().unwrap().id;
    let mode = ShadowRootMode::Open;
    let mut nodes = document.inner_mut();
    let mut mutator = nodes.mutate();
    let name = |local| QualName::new(None, ns!(html), local);
    let host = mutator.create_element(name(local_name!("div")), Vec::new());
    mutator.append_children(body, &[host]);
    let text = mutator.create_text_node("in the shadow");
    let root = mutator.create_fragment();
    mutator.append_children(root, &[text]);

    assert!(!mutator.attach_shadow_root(text, root, mode), "no element");
    assert!(
        !mutator.attach_shadow_root(host, text, mode),
        "not a fragment"
    );
    assert!(mutator.attach_shadow_root(host, root, mode));
    let other = mutator.create_fragment();
    assert!(!mutator.attach_shadow_root(host, other, mode), "has one");
    assert!(
        !mutator.attach_shadow_root(body, root, mode),
        "the root of another element"
    );
    drop(mutator);
    let host = nodes.get_node(host).unwrap();
    assert_eq!(host.shadow_root_id(), Some(root));
    drop(nodes);

    assert!(document.resolve_inner());
    let document = document.inner();
    let text = document.get_node(text).unwrap();
    assert!(text.flags.is_in_document());
}

#[test]
fn children_that_are_taken_out_can_be_put_back() {
    let mut document = empty_document();
    let body = document.inner().find_body_node().unwrap().id;
    let mut nodes = document.inner_mut();
    let mut mutator = nodes.mutate();
    let name = |local| QualName::new(None, ns!(html), local);
    let parent = mutator.create_element(name(local_name!("div")), Vec::new());
    mutator.append_children(body, &[parent]);
    let text = mutator.create_text_node("some text");
    let image = mutator.create_element(name(local_name!("br")), Vec::new());
    mutator.append_children(parent, &[text, image]);
    drop(mutator);
    drop(nodes);
    let height = |document: &mut BlitzDocument| {
        assert!(document.resolve_inner());
        let document = document.inner();
        let parent = document.get_node(parent).unwrap();
        parent.final_layout().size.height
    };
    let full = height(&mut document);
    assert!(full > 0.0);

    let removed = document.inner_mut().mutate().remove_all_children(parent);
    assert_eq!(removed[..], [text, image]);
    for id in &removed {
        let document = document.inner();
        let child = document.get_node(*id).unwrap();
        assert!(child.parent.is_none() && !child.flags.is_in_document());
    }
    assert_eq!(height(&mut document), 0.0);

    document
        .inner_mut()
        .mutate()
        .append_children(parent, &removed);
    assert_eq!(height(&mut document), full);
}

#[test]
fn a_cloned_template_has_contents_of_its_own() {
    let document = empty_document();
    let (original, contents) = template(&document, "inside");
    let clone = document.inner_mut().deep_clone_node(original);
    let copied = contents_of(&document, clone).unwrap();
    assert_ne!(copied, contents);

    document.inner_mut().mutate().remove_and_drop_node(original);
    let document = document.inner();
    let copied = document.get_node(copied).unwrap();
    assert_eq!(copied.text_content(), "inside");
}

#[test]
fn a_dropped_template_takes_its_contents_with_it() {
    let document = empty_document();
    let (template, contents) = template(&document, "inside");
    let paragraph = document.inner().get_node(contents).unwrap().children[0];
    document.inner_mut().mutate().remove_and_drop_node(template);
    assert!(document.inner().get_node(contents).is_none());
    assert!(document.inner().get_node(paragraph).is_none());
}
