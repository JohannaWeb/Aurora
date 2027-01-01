//! Script and the renderer work on the same nodes: what the one changes, the
//! other shows.

use crate::dom::{Node, NodePtr, edit};
use crate::identity::{Capabilities, Identity, IdentityKind};

use std::collections::BTreeMap;

use super::text_fields::ShownText;
use super::{BlitzDocument, LayoutMetrics};

pub(super) fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

pub(super) fn attr(name: &str, value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(name.to_string(), value.to_string())])
}

pub(super) fn document_with_body_children(children: Vec<NodePtr>) -> NodePtr {
    Node::document(vec![Node::element(
        "html",
        vec![
            Node::element("head", Vec::new()),
            Node::element("body", children),
        ],
    )])
}

fn shown(document: &NodePtr) -> BlitzDocument {
    BlitzDocument::try_from_dom(document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build")
}

/// A node, and where its box is if it has one.
type PlacedNode = (NodePtr, Option<[f32; 4]>);

impl BlitzDocument {
    fn placed_nodes(&self) -> Vec<PlacedNode> {
        let root = self.inner().root_node().id;
        let root = self.dom_node_for_blitz_id(root).unwrap();
        let place = |node: NodePtr| {
            let metrics = self.dom_node_layout_metrics(&node);
            let place = metrics.map(|it| [it.x, it.y, it.width, it.height]);
            (node, place)
        };
        root.subtree_with_shadow_trees().map(place).collect()
    }

    /// Has the renderer break off in the middle of a change.
    pub(crate) fn break_off(&self) {
        self.page.break_off();
        assert!(self.page.is_damaged());
    }

    /// The boxes followed every change if they are where they would be had the
    /// page looked like this from the start. Nodes stay the same either way.
    pub(crate) fn assert_same_when_rebuilt(&mut self) {
        assert!(self.ensure_resolved());
        let before = self.placed_nodes();
        let (width, height) = self.viewport_size;
        assert!(self.rebuild(width, height));
        assert_eq!(before, self.placed_nodes());
    }
}

#[test]
fn changes_to_nodes_are_shown() {
    let text = Node::text("old");
    let item = Node::element_with_attributes("p", attr("id", "item"), vec![text.clone()]);
    let document = document_with_body_children(vec![item.clone()]);
    let mut page = shown(&document);
    page.assert_same_when_rebuilt();

    let appended = Node::element("div", vec![Node::text("new")]);
    let body = item.parent().unwrap();
    edit::append_child(&body, &appended).unwrap();
    assert!(page.needs_repaint());
    page.assert_same_when_rebuilt();
    assert!(page.is_rendered(&appended));

    edit::set_attribute(&item, "style", "height: 70px".into()).unwrap();
    page.assert_same_when_rebuilt();
    assert_eq!(page.dom_node_layout_metrics(&item).unwrap().height, 70.0);
    edit::remove_attribute(&item, "style").unwrap();
    page.assert_same_when_rebuilt();
    assert!(page.dom_node_layout_metrics(&item).unwrap().height < 70.0);

    edit::set_text(&text, "several words\nof text".into()).unwrap();
    page.assert_same_when_rebuilt();

    edit::remove_child(&body, &appended).unwrap();
    page.assert_same_when_rebuilt();
    assert!(!page.is_rendered(&appended));
    assert_eq!(appended.subtree_text(), "new");
}

#[test]
fn nothing_is_drawn_again_for_nodes_that_are_not_shown() {
    let item = Node::element("p", Vec::new());
    let document = document_with_body_children(vec![item.clone()]);
    let mut page = shown(&document);
    assert!(page.ensure_resolved());

    let loose = item.new_html_element("div", BTreeMap::new());
    edit::append_child(&loose, &item.new_text("x")).unwrap();
    edit::set_attribute(&loose, "class", "a".into()).unwrap();
    assert!(!page.needs_repaint());
    edit::append_child(&item, &loose).unwrap();
    assert!(page.needs_repaint());
}

#[test]
fn a_link_can_change_while_its_stylesheet_loads() {
    let mut attributes = attr("rel", "stylesheet");
    attributes.insert("href".into(), "/a.css".into());
    attributes.insert("data-stale".into(), "1".into());
    let link = Node::element_with_attributes("link", attributes, Vec::new());
    let document = document_with_body_children(vec![link.clone()]);
    // Nobody answers there, so the stylesheet stays on its way
    let base_url = Some("http://127.0.0.1:9/");
    let mut page =
        BlitzDocument::try_from_dom(&document, base_url, &test_identity(), 800, 600).unwrap();

    edit::remove_attribute(&link, "data-stale").unwrap();
    edit::set_attribute(&link, "href", "/b.css".into()).unwrap();
    edit::remove_attribute(&link, "href").unwrap();
    edit::set_attribute(&link, "href", "/c.css".into()).unwrap();
    assert!(!page.page.is_damaged());
    assert!(page.ensure_resolved());
    assert_eq!(link.attribute("href").as_deref(), Some("/c.css"));
    assert!(!link.has_attribute("data-stale"));
}

#[test]
fn a_shadow_root_hides_the_children_that_have_no_slot() {
    let light = Node::element("p", vec![Node::text("light")]);
    let host = Node::element("div", vec![light.clone()]);
    let document = document_with_body_children(vec![host.clone()]);
    let mut page = shown(&document);
    assert!(page.is_rendered(&light));
    assert!(page.ensure_resolved());
    assert!(page.dom_node_client_rect(&light).unwrap().height > 0.0);

    let inside = Node::element("strong", vec![Node::text("shadow")]);
    let shadow_root = Node::document_fragment(vec![inside.clone()]);
    edit::attach_shadow(&host, &shadow_root);
    page.assert_same_when_rebuilt();
    assert!(!page.is_rendered(&light));
    let nothing = Some(LayoutMetrics::default());
    assert_eq!(page.dom_node_client_rect(&light), nothing);
    assert_eq!(page.dom_node_layout_metrics(&light), nothing);
    assert!(page.is_rendered(&inside));
    assert_eq!(host.children(), std::slice::from_ref(&light));
    assert!(host.shadow_root().unwrap() == shadow_root);
}

#[test]
fn replaced_children_are_no_longer_shown() {
    let in_shadow = Node::element("b", Vec::new());
    let host = Node::element("x-host", vec![Node::text("old")]);
    let shadow_root = Node::document_fragment(vec![in_shadow.clone()]);
    edit::attach_shadow(&host, &shadow_root);
    let parent = Node::element("p", vec![host.clone()]);
    let document = document_with_body_children(vec![parent.clone()]);
    let mut page = shown(&document);
    assert!(page.blitz_node_id_for_dom(&in_shadow).is_some());

    let new_child = Node::element("span", Vec::new());
    edit::replace_children(&parent, vec![new_child.clone()]).unwrap();
    for gone in [&host, &shadow_root, &in_shadow] {
        assert!(page.blitz_node_id_for_dom(gone).is_none());
    }
    assert!(page.blitz_node_id_for_dom(&new_child).is_some());
    page.assert_same_when_rebuilt();

    // They are still there for script, and can come back
    edit::append_child(&new_child, &host).unwrap();
    assert!(page.blitz_node_id_for_dom(&in_shadow).is_some());
    page.assert_same_when_rebuilt();
}

#[test]
fn a_page_survives_a_renderer_that_breaks_off() {
    let item = Node::element("p", vec![Node::text("x")]);
    let document = document_with_body_children(vec![item.clone()]);
    let mut page = shown(&document);
    page.break_off();

    // Script goes on meanwhile
    let late = item.new_html_element("div", BTreeMap::new());
    edit::set_attribute(&late, "style", "height: 40px".into()).unwrap();
    edit::append_child(&item.parent().unwrap(), &late).unwrap();

    assert!(page.ensure_resolved());
    assert!(!page.page.is_damaged());
    assert_eq!(page.dom_node_layout_metrics(&late).unwrap().height, 40.0);
    page.assert_same_when_rebuilt();
}

#[test]
fn typed_text_and_the_scroll_position_outlive_a_rebuild() {
    let field = Node::element_with_attributes("input", attr("value", "markup"), Vec::new());
    let tall = Node::element_with_attributes("div", attr("style", "height: 5000px"), Vec::new());
    let document = document_with_body_children(vec![field.clone(), tall]);
    let mut page = shown(&document);
    let typed = ShownText {
        text: "typed".into(),
        anchor: 1,
        focus: 3,
    };
    page.show_text_field(&field, typed);
    page.set_scroll_y(700.0);
    for _ in 0..2 {
        page.break_off();
        assert!(page.ensure_resolved());
        assert!(!page.page.is_damaged());
        assert_eq!(page.viewport_scroll_y(), 700.0);
        let id = page.blitz_node_id_for_dom(&field).unwrap();
        let document = page.inner();
        let element = document.get_node(id).unwrap().element_data().unwrap();
        let editor = &element.text_input_data().unwrap().editor;
        assert_eq!(editor.raw_text(), "typed");
        let selection = editor.raw_selection();
        let ends = (selection.anchor().index(), selection.focus().index());
        assert_eq!(ends, (1, 3));
    }
    // Script sees the markup, as before
    assert_eq!(field.attribute("value").as_deref(), Some("markup"));
}

/// Blitz goes on with its own work when a change is over. After a panic in the
/// middle of one, another there would end the process.
#[test]
fn a_panic_in_the_middle_of_a_change_is_only_one() {
    let item = Node::element("p", vec![Node::text("x")]);
    let document = document_with_body_children(vec![item.clone()]);
    let mut page = shown(&document);
    let id = page.blitz_node_id_for_dom(&item).unwrap();
    let changed = super::catch_stylo_panic("testing", || {
        let mut nodes = page.inner_mut();
        let mut mutator = nodes.mutate();
        let name = markup5ever::QualName::new(None, markup5ever::ns!(html), "title".into());
        let title = mutator.create_element(name, Vec::new());
        mutator.append_children(id, &[title]);
        mutator.remove_and_drop_node(title);
        panic!("in the middle");
    });
    assert!(changed.is_none());
    assert!(page.rebuild(800, 600));
    page.assert_same_when_rebuilt();
}

#[test]
fn controls_can_be_taken_out_and_put_back() {
    for kind in ["file", "submit", "checkbox", "text"] {
        let control = Node::element_with_attributes("input", attr("type", kind), Vec::new());
        let holder = Node::element("div", vec![control.clone()]);
        let document = document_with_body_children(vec![holder.clone()]);
        let mut page = shown(&document);
        let body = holder.parent().unwrap();
        page.assert_same_when_rebuilt();

        edit::append_child(&body, &control).unwrap();
        page.assert_same_when_rebuilt();
        edit::remove_child(&body, &control).unwrap();
        edit::append_child(&holder, &control).unwrap();
        page.assert_same_when_rebuilt();
        edit::append_child(&body, &holder).unwrap();
        page.assert_same_when_rebuilt();
        assert!(!page.page.is_damaged());
        assert!(control.children().is_empty() && control.shadow_root().is_none());
    }
}

#[test]
fn only_the_document_of_a_page_can_be_shown() {
    let item = Node::element("p", Vec::new());
    let document = document_with_body_children(vec![item.clone()]);
    for node in [&item, &item.new_fragment()] {
        assert!(BlitzDocument::try_from_dom(node, None, &test_identity(), 800, 600).is_none());
    }
    assert!(item.parent().is_some());
    assert!(shown(&document).is_rendered(&item));
}

#[test]
fn a_password_is_masked_before_anyone_types() {
    let mut attributes = attr("type", "password");
    attributes.insert("value".into(), "sécret".into());
    let field = Node::element_with_attributes("input", attributes, Vec::new());
    let document = document_with_body_children(vec![field.clone()]);
    let mut page = shown(&document);
    let mut text = || {
        assert!(page.ensure_resolved());
        let id = page.blitz_node_id_for_dom(&field).unwrap();
        let document = page.inner();
        let element = document.get_node(id).unwrap().element_data().unwrap();
        let input = element.text_input_data().unwrap();
        input.editor.raw_text().to_owned()
    };
    assert_eq!(text(), "••••••");

    edit::set_attribute(&field, "value", "other".into()).unwrap();
    assert_eq!(text(), "•••••");

    // A button that shows the password changes the type.
    edit::set_attribute(&field, "type", "text".into()).unwrap();
    assert_eq!(text(), "other");
    edit::set_attribute(&field, "type", "password".into()).unwrap();
    assert_eq!(text(), "•••••");
    edit::remove_attribute(&field, "type").unwrap();
    assert_eq!(text(), "other");
}
