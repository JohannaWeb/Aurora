use blitz_dom::{NodeData, NodeId, QualName, local_name, ns};

use super::BlitzDocument;
use super::tests_mirror::{document_with_body_children, test_identity};

fn empty_document() -> BlitzDocument {
    let dom = document_with_body_children(Vec::new());
    BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap()
}

/// A `<template>` with a paragraph saying `text`: it and its contents.
fn template(document: &mut BlitzDocument, text: &str) -> (NodeId, NodeId) {
    let mut mutator = document.inner.mutate();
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
    let node = document.inner.get_node(template)?;
    node.element_data()?.template_contents
}

#[test]
fn template_contents_are_a_fragment() {
    let mut document = empty_document();
    let (_, contents) = template(&mut document, "inside");
    let contents = document.inner.get_node(contents).unwrap();
    assert!(matches!(contents.data, NodeData::Fragment));
    assert!(contents.element_data().is_none());
    assert_eq!(contents.text_content(), "inside");
}

#[test]
fn a_cloned_template_has_contents_of_its_own() {
    let mut document = empty_document();
    let (original, contents) = template(&mut document, "inside");
    let clone = document.inner.deep_clone_node(original);
    let copied = contents_of(&document, clone).unwrap();
    assert_ne!(copied, contents);

    document.inner.mutate().remove_and_drop_node(original);
    let copied = document.inner.get_node(copied).unwrap();
    assert_eq!(copied.text_content(), "inside");
}

#[test]
fn a_dropped_template_takes_its_contents_with_it() {
    let mut document = empty_document();
    let (template, contents) = template(&mut document, "inside");
    let paragraph = document.inner.get_node(contents).unwrap().children[0];
    document.inner.mutate().remove_and_drop_node(template);
    assert!(document.inner.get_node(contents).is_none());
    assert!(document.inner.get_node(paragraph).is_none());
}
