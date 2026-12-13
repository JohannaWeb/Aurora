use blitz_dom::NodeId;

#[cfg(debug_assertions)]
use crate::dom::set_parent;
use crate::dom::{Node, NodePtr};
use crate::identity::{Capabilities, Identity, IdentityKind};

use std::collections::BTreeMap;

use super::BlitzDocument;
#[cfg(debug_assertions)]
use super::attrs::blitz_attrs_to_map;
use super::mapping::{
    MirrorMutationFailure, MirrorMutationResult, legacy_node_key, remove_blitz_subtree_mapping,
};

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

#[cfg(debug_assertions)] // only used by debug-only mirror tests
fn body_from_document(document: &NodePtr) -> NodePtr {
    let Node::Document { children, .. } = &*document.borrow() else {
        panic!("expected document node");
    };
    let html = children.first().expect("document should have html").clone();
    let Node::Element(html_el) = &*html.borrow() else {
        panic!("expected html element");
    };
    html_el
        .children
        .iter()
        .find(|child| matches!(&*child.borrow(), Node::Element(el) if el.tag_name == "body"))
        .expect("document should have body")
        .clone()
}

pub(super) fn document_with_body_children(children: Vec<NodePtr>) -> NodePtr {
    let document = Node::document(vec![Node::element(
        "html",
        vec![
            Node::element("head", Vec::new()),
            Node::element("body", children),
        ],
    )]);
    crate::dom::reparent_subtree(&document);
    document
}

#[cfg(debug_assertions)]
#[test]
fn debug_mirror_integrity_accepts_initial_dom_snapshot() {
    let document = document_with_body_children(vec![Node::element_with_attributes(
        "p",
        attr("data-role", "greeting"),
        vec![Node::text("hello")],
    )]);

    let blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    blitz_doc.validate_mirror_integrity().unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn debug_mirror_integrity_accepts_synced_dom_mutations() {
    let text = Node::text("old");
    let item = Node::element_with_attributes("p", attr("id", "item"), vec![text.clone()]);
    let document = document_with_body_children(vec![item.clone()]);
    let body = body_from_document(&document);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    let appended = Node::element("span", vec![Node::text("new")]);
    if let Node::Element(body_el) = &mut *body.borrow_mut() {
        body_el.children.push(appended.clone());
    }
    set_parent(&appended, &body);
    assert!(blitz_doc.sync_append_child(&body, &appended));
    blitz_doc.validate_mirror_integrity().unwrap();

    if let Node::Element(item_el) = &mut *item.borrow_mut() {
        item_el
            .attributes
            .insert("data-state".to_string(), "ready".to_string());
    }
    assert!(blitz_doc.sync_set_attribute(&item, "data-state", "ready"));
    blitz_doc.validate_mirror_integrity().unwrap();

    if let Node::Text(text_node) = &mut *text.borrow_mut() {
        text_node.content = "updated".to_string();
    }
    assert!(blitz_doc.sync_text_node(&text, "updated"));
    blitz_doc.validate_mirror_integrity().unwrap();

    if let Node::Element(body_el) = &mut *body.borrow_mut() {
        body_el
            .children
            .retain(|child| !std::rc::Rc::ptr_eq(child, &appended));
    }
    crate::dom::clear_parent(&appended);
    assert!(blitz_doc.sync_remove_child(&appended));
    blitz_doc.validate_mirror_integrity().unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn sync_all_attributes_diffs_add_update_and_remove() {
    // Regression: `sync_all_attributes` used to clear every attribute and
    // re-add it. Clearing `href` on a `<link>` whose stylesheet had not
    // finished loading panicked inside blitz-dom (`unload_stylesheet`),
    // forcing a snapshot rebuild on every Polymer attribute re-stamp. The
    // diffing path must keep unchanged/updated attributes as in-place sets
    // and only clear attributes that the DOM actually dropped.
    let mut starting = BTreeMap::new();
    starting.insert("rel".to_string(), "stylesheet".to_string());
    starting.insert("href".to_string(), "/a.css".to_string());
    starting.insert("data-stale".to_string(), "1".to_string());
    let link = Node::element_with_attributes("link", starting, Vec::new());
    let document = document_with_body_children(vec![link.clone()]);
    // A real base URL lets the `<link href>` resolve; the fetch is async so
    // the stylesheet's `special_data` stays unloaded — exactly the window
    // where a blanket clear of `href` would panic in `unload_stylesheet`.
    let mut blitz_doc = BlitzDocument::try_from_dom(
        &document,
        Some("https://example.com/"),
        &test_identity(),
        800,
        600,
    )
    .expect("Blitz document should build");

    // Polymer-style re-stamp: keep `rel`, change `href`, drop `data-stale`,
    // add `data-fresh`.
    if let Node::Element(link_el) = &mut *link.borrow_mut() {
        link_el.attributes.remove("data-stale");
        link_el
            .attributes
            .insert("href".to_string(), "/b.css".to_string());
        link_el
            .attributes
            .insert("data-fresh".to_string(), "1".to_string());
    }
    assert!(blitz_doc.sync_all_attributes(&link));
    blitz_doc.validate_mirror_integrity().unwrap();

    let node_id = blitz_doc
        .blitz_node_id_for_dom(&link)
        .expect("link should be mapped");
    let element = blitz_doc.inner.get_node(node_id).unwrap();
    let blitz_attrs = blitz_attrs_to_map(element.data.downcast_element().unwrap());
    assert_eq!(
        blitz_attrs.get("rel").map(String::as_str),
        Some("stylesheet")
    );
    assert_eq!(blitz_attrs.get("href").map(String::as_str), Some("/b.css"));
    assert_eq!(blitz_attrs.get("data-fresh").map(String::as_str), Some("1"));
    assert!(!blitz_attrs.contains_key("data-stale"));
}

#[cfg(debug_assertions)]
#[test]
fn debug_mirror_integrity_accepts_synced_shadow_root() {
    let host = Node::element("x-host", Vec::new());
    let document = document_with_body_children(vec![host.clone()]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    let shadow_root =
        Node::document_fragment(vec![Node::element("span", vec![Node::text("shadow")])]);
    if let Node::Element(host_el) = &mut *host.borrow_mut() {
        host_el.shadow_root = Some(shadow_root.clone());
    }
    set_parent(&shadow_root, &host);
    crate::dom::reparent_subtree(&shadow_root);

    assert!(blitz_doc.sync_attach_shadow_root(&host, &shadow_root, "open"));
    blitz_doc.validate_mirror_integrity().unwrap();
    assert!(blitz_doc.blitz_node_id_for_dom(&shadow_root).is_some());
}

#[cfg(debug_assertions)]
#[test]
fn sync_shadow_root_replaces_previously_mirrored_light_children() {
    let light = Node::element("span", vec![Node::text("light")]);
    let host = Node::element("x-host", vec![light.clone()]);
    let document = document_with_body_children(vec![host.clone()]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    assert!(blitz_doc.blitz_node_id_for_dom(&light).is_some());
    let shadow_root =
        Node::document_fragment(vec![Node::element("strong", vec![Node::text("shadow")])]);
    if let Node::Element(host_el) = &mut *host.borrow_mut() {
        host_el.shadow_root = Some(shadow_root.clone());
    }
    set_parent(&shadow_root, &host);
    crate::dom::reparent_subtree(&shadow_root);

    assert!(blitz_doc.sync_attach_shadow_root(&host, &shadow_root, "open"));
    blitz_doc.validate_mirror_integrity().unwrap();
    assert!(blitz_doc.blitz_node_id_for_dom(&light).is_none());
    assert!(blitz_doc.blitz_node_id_for_dom(&shadow_root).is_some());
}

#[cfg(debug_assertions)]
#[test]
fn initial_snapshot_uses_synthetic_container_for_existing_shadow_root() {
    let host = Node::element("x-host", Vec::new());
    let shadow_root =
        Node::document_fragment(vec![Node::element("span", vec![Node::text("shadow")])]);
    if let Node::Element(host_el) = &mut *host.borrow_mut() {
        host_el.shadow_root = Some(shadow_root.clone());
    }
    set_parent(&shadow_root, &host);
    crate::dom::reparent_subtree(&shadow_root);
    let document = document_with_body_children(vec![host]);

    let blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");
    blitz_doc.validate_mirror_integrity().unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn debug_mirror_integrity_reports_corrupt_reverse_mapping() {
    let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    let root_id = blitz_doc.inner.root_node().id;
    blitz_doc.blitz_to_legacy.remove(&root_id);

    let error = blitz_doc.validate_mirror_integrity().unwrap_err();
    assert_eq!(error.operation, "manual validation");
    assert_eq!(error.blitz_node, Some(root_id));
    assert!(
        error
            .message
            .contains("legacy_to_blitz entry has no reverse")
    );
}

#[test]
fn mirror_mutation_trace_records_monotonic_operation_ids() {
    let item = Node::element_with_attributes("p", attr("id", "item"), vec![Node::text("old")]);
    let document = document_with_body_children(vec![item.clone()]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    if let Node::Element(item_el) = &mut *item.borrow_mut() {
        item_el
            .attributes
            .insert("data-state".to_string(), "ready".to_string());
    }
    assert!(blitz_doc.sync_set_attribute(&item, "data-state", "ready"));
    let first = blitz_doc
        .last_mirror_mutation_trace()
        .expect("trace should be recorded")
        .clone();
    assert_eq!(first.op_id, 1);
    assert_eq!(first.op_name, "sync_set_attribute");
    assert_eq!(first.result, MirrorMutationResult::Succeeded);
    assert_eq!(first.failure, None);
    assert_eq!(first.legacy_node, Some(legacy_node_key(&item)));
    assert!(first.blitz_node.is_some());

    if let Node::Element(item_el) = &mut *item.borrow_mut() {
        item_el.attributes.remove("data-state");
    }
    assert!(blitz_doc.sync_remove_attribute(&item, "data-state"));
    let second = blitz_doc
        .last_mirror_mutation_trace()
        .expect("trace should be recorded");
    assert_eq!(second.op_id, first.op_id + 1);
    assert_eq!(second.op_name, "sync_remove_attribute");
    assert_eq!(second.result, MirrorMutationResult::Succeeded);
    assert_eq!(second.failure, None);
}

#[test]
fn mirror_mutation_trace_records_missing_mapping_failures() {
    let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");
    let orphan = Node::element("orphan", Vec::new());
    let child = Node::element("child", Vec::new());

    assert!(!blitz_doc.sync_append_child(&orphan, &child));
    let trace = blitz_doc
        .last_mirror_mutation_trace()
        .expect("failed sync should be traced");
    assert_eq!(trace.op_id, 1);
    assert_eq!(trace.op_name, "sync_append_child");
    assert_eq!(trace.result, MirrorMutationResult::Failed);
    assert_eq!(trace.failure, Some(MirrorMutationFailure::MissingMapping));
    assert_eq!(trace.parent, Some(legacy_node_key(&orphan)));
    assert_eq!(trace.child, Some(legacy_node_key(&child)));
    assert_eq!(trace.blitz_node, None);
}

#[test]
fn remove_blitz_subtree_mapping_removes_dom_subtree_recursively() {
    let removed_text = Node::text("old");
    let removed = Node::element("p", vec![removed_text.clone()]);
    let retained = Node::element("span", vec![Node::text("new")]);

    let mut legacy_to_blitz = BTreeMap::new();
    legacy_to_blitz.insert(legacy_node_key(&removed), NodeId::from_u64(2));
    legacy_to_blitz.insert(legacy_node_key(&removed_text), NodeId::from_u64(3));
    legacy_to_blitz.insert(legacy_node_key(&retained), NodeId::from_u64(4));

    let mut blitz_to_legacy = BTreeMap::new();
    blitz_to_legacy.insert(NodeId::from_u64(2), removed.clone());
    blitz_to_legacy.insert(NodeId::from_u64(3), removed_text.clone());
    blitz_to_legacy.insert(NodeId::from_u64(4), retained.clone());

    remove_blitz_subtree_mapping(
        NodeId::from_u64(2),
        &mut legacy_to_blitz,
        &mut blitz_to_legacy,
    );

    assert!(!legacy_to_blitz.contains_key(&legacy_node_key(&removed)));
    assert!(!legacy_to_blitz.contains_key(&legacy_node_key(&removed_text)));
    assert!(!blitz_to_legacy.contains_key(&NodeId::from_u64(2)));
    assert!(!blitz_to_legacy.contains_key(&NodeId::from_u64(3)));
    assert_eq!(
        legacy_to_blitz.get(&legacy_node_key(&retained)),
        Some(&NodeId::from_u64(4))
    );
    assert!(blitz_to_legacy.contains_key(&NodeId::from_u64(4)));
}
