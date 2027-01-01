use super::edit::DomError;
use super::{Node, NodeKind, NodePtr, edit};

fn child_tags(parent: &NodePtr) -> Vec<String> {
    let tag = |child: &NodePtr| {
        let data = child.read_data(str::to_string).unwrap_or_default();
        match child.kind() {
            NodeKind::Element => child.read_name(|name| name.local.to_string()).unwrap(),
            NodeKind::Text => format!("#text({data})"),
            NodeKind::Comment => format!("#comment({data})"),
            kind => format!("{kind:?}"),
        }
    };
    parent.children().iter().map(tag).collect()
}

#[test]
fn self_insert_before_and_self_replace_child_preserve_order_and_parents() {
    let a = Node::element("a", Vec::new());
    let b = Node::element("b", Vec::new());
    let p = Node::element("div", vec![a.clone(), b.clone()]);

    // insertBefore(a, a) keeps [a, b].
    edit::insert_before(&p, &a, Some(&a)).expect("self insertBefore");
    assert_eq!(child_tags(&p), vec!["a", "b"]);
    assert!(a.parent().unwrap() == p);

    // replaceChild(a, a) keeps [a, b] and preserves parent link.
    edit::replace_child(&p, &a, &a).expect("self replaceChild");
    assert_eq!(child_tags(&p), vec!["a", "b"]);
    assert!(a.parent().unwrap() == p);

    // replaceChild(b, a) removes a and moves b into a's slot -> [b].
    edit::replace_child(&p, &b, &a).expect("sibling replaceChild");
    assert_eq!(child_tags(&p), vec!["b"]);
    assert!(a.parent().is_none());
    assert!(b.parent().unwrap() == p);
}

#[test]
fn fragment_insertion_replace_children_and_hierarchy_validation() {
    let a = Node::element("a", Vec::new());
    let b = Node::element("b", Vec::new());
    let c = Node::element("c", Vec::new());
    let p = Node::element("div", vec![a.clone()]);

    // Inserting a DocumentFragment moves its children and empties the fragment.
    let frag = Node::document_fragment(vec![b.clone(), c.clone()]);
    edit::insert_before(&p, &frag, Some(&a)).expect("fragment insert");
    assert_eq!(child_tags(&p), vec!["b", "c", "a"]);
    assert!(child_tags(&frag).is_empty());

    // Ancestor cycle is rejected before mutating tree.
    assert_eq!(
        edit::append_child(&b, &p).unwrap_err(),
        DomError::HierarchyRequest
    );
    assert_eq!(child_tags(&p), vec!["b", "c", "a"]);

    // replaceChildren detaches old children and attaches new ones cleanly.
    let d = Node::element("d", Vec::new());
    edit::replace_children(&p, vec![d.clone()]).expect("replaceChildren");
    assert_eq!(child_tags(&p), vec!["d"]);
    assert!(a.parent().is_none());
    assert!(b.parent().is_none());
    assert!(c.parent().is_none());
    assert!(d.parent().unwrap() == p);
}

#[test]
fn edits_of_attributes_and_text_say_what_was_there() {
    let el = Node::element("div", Vec::new());
    let text = Node::text("before".to_string());

    assert_eq!(edit::set_attribute(&el, "id", "hero".into()), Ok(None));
    let old = Some("hero".to_string());
    assert_eq!(edit::set_attribute(&el, "id", "villain".into()), Ok(old));
    assert_eq!(edit::remove_attribute(&el, "missing"), Ok(None));
    let old = Some("villain".to_string());
    assert_eq!(edit::remove_attribute(&el, "id"), Ok(old));

    assert_eq!(edit::set_text(&text, "after".into()), Ok("before".into()));
    assert_eq!(text.text().as_deref(), Some("after"));
    let not_supported = Err(edit::DomError::NotSupported);
    assert_eq!(edit::set_text(&el, "x".into()), not_supported);
}

#[test]
fn fragments_are_nodes_of_their_own_kind() {
    let fragment = Node::document_fragment(vec![Node::text("a"), Node::element("b", Vec::new())]);
    assert_eq!(fragment.kind(), NodeKind::Fragment);
    assert_eq!(fragment.name(), None);
    assert!(edit::set_attribute(&fragment, "id", "x".into()).is_err());
    assert_eq!(child_tags(&fragment), vec!["#text(a)", "b"]);
    assert!(fragment.children()[0].parent().unwrap() == fragment);

    // An element can have any name without being one
    let same = Node::document_fragment(vec![Node::text("a"), Node::element("b", Vec::new())]);
    assert!(same.is_equal_node(&fragment));
    let element = Node::element("#document-fragment", same.children());
    assert_eq!(element.kind(), NodeKind::Element);
    assert!(!element.is_equal_node(&fragment));

    // It knows the template it belongs to, which doesn't have it as a child
    let template = Node::element("template", Vec::new());
    let contents = edit::template_contents(&template).unwrap();
    assert_eq!(contents.kind(), NodeKind::Fragment);
    assert!(contents.parent().unwrap() == template);
    assert!(child_tags(&template).is_empty());
}
