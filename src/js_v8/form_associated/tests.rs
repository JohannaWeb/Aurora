use super::*;
use crate::dom::Node;
use std::collections::BTreeMap;

fn element(tag: &str, attrs: &[(&str, &str)]) -> NodePtr {
    let attributes: BTreeMap<String, String> = attrs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Node::element_with_attributes(tag, attributes, Vec::new())
}

/// Append `child` to `parent`, keeping the parent back-pointer the
/// ancestor walks rely on.
fn append(parent: &NodePtr, child: &NodePtr) {
    match &mut *parent.borrow_mut() {
        Node::Element(el) => el.children.push(child.clone()),
        Node::Document { children, .. } => children.push(child.clone()),
        _ => panic!("only elements and documents take children"),
    }
    crate::dom::set_parent(child, parent);
}

/// A document-rooted tree, with `body` returned so tests can hang content
/// off a connected node.
fn document_with_body() -> (NodePtr, NodePtr) {
    let document = Node::document(Vec::new());
    let body = element("body", &[]);
    append(&document, &body);
    (document, body)
}

#[test]
fn form_owner_is_the_nearest_ancestor_form() {
    let (document, body) = document_with_body();
    let outer = element("form", &[]);
    let inner = element("form", &[]);
    let control = element("my-input", &[]);
    append(&body, &outer);
    append(&outer, &inner);
    append(&inner, &control);

    let owner = form_owner_of(&document, &control).expect("an ancestor form owns the control");
    assert!(Rc::ptr_eq(&owner, &inner), "the nearest form wins");
}

#[test]
fn form_attribute_associates_across_the_document_and_beats_ancestry() {
    let (document, body) = document_with_body();
    let ancestor_form = element("form", &[]);
    let target_form = element("form", &[("id", "target")]);
    let control = element("my-input", &[("form", "target")]);
    append(&body, &target_form);
    append(&body, &ancestor_form);
    append(&ancestor_form, &control);

    let owner = form_owner_of(&document, &control).expect("the form attribute resolves");
    assert!(
        Rc::ptr_eq(&owner, &target_form),
        "the form attribute wins over the ancestor form"
    );
}

#[test]
fn a_form_attribute_naming_nothing_leaves_the_element_unowned() {
    let (document, body) = document_with_body();
    let ancestor_form = element("form", &[]);
    let control = element("my-input", &[("form", "missing")]);
    append(&body, &ancestor_form);
    append(&ancestor_form, &control);

    assert!(
        form_owner_of(&document, &control).is_none(),
        "a form attribute that resolves to nothing must not fall back to the ancestor"
    );
}

#[test]
fn a_disconnected_element_has_no_form_owner() {
    let (document, _body) = document_with_body();
    let form = element("form", &[]);
    let control = element("my-input", &[]);
    append(&form, &control);

    assert!(form_owner_of(&document, &control).is_none());
}

#[test]
fn a_disabled_fieldset_disables_its_descendants() {
    let (_document, body) = document_with_body();
    let fieldset = element("fieldset", &[("disabled", "")]);
    let control = element("my-input", &[]);
    append(&body, &fieldset);
    append(&fieldset, &control);

    assert!(is_actually_disabled(&control));
}

#[test]
fn the_first_legend_escapes_a_disabled_fieldset() {
    let (_document, body) = document_with_body();
    let fieldset = element("fieldset", &[("disabled", "")]);
    let first_legend = element("legend", &[]);
    let second_legend = element("legend", &[]);
    let escaping = element("my-input", &[]);
    let trapped = element("my-input", &[]);
    append(&body, &fieldset);
    append(&fieldset, &first_legend);
    append(&fieldset, &second_legend);
    append(&first_legend, &escaping);
    append(&second_legend, &trapped);

    assert!(
        !is_actually_disabled(&escaping),
        "controls in the first legend stay enabled"
    );
    assert!(
        is_actually_disabled(&trapped),
        "only the first legend escapes"
    );
}

#[test]
fn an_own_disabled_attribute_disables_regardless_of_ancestry() {
    let (_document, body) = document_with_body();
    let control = element("my-input", &[("disabled", "")]);
    append(&body, &control);

    assert!(is_actually_disabled(&control));
}
