use super::*;
use crate::blitz_document::BlitzDocument;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::{dom::Node, html::Parser};
use std::cell::RefCell;

fn registry() -> Rc<NodeRegistry> {
    Rc::new(NodeRegistry::new())
}

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

fn find_element_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    crate::js_v8::selectors::query::find_by_id(node, id)
}

#[test]
fn dispatcher_applies_append_child_and_marks_dirty() {
    let registry = registry();
    let parent = Node::element("div", Vec::new());
    let child = Node::element("span", Vec::new());

    let result = apply_dom_mutation(
        &registry,
        DomMutation::AppendChild {
            parent: &parent,
            child: &child,
        },
    );

    assert_eq!(result.kind, DomMutationKind::AppendChild);
    assert_eq!(parent.children().len(), 1);
    assert!(parent.children()[0] == child);
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_shows_an_appended_child() {
    let registry = registry();
    let dom = Parser::new("<html><body><div id='parent'></div></body></html>").parse_document();
    let parent = find_element_by_id(&dom, "parent").expect("parent should exist");
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
            .expect("render document should build"),
    ));
    registry.set_render_document(Some(render_doc.clone()));
    let child = Node::element("span", vec![Node::text("new")]);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::AppendChild {
            parent: &parent,
            child: &child,
        },
    );

    assert!(result.changed);
    let mut render_doc = render_doc.borrow_mut();
    render_doc.assert_same_when_rebuilt();
    assert!(render_doc.is_rendered(&child));
}

#[test]
fn dispatcher_shows_a_child_that_moves_between_parents() {
    let registry = registry();
    let dom = Parser::new(
        "<html><body><div id='a'><span id='m'>move</span></div><div id='b'></div></body></html>",
    )
    .parse_document();
    let from = find_element_by_id(&dom, "a").expect("source parent should exist");
    let to = find_element_by_id(&dom, "b").expect("target parent should exist");
    let moved = find_element_by_id(&dom, "m").expect("moved child should exist");
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
            .expect("render document should build"),
    ));
    registry.set_render_document(Some(render_doc.clone()));

    let result = apply_dom_mutation(
        &registry,
        DomMutation::AppendChild {
            parent: &to,
            child: &moved,
        },
    );

    assert!(result.changed);
    assert!(from.children().is_empty());
    assert!(to.children()[0] == moved);
    render_doc.borrow_mut().assert_same_when_rebuilt();
}

#[test]
fn dispatcher_applies_insert_before() {
    let registry = registry();
    let first = Node::element("first", Vec::new());
    let second = Node::element("second", Vec::new());
    let parent = Node::element("div", vec![second.clone()]);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::InsertBefore {
            parent: &parent,
            new_child: &first,
            ref_child: Some(&second),
        },
    );

    let children = parent.children();
    assert_eq!(result.kind, DomMutationKind::InsertBefore);
    assert!(children[0] == first);
    assert!(children[1] == second);
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_insert_before_document_fragment_preserves_order() {
    let registry = registry();
    let first = Node::element("first", Vec::new());
    let second = Node::element("second", Vec::new());
    let anchor = Node::element("anchor", Vec::new());
    let fragment = Node::document_fragment(vec![first.clone(), second.clone()]);
    let parent = Node::element("div", vec![anchor.clone()]);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::InsertBefore {
            parent: &parent,
            new_child: &fragment,
            ref_child: Some(&anchor),
        },
    );

    let children = parent.children();
    assert_eq!(result.kind, DomMutationKind::InsertBefore);
    assert_eq!(children.len(), 3);
    assert!(children[0] == first);
    assert!(children[1] == second);
    assert!(children[2] == anchor);
    assert!(fragment.children().is_empty());
}

#[test]
fn dispatcher_applies_remove_child() {
    let registry = registry();
    let child = Node::element("span", Vec::new());
    let parent = Node::element("div", vec![child.clone()]);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::RemoveChild {
            parent: &parent,
            child: &child,
        },
    );

    assert_eq!(result.kind, DomMutationKind::RemoveChild);
    assert!(parent.children().is_empty());
    assert!(child.parent().is_none());
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_applies_replace_child() {
    let registry = registry();
    let old_child = Node::element("old", Vec::new());
    let new_child = Node::element("new", Vec::new());
    let parent = Node::element("div", vec![old_child.clone()]);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::ReplaceChild {
            parent: &parent,
            new_child: &new_child,
            old_child: &old_child,
        },
    );

    let children = parent.children();
    assert_eq!(result.kind, DomMutationKind::ReplaceChild);
    assert_eq!(children.len(), 1);
    assert!(children[0] == new_child);
    assert!(old_child.parent().is_none());
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_applies_set_attribute_and_marks_dirty() {
    let registry = registry();
    let node = Node::element("div", Vec::new());

    let result = apply_dom_mutation(
        &registry,
        DomMutation::SetAttribute {
            node: &node,
            name: "data-state",
            value: "ready",
        },
    );

    assert_eq!(result.kind, DomMutationKind::SetAttribute);
    assert!(result.changed);
    assert_eq!(node.attribute("data-state").as_deref(), Some("ready"));
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_applies_remove_attribute_and_marks_dirty() {
    let registry = registry();
    let node = Node::element_with_attributes(
        "div",
        std::collections::BTreeMap::from([("data-state".to_string(), "ready".to_string())]),
        Vec::new(),
    );

    let result = apply_dom_mutation(
        &registry,
        DomMutation::RemoveAttribute {
            node: &node,
            name: "data-state",
        },
    );

    assert_eq!(result.kind, DomMutationKind::RemoveAttribute);
    assert!(result.changed);
    assert!(!node.has_attribute("data-state"));
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_attribute_mutation_ignores_non_elements() {
    let registry = registry();
    let node = Node::text("hello");

    let result = apply_dom_mutation(
        &registry,
        DomMutation::SetAttribute {
            node: &node,
            name: "data-state",
            value: "ready",
        },
    );

    assert_eq!(result.kind, DomMutationKind::SetAttribute);
    assert!(!result.changed);
    assert!(!registry.has_dirty_bits());
}

#[test]
fn dispatcher_removing_absent_attribute_reports_unchanged_and_clean() {
    let registry = registry();
    let node = Node::element("div", Vec::new());

    let result = apply_dom_mutation(
        &registry,
        DomMutation::RemoveAttribute {
            node: &node,
            name: "data-missing",
        },
    );

    assert_eq!(result.kind, DomMutationKind::RemoveAttribute);
    assert!(!result.changed);
    assert!(!registry.has_dirty_bits());
}

#[test]
fn observers_hear_of_changes_to_a_page_whose_renderer_broke_off() {
    let identity = test_identity();
    let render_dom = crate::html::Parser::new("<html><body><div id='parent'></div></body></html>")
        .parse_document();
    let render_doc = Rc::new(RefCell::new(
        crate::blitz_document::BlitzDocument::try_from_dom(&render_dom, None, &identity, 800, 600)
            .expect("render document should build"),
    ));
    let mut runtime =
        crate::js_v8::V8Runtime::with_render_document(render_dom.clone(), Some(render_doc.clone()));
    let registry = runtime.registry.clone();

    let node = Node::element("div", Vec::new());
    render_doc.borrow().break_off();
    let parent = find_element_by_id(&render_dom, "parent").unwrap();
    crate::dom::edit::append_child(&parent, &node).unwrap();

    runtime
        .eval_to_string(
            r#"(() => {
                const target = document.getElementById('parent').firstChild;
                globalThis.__mo = new MutationObserver(() => {});
                globalThis.__mo.observe(target, { attributes: true });
                return 'ok';
            })()"#,
        )
        .unwrap();

    let result = apply_dom_mutation(
        &registry,
        DomMutation::SetAttribute {
            node: &node,
            name: "data-state",
            value: "ready",
        },
    );

    assert_eq!(result.kind, DomMutationKind::SetAttribute);
    assert!(result.changed);
    assert_eq!(
        runtime.eval_to_string("globalThis.__mo.takeRecords().map(r => r.attributeName).join(',')"),
        Ok("data-state".into())
    );
    let mut render_doc = render_doc.borrow_mut();
    render_doc.assert_same_when_rebuilt();
    assert!(render_doc.is_rendered(&node));
    assert_eq!(node.attribute("data-state").as_deref(), Some("ready"));
}
