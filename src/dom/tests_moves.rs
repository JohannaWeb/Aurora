use std::rc::Rc;

use super::change::{
    ChangeSet, DocumentNodeId, DomChange, DomError, MirrorError, RenderNodeId, RenderSink,
    WrapperId,
};
use super::{Node, NodePtr, edit, parent_ptr, reparent_subtree};

fn child_tags(parent: &NodePtr) -> Vec<String> {
    match &*parent.borrow() {
        Node::Element(el) => el
            .children
            .iter()
            .map(|c| match &*c.borrow() {
                Node::Element(e) => e.tag_name.clone(),
                Node::Text(t) => format!("#text({})", t.content),
                Node::Comment(c) => format!("#comment({})", c.content),
                Node::Document { .. } => "#document".to_string(),
                Node::Attr(a) => format!("#attr({})", a.attribute().name()),
            })
            .collect(),
        _ => Vec::new(),
    }
}

struct FailingSink {
    seen: usize,
}

impl RenderSink for FailingSink {
    fn apply_change(&mut self, _change: &DomChange) -> Result<(), MirrorError> {
        self.seen += 1;
        Err(MirrorError::SyncFailed)
    }
}

#[test]
fn self_insert_before_and_self_replace_child_preserve_order_and_parents() {
    let a = Node::element("a", Vec::new());
    let b = Node::element("b", Vec::new());
    let p = Node::element("div", vec![a.clone(), b.clone()]);
    reparent_subtree(&p);

    // insertBefore(a, a) keeps [a, b] and emits a ChangeSet without V8/GPU.
    let cs = edit::insert_before(&p, &a, Some(&a)).expect("self insertBefore");
    assert_eq!(child_tags(&p), vec!["a", "b"]);
    assert!(Rc::ptr_eq(&parent_ptr(&a).unwrap(), &p));
    assert_eq!(cs.changes().len(), 1);

    // replaceChild(a, a) keeps [a, b] and preserves parent link.
    let cs = edit::replace_child(&p, &a, &a).expect("self replaceChild");
    assert_eq!(child_tags(&p), vec!["a", "b"]);
    assert!(Rc::ptr_eq(&parent_ptr(&a).unwrap(), &p));
    assert!(matches!(
        cs.changes(),
        [
            DomChange::ChildRemoved { parent, .. },
            DomChange::ChildInserted { previous_parent: None, .. }
        ] if Rc::ptr_eq(parent, &p)
    ));

    // replaceChild(b, a) removes a and moves b into a's slot -> [b].
    edit::replace_child(&p, &b, &a).expect("sibling replaceChild");
    assert_eq!(child_tags(&p), vec!["b"]);
    assert!(parent_ptr(&a).is_none());
    assert!(Rc::ptr_eq(&parent_ptr(&b).unwrap(), &p));
}

#[test]
fn fragment_insertion_replace_children_and_hierarchy_validation() {
    let a = Node::element("a", Vec::new());
    let b = Node::element("b", Vec::new());
    let c = Node::element("c", Vec::new());
    let p = Node::element("div", vec![a.clone()]);
    reparent_subtree(&p);

    // Inserting a DocumentFragment moves its children and empties the fragment.
    let frag = Node::element("#document-fragment", vec![b.clone(), c.clone()]);
    reparent_subtree(&frag);
    let cs = edit::insert_before(&p, &frag, Some(&a)).expect("fragment insert");
    assert_eq!(child_tags(&p), vec!["b", "c", "a"]);
    assert!(child_tags(&frag).is_empty());
    assert_eq!(cs.changes().len(), 2);

    // Ancestor cycle is rejected before mutating tree.
    assert_eq!(
        edit::append_child(&b, &p).unwrap_err(),
        DomError::HierarchyRequest
    );
    assert_eq!(child_tags(&p), vec!["b", "c", "a"]);

    // replaceChildren detaches old children and attaches new ones cleanly.
    let d = Node::element("d", Vec::new());
    let cs = edit::replace_children(&p, vec![d.clone()]).expect("replaceChildren");
    assert_eq!(child_tags(&p), vec!["d"]);
    assert!(parent_ptr(&a).is_none());
    assert!(parent_ptr(&b).is_none());
    assert!(parent_ptr(&c).is_none());
    assert!(Rc::ptr_eq(&parent_ptr(&d).unwrap(), &p));
    assert!(matches!(
        cs.changes(),
        [DomChange::ChildrenReplaced { removed, inserted, .. }]
            if removed.len() == 3 && inserted.len() == 1
    ));
}

#[test]
fn render_sink_failure_does_not_undo_committed_dom_edit() {
    let p = Node::element("div", Vec::new());
    let child = Node::element("span", Vec::new());
    let changes: ChangeSet = edit::append_child(&p, &child).expect("logical append");

    let mut sink = FailingSink { seen: 0 };
    assert_eq!(
        sink.apply_change_set(&changes),
        Err(MirrorError::SyncFailed)
    );
    assert_eq!(sink.seen, 1);
    // Logical DOM retains the committed edit even though the mirror failed.
    assert_eq!(child_tags(&p), vec!["span"]);
    assert!(Rc::ptr_eq(&parent_ptr(&child).unwrap(), &p));
}

#[test]
fn attribute_text_edits_and_scoped_identity_newtypes() {
    let el = Node::element("div", Vec::new());
    let text = Node::text("before".to_string());
    assert_ne!(
        DocumentNodeId::from_ptr(&el),
        DocumentNodeId::from_ptr(&text)
    );
    assert_eq!(WrapperId::new(7).raw(), 7);

    let stale = RenderNodeId::new(1, 42);
    assert_eq!(stale.raw_if_current(1), Some(42));
    assert_eq!(stale.raw_if_current(2), None);

    let cs = edit::set_attribute(&el, "id".to_string(), "hero".to_string()).unwrap();
    assert!(matches!(
        cs.changes(),
        [DomChange::AttributeSet {
            old_value: None,
            ..
        }]
    ));
    let rem = edit::remove_attribute(&el, "missing").unwrap();
    assert!(rem.is_empty());
    let rem_id = edit::remove_attribute(&el, "id").unwrap();
    assert!(matches!(
        rem_id.changes(),
        [DomChange::AttributeRemoved { old_value: Some(old), .. }] if old == "hero"
    ));
    assert_ne!(MirrorError::MissingMapping, MirrorError::SyncFailed);

    let tcs = edit::set_text(&text, "after".to_string()).unwrap();
    assert!(matches!(
        tcs.changes(),
        [DomChange::TextChanged { old_value, new_value, .. }]
            if old_value == "before" && new_value == "after"
    ));
}
