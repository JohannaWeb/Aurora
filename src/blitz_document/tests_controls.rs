//! What form controls show, which is never among their children, and never a
//! password.

use blitz_dom::node::ShadowRootMode;
use blitz_dom::{Attribute, NodeId, QualName, local_name, ns};
use markup5ever::LocalName;

use super::BlitzDocument;
use super::tests_mirror::{document_with_body_children, test_identity};

fn attribute_name(name: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(name))
}

/// A page with an `<input>` that has the attributes.
fn page_with_input(attributes: &[(&str, &str)]) -> (BlitzDocument, NodeId) {
    let dom = document_with_body_children(Vec::new());
    let mut page = BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap();
    let body = page.inner.find_body_node().unwrap().id;
    let attributes = attributes.iter().map(|(name, value)| Attribute {
        name: attribute_name(name),
        value: value.to_string(),
    });
    let mut mutator = page.inner.mutate();
    let name = QualName::new(None, ns!(html), local_name!("input"));
    let input = mutator.create_element(name, attributes.collect());
    mutator.append_children(body, &[input]);
    drop(mutator);
    (page, input)
}

impl BlitzDocument {
    fn set(&mut self, node: NodeId, name: &str, value: &str) {
        let mut mutator = self.inner.mutate();
        mutator.set_attribute(node, attribute_name(name), value);
    }

    fn clear(&mut self, node: NodeId, name: &str) {
        let mut mutator = self.inner.mutate();
        mutator.clear_attribute(node, attribute_name(name));
    }

    /// The text in the editor of a field, before and after a layout.
    fn in_field(&mut self, field: NodeId) -> String {
        let text = |page: &Self| {
            let element = page.inner.get_node(field)?.element_data()?;
            Some(element.text_input_data()?.editor.raw_text().to_owned())
        };
        let before = text(self);
        assert!(self.resolve_inner());
        let after = text(self).expect("a field has an editor once it is laid out");
        assert!(before.is_none_or(|before| before == after));
        after
    }

    /// The text that the browser itself shows in a control.
    fn label(&self, control: NodeId) -> String {
        let control = self.inner.get_node(control).unwrap();
        assert!(control.children.is_empty(), "script would see it");
        let root = self.inner.get_node(control.shadow_root_id().unwrap());
        let root = root.unwrap();
        let mode = root.shadow_root_data().unwrap().mode;
        assert_eq!(mode, ShadowRootMode::UserAgent);
        root.text_content()
    }
}

#[test]
fn a_password_never_gets_into_the_editor() {
    let (mut page, field) = page_with_input(&[("type", "password"), ("value", "sécret")]);
    assert_eq!(page.in_field(field), "••••••");
    page.set(field, "value", "other");
    assert_eq!(page.in_field(field), "•••••");
    // The attribute still says what the page put there
    let element = page.inner.get_node(field).unwrap().element_data().unwrap();
    assert_eq!(element.attr(local_name!("value")), Some("other"));
    page.clear(field, "value");
    assert_eq!(page.in_field(field), "");
}

#[test]
fn a_type_that_is_written_differently_does_not_show_a_password() {
    let (mut page, field) = page_with_input(&[("type", "password"), ("value", "secret")]);
    page.in_field(field);
    for kind in ["PASSWORD", "Password", " password", "passwort", ""] {
        page.set(field, "type", kind);
        let element = page.inner.get_node(field).unwrap().element_data().unwrap();
        let shown = element.text_input_data().unwrap().editor.raw_text();
        assert_eq!(shown, "••••••", "for type {kind:?}");
    }
}

#[test]
fn a_page_can_show_the_password_by_changing_the_type() {
    let (mut page, field) = page_with_input(&[("type", "password"), ("value", "secret")]);
    assert_eq!(page.in_field(field), "••••••");
    page.set(field, "type", "text");
    assert_eq!(page.in_field(field), "secret");
    page.set(field, "type", "password");
    assert_eq!(page.in_field(field), "••••••");
    page.clear(field, "type");
    assert_eq!(page.in_field(field), "secret");
}

#[test]
fn the_label_of_a_button_is_not_a_child() {
    let (mut page, button) = page_with_input(&[("type", "submit"), ("value", "Send")]);
    assert_eq!(page.label(button), "Send");
    page.set(button, "value", "Send it");
    assert_eq!(page.label(button), "Send it");

    // It doesn't get another one each time it is put back
    let body = page.inner.find_body_node().unwrap().id;
    for _ in 0..3 {
        let mut mutator = page.inner.mutate();
        mutator.remove_node(button);
        mutator.append_children(body, &[button]);
    }
    assert_eq!(page.label(button), "Send it");
    assert!(page.resolve_inner());
    let width = page.inner.get_node(button).unwrap().final_layout();
    assert!(width.content_box_width() > 0.0, "the label takes up room");

    page.clear(button, "value");
    assert_eq!(page.label(button), "");
}

#[test]
fn a_checkbox_keeps_a_single_checked_attribute() {
    let (mut page, field) = page_with_input(&[("type", "text")]);
    page.set(field, "checked", "true");
    let element = page.inner.get_node(field).unwrap().element_data().unwrap();
    let is_checked = |it: &&Attribute| it.name.local == local_name!("checked");
    assert_eq!(element.attrs().iter().filter(is_checked).count(), 1);
}
