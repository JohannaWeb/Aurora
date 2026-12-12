use super::*;
use crate::blitz_document::{BlitzDocument, MirrorMutationResult};
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::render::SnapshotRebuildReason;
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

fn element_children(node: &NodePtr) -> Vec<NodePtr> {
    let Node::Element(el) = &*node.borrow() else {
        panic!("expected element");
    };
    el.children.clone()
}

fn find_element_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    match &*node.borrow() {
        Node::Element(el) if el.attributes.get("id").is_some_and(|value| value == id) => {
            Some(node.clone())
        }
        Node::Element(el) => el
            .children
            .iter()
            .find_map(|child| find_element_by_id(child, id)),
        Node::Document { children, .. } => children
            .iter()
            .find_map(|child| find_element_by_id(child, id)),
        Node::Text(_) | Node::Comment(_) => None,
    }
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
    assert!(result.render_synced);
    assert_eq!(element_children(&parent).len(), 1);
    assert!(Rc::ptr_eq(&element_children(&parent)[0], &child));
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_append_child_keeps_render_mirror_valid() {
    let registry = registry();
    let dom = Parser::new("<html><body><div id='parent'></div></body></html>").parse_document();
    crate::dom::reparent_subtree(&dom);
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

    assert!(result.render_synced);
    assert_eq!(registry.take_snapshot_rebuild_reason(), None);
    let trace = render_doc
        .borrow()
        .last_mirror_mutation_trace()
        .expect("append should record a mirror trace")
        .clone();
    assert_eq!(trace.op_name, "sync_insert_before");
    assert_eq!(trace.result, MirrorMutationResult::Succeeded);
}

#[test]
fn dispatcher_append_child_moves_render_mirror_between_parents() {
    let registry = registry();
    let dom = Parser::new(
        "<html><body><div id='a'><span id='m'>move</span></div><div id='b'></div></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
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

    assert!(result.render_synced);
    assert!(element_children(&from).is_empty());
    assert!(Rc::ptr_eq(&element_children(&to)[0], &moved));
    assert_eq!(registry.take_snapshot_rebuild_reason(), None);
    render_doc
        .borrow()
        .validate_mirror_integrity()
        .expect("move should leave the render mirror valid");
}

#[test]
fn dispatcher_applies_insert_before() {
    let registry = registry();
    let first = Node::element("first", Vec::new());
    let second = Node::element("second", Vec::new());
    let parent = Node::element("div", vec![second.clone()]);
    crate::dom::reparent_subtree(&parent);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::InsertBefore {
            parent: &parent,
            new_child: &first,
            ref_child: Some(&second),
        },
    );

    let children = element_children(&parent);
    assert_eq!(result.kind, DomMutationKind::InsertBefore);
    assert!(Rc::ptr_eq(&children[0], &first));
    assert!(Rc::ptr_eq(&children[1], &second));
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
    crate::dom::reparent_subtree(&parent);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::InsertBefore {
            parent: &parent,
            new_child: &fragment,
            ref_child: Some(&anchor),
        },
    );

    let children = element_children(&parent);
    assert_eq!(result.kind, DomMutationKind::InsertBefore);
    assert_eq!(children.len(), 3);
    assert!(Rc::ptr_eq(&children[0], &first));
    assert!(Rc::ptr_eq(&children[1], &second));
    assert!(Rc::ptr_eq(&children[2], &anchor));
    assert!(element_children(&fragment).is_empty());
}

#[test]
fn dispatcher_applies_remove_child() {
    let registry = registry();
    let child = Node::element("span", Vec::new());
    let parent = Node::element("div", vec![child.clone()]);
    crate::dom::reparent_subtree(&parent);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::RemoveChild {
            parent: &parent,
            child: &child,
        },
    );

    assert_eq!(result.kind, DomMutationKind::RemoveChild);
    assert!(element_children(&parent).is_empty());
    assert!(crate::dom::parent_ptr(&child).is_none());
    assert!(registry.has_dirty_bits());
}

#[test]
fn dispatcher_applies_replace_child() {
    let registry = registry();
    let old_child = Node::element("old", Vec::new());
    let new_child = Node::element("new", Vec::new());
    let parent = Node::element("div", vec![old_child.clone()]);
    crate::dom::reparent_subtree(&parent);

    let result = apply_dom_mutation(
        &registry,
        DomMutation::ReplaceChild {
            parent: &parent,
            new_child: &new_child,
            old_child: &old_child,
        },
    );

    let children = element_children(&parent);
    assert_eq!(result.kind, DomMutationKind::ReplaceChild);
    assert_eq!(children.len(), 1);
    assert!(Rc::ptr_eq(&children[0], &new_child));
    assert!(crate::dom::parent_ptr(&old_child).is_none());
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

    let Node::Element(el) = &*node.borrow() else {
        panic!("expected element");
    };
    assert_eq!(result.kind, DomMutationKind::SetAttribute);
    assert!(result.changed);
    assert_eq!(
        el.attributes.get("data-state").map(String::as_str),
        Some("ready")
    );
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

    let Node::Element(el) = &*node.borrow() else {
        panic!("expected element");
    };
    assert_eq!(result.kind, DomMutationKind::RemoveAttribute);
    assert!(result.changed);
    assert!(!el.attributes.contains_key("data-state"));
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
    assert!(result.render_synced);
    assert!(!registry.has_dirty_bits());
}

#[test]
fn dispatcher_schedules_rebuild_when_render_sync_fails_and_still_notifies_observer() {
    let identity = test_identity();
    let render_dom =
        crate::html::Parser::new("<html><body><div id='parent'></div></body></html>")
            .parse_document();
    crate::dom::reparent_subtree(&render_dom);
    let render_doc = Rc::new(RefCell::new(
        crate::blitz_document::BlitzDocument::try_from_dom(
            &render_dom,
            None,
            &identity,
            800,
            600,
        )
        .expect("render document should build"),
    ));
    let mut runtime =
        crate::js_v8::V8Runtime::with_render_document(render_dom.clone(), Some(render_doc));
    let registry = runtime.registry.clone();

    let node = Node::element("div", Vec::new());
    // Attach directly without syncing the mirror to simulate a missing mapping on a connected node.
    let parent = find_element_by_id(&render_dom, "parent").unwrap();
    append_child_ptr(&parent, &node);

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
    assert!(!result.render_synced);
    assert_eq!(
        registry.take_snapshot_rebuild_reason(),
        Some(SnapshotRebuildReason::SyncOperationFailed)
    );
    // Observer still receives the DOM change even though mirror sync failed.
    assert_eq!(
        runtime.eval_to_string("globalThis.__mo.takeRecords().map(r => r.attributeName).join(',')"),
        Ok("data-state".into())
    );
    // Full rebuild recovery restores mirror integrity with the committed attribute intact.
    let recovered = Rc::new(RefCell::new(
        crate::blitz_document::BlitzDocument::try_from_dom(&render_dom, None, &identity, 800, 600)
            .expect("recovered render document should build"),
    ));
    registry.set_render_document(Some(recovered.clone()));
    recovered
        .borrow()
        .validate_mirror_integrity()
        .expect("recovered mirror must be valid");
}
