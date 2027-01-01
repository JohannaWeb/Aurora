//! What form controls show, which is never among their children, and never a
//! password.

use blitz_dom::node::ShadowRootMode;
use blitz_dom::{Attribute, ElementData, NodeId, QualName, local_name, ns};
use markup5ever::LocalName;

use super::BlitzDocument;
use super::tests_page::{document_with_body_children, test_identity};

fn attribute_name(name: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(name))
}

/// A page with an `<input>` that has the attributes.
fn page_with_input(attributes: &[(&str, &str)]) -> (BlitzDocument, NodeId) {
    let dom = document_with_body_children(Vec::new());
    let page = BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap();
    let body = page.inner().find_body_node().unwrap().id;
    let attributes = attributes.iter().map(|(name, value)| Attribute {
        name: attribute_name(name),
        value: value.to_string(),
    });
    let mut document = page.inner_mut();
    let mut mutator = document.mutate();
    let name = QualName::new(None, ns!(html), local_name!("input"));
    let input = mutator.create_element(name, attributes.collect());
    mutator.append_children(body, &[input]);
    drop(mutator);
    drop(document);
    (page, input)
}

impl BlitzDocument {
    fn set(&mut self, node: NodeId, name: &str, value: &str) {
        let mut document = self.inner_mut();
        let mut mutator = document.mutate();
        mutator.set_attribute(node, attribute_name(name), value);
    }

    fn clear(&mut self, node: NodeId, name: &str) {
        let mut document = self.inner_mut();
        let mut mutator = document.mutate();
        mutator.clear_attribute(node, attribute_name(name));
    }

    fn read<R>(&self, element: NodeId, read: impl FnOnce(&ElementData) -> R) -> R {
        let document = self.inner();
        let element = document.get_node(element).unwrap();
        read(element.element_data().unwrap())
    }

    /// The text in the editor of a field, before and after a layout.
    fn in_field(&mut self, field: NodeId) -> String {
        let in_editor = |element: &ElementData| {
            let input = element.text_input_data()?;
            Some(input.editor.raw_text().to_owned())
        };
        let text = |page: &Self| page.read(field, in_editor);
        let before = text(self);
        assert!(self.resolve_inner());
        let after = text(self).expect("a field has an editor once it is laid out");
        assert!(before.is_none_or(|before| before == after));
        after
    }

    /// The text that the browser itself shows in a control.
    fn label(&self, control: NodeId) -> String {
        let document = self.inner();
        let control = document.get_node(control).unwrap();
        assert!(control.children.is_empty(), "script would see it");
        let root = document.get_node(control.shadow_root_id().unwrap());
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
    let value = |element: &ElementData| element.attr(local_name!("value")).map(str::to_owned);
    assert_eq!(page.read(field, value).as_deref(), Some("other"));
    page.clear(field, "value");
    assert_eq!(page.in_field(field), "");
}

#[test]
fn a_type_that_is_written_differently_does_not_show_a_password() {
    let (mut page, field) = page_with_input(&[("type", "password"), ("value", "secret")]);
    page.in_field(field);
    for kind in ["PASSWORD", "Password", " password", "passwort", ""] {
        page.set(field, "type", kind);
        page.read(field, |element| {
            let shown = element.text_input_data().unwrap().editor.raw_text();
            assert_eq!(shown, "••••••", "for type {kind:?}");
        });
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
    let body = page.inner().find_body_node().unwrap().id;
    for _ in 0..3 {
        let mut document = page.inner_mut();
        let mut mutator = document.mutate();
        mutator.remove_node(button);
        mutator.append_children(body, &[button]);
    }
    assert_eq!(page.label(button), "Send it");
    assert!(page.resolve_inner());
    let width = |page: &BlitzDocument| {
        let document = page.inner();
        let button = document.get_node(button).unwrap();
        button.final_layout().content_box_width()
    };
    assert!(width(&page) > 0.0, "the label takes up room");

    page.clear(button, "value");
    assert_eq!(page.label(button), "");
}

#[test]
fn a_checkbox_keeps_a_single_checked_attribute() {
    let (mut page, field) = page_with_input(&[("type", "text")]);
    page.set(field, "checked", "true");
    let is_checked = |it: &&Attribute| it.name.local == local_name!("checked");
    let count = |element: &ElementData| element.attrs().iter().filter(is_checked).count();
    assert_eq!(page.read(field, count), 1);
}
