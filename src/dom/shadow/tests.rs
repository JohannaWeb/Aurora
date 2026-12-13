use super::*;

fn backend() -> SyntheticShadowTreeBackend {
    SyntheticShadowTreeBackend
}

#[test]
fn attach_shadow_links_root_to_host_and_is_idempotent() {
    let host = Node::element("my-el", Vec::new());

    let root = backend().attach_shadow(&host, "open");

    // The fragment is recorded as the host's shadow root and parented to it.
    assert!(backend().is_shadow_root(&root));
    let host_ref = host.borrow();
    let Node::Element(el) = &*host_ref else {
        panic!("expected element host");
    };
    assert!(
        el.shadow_root
            .as_ref()
            .is_some_and(|sr| Rc::ptr_eq(sr, &root))
    );
    drop(host_ref);
    assert!(parent_ptr(&root).is_some_and(|p| Rc::ptr_eq(&p, &host)));

    // A second attach returns the same root rather than replacing it.
    let root_again = backend().attach_shadow(&host, "open");
    assert!(Rc::ptr_eq(&root, &root_again));
}

#[test]
fn append_shadow_child_populates_root_and_parents_child() {
    let host = Node::element("my-el", Vec::new());
    let root = backend().attach_shadow(&host, "open");
    let child = Node::element("span", Vec::new());

    backend().append_shadow_child(&root, &child);

    let root_ref = root.borrow();
    let Node::Element(el) = &*root_ref else {
        panic!("expected fragment");
    };
    assert_eq!(el.children.len(), 1);
    assert!(Rc::ptr_eq(&el.children[0], &child));
    drop(root_ref);
    assert!(parent_ptr(&child).is_some_and(|p| Rc::ptr_eq(&p, &root)));
    // The child is now inside a shadow tree.
    assert!(backend().is_in_shadow_tree(&child));
}

#[test]
fn host_for_shadow_root_resolves_only_for_roots() {
    let host = Node::element("my-el", Vec::new());
    let root = backend().attach_shadow(&host, "open");
    assert!(
        backend()
            .host_for_shadow_root(&root)
            .is_some_and(|h| Rc::ptr_eq(&h, &host))
    );

    // A plain detached fragment is not a shadow root.
    let stray = Node::document_fragment(Vec::new());
    assert!(backend().host_for_shadow_root(&stray).is_none());
    assert!(!backend().is_shadow_root(&stray));
    assert!(!backend().is_in_shadow_tree(&host));
}

#[test]
fn nearest_shadow_root_walks_up_to_enclosing_root() {
    let host = Node::element("my-el", Vec::new());
    let root = backend().attach_shadow(&host, "open");
    let mid = Node::element("div", Vec::new());
    let leaf = Node::element("span", Vec::new());
    backend().append_shadow_child(&root, &mid);
    if let Node::Element(el) = &mut *mid.borrow_mut() {
        el.children.push(leaf.clone());
    }
    set_parent(&leaf, &mid);

    assert!(
        backend()
            .nearest_shadow_root(&leaf)
            .is_some_and(|r| Rc::ptr_eq(&r, &root))
    );
    assert!(
        backend()
            .nearest_shadow_root(&root)
            .is_some_and(|r| Rc::ptr_eq(&r, &root))
    );
    // A light-DOM node outside any shadow tree has none.
    assert!(backend().nearest_shadow_root(&host).is_none());
}

#[test]
fn composed_children_returns_shadow_root_as_sole_child_of_host() {
    let light = Node::element("p", Vec::new());
    let host = Node::element("my-el", vec![light.clone()]);
    let root = backend().attach_shadow(&host, "open");

    let composed = backend().composed_children(&host);
    assert_eq!(composed.len(), 1);
    assert!(Rc::ptr_eq(&composed[0], &root));

    // A host without a shadow root composes to just its light children.
    let plain = Node::element("div", vec![Node::element("b", Vec::new())]);
    assert_eq!(backend().composed_children(&plain).len(), 1);
}

#[test]
fn composed_children_uses_fallback_content_for_empty_slot() {
    let host = Node::element("my-el", Vec::new());
    let root = backend().attach_shadow(&host, "open");
    let slot = Node::element(
        "slot",
        vec![Node::element("span", vec![Node::text("fallback")])],
    );
    backend().append_shadow_child(&root, &slot);

    let composed = backend().composed_children(&root);
    assert_eq!(composed.len(), 1);
    let Node::Element(el) = &*composed[0].borrow() else {
        panic!("expected fallback element");
    };
    assert_eq!(el.tag_name, "span");
    assert_eq!(el.children.len(), 1);
}

/// Build an element carrying a single attribute (`name`/`slot`).
fn element_with_attr(tag: &str, attr: &str, value: &str) -> NodePtr {
    let mut attrs = std::collections::BTreeMap::new();
    attrs.insert(attr.to_string(), value.to_string());
    Node::element_with_attributes(tag, attrs, Vec::new())
}

#[test]
fn distribute_slots_routes_named_and_default_slottables() {
    // Shadow tree: a default slot and a named "footer" slot.
    let default_slot = Node::element("slot", Vec::new());
    let footer_slot = element_with_attr("slot", "name", "footer");

    // Light children: a plain child (default), a `slot="footer"` child, and
    // a text node (always the default slot).
    let plain = Node::element("p", Vec::new());
    let footer_child = element_with_attr("span", "slot", "footer");
    let text = Node::text("hi");
    let host = Node::element(
        "my-el",
        vec![plain.clone(), footer_child.clone(), text.clone()],
    );
    let root = backend().attach_shadow(&host, "open");
    backend().append_shadow_child(&root, &default_slot);
    backend().append_shadow_child(&root, &footer_slot);

    backend().distribute_slots(&host);

    let default_assigned = backend().assigned_nodes(&default_slot);
    assert_eq!(default_assigned.len(), 2);
    assert!(Rc::ptr_eq(&default_assigned[0], &plain));
    assert!(Rc::ptr_eq(&default_assigned[1], &text));

    let footer_assigned = backend().assigned_nodes(&footer_slot);
    assert_eq!(footer_assigned.len(), 1);
    assert!(Rc::ptr_eq(&footer_assigned[0], &footer_child));
}

#[test]
fn distribute_slots_treats_empty_slot_attr_as_default() {
    // A child with an explicit `slot=""` targets the default (unnamed) slot,
    // exactly as a missing `slot` attribute does.
    let default_slot = Node::element("slot", Vec::new());
    let child = element_with_attr("span", "slot", "");
    let host = Node::element("my-el", vec![child.clone()]);
    let root = backend().attach_shadow(&host, "open");
    backend().append_shadow_child(&root, &default_slot);

    backend().distribute_slots(&host);

    let assigned = backend().assigned_nodes(&default_slot);
    assert_eq!(assigned.len(), 1);
    assert!(Rc::ptr_eq(&assigned[0], &child));
}

#[test]
fn composed_children_flattens_nested_empty_slots() {
    let host = Node::element("my-el", Vec::new());
    let root = backend().attach_shadow(&host, "open");
    let nested = Node::element("slot", vec![Node::text("nested-fallback")]);
    let outer = Node::element("slot", vec![nested.clone()]);
    backend().append_shadow_child(&root, &outer);

    let composed = backend().composed_children(&root);
    assert_eq!(composed.len(), 1);
    let Node::Text(text) = &*composed[0].borrow() else {
        panic!("expected nested fallback text");
    };
    assert_eq!(text.content, "nested-fallback");
}
