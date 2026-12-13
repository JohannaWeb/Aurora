use super::WindowInput;
#[cfg(debug_assertions)]
use super::snapshot::{
    SnapshotRebuildThreshold, SnapshotRebuildThresholdMode, parse_snapshot_rebuild_threshold,
};
use crate::blitz_document::BlitzDocument;
use crate::css::Stylesheet;
use crate::dom::{Node, NodePtr};
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::layout::{LayoutTree, ViewportSize};
use crate::media::MediaCache;
use crate::render::SnapshotRebuildReason;
use crate::style::StyleTree;
use std::cell::RefCell;
#[cfg(debug_assertions)]
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

static WINDOW_INPUT_TEST_LOCK: Mutex<()> = Mutex::new(());

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

fn test_input() -> WindowInput {
    let dom = crate::html::Parser::new("<html><body><p id='item'>hello</p></body></html>")
        .parse_document();
    crate::dom::reparent_subtree(&dom);
    let identity = test_identity();
    let mut stylesheet = Stylesheet::from_dom(&dom, None, &identity);
    stylesheet.merge(Stylesheet::user_agent_stylesheet());
    let style_tree = StyleTree::from_dom(&dom, &stylesheet);
    let viewport = ViewportSize {
        width: 800.0,
        height: 600.0,
    };
    let layout = LayoutTree::from_style_tree_with_viewport(&style_tree, viewport);
    let blitz_doc = BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
        .map(|doc| Rc::new(RefCell::new(doc)));

    WindowInput {
        dom,
        stylesheet: Rc::new(RefCell::new(stylesheet)),
        base_url: None,
        identity,
        viewport: Rc::new(RefCell::new(viewport)),
        layout: Rc::new(RefCell::new(layout)),
        images: crate::ImageCache::default(),
        svgs: crate::SvgCache::default(),
        media: MediaCache::default(),
        runtime: None,
        blitz_doc,
        needs_reflow: false,
        blitz_snapshot_dirty: false,
        pending_snapshot_rebuild_reason: None,
        pending_snapshot_rebuild_source: None,
        snapshot_rebuild_count: 0,
        consecutive_snapshot_rebuilds: 0,
        last_snapshot_rebuild_reason: None,
        last_snapshot_rebuild_source: None,
        last_snapshot_rebuild_op_id: None,
        #[cfg(debug_assertions)]
        snapshot_rebuild_events: VecDeque::new(),
    }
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
fn snapshot_rebuild_accounting_records_reason_and_clears_pending_reason() {
    let _guard = WINDOW_INPUT_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut input = test_input();

    input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::PaintFailure);
    input.sync_blitz_snapshot(800, 600);

    assert!(!input.blitz_snapshot_dirty);
    assert_eq!(input.pending_snapshot_rebuild_reason, None);
    assert_eq!(input.pending_snapshot_rebuild_source, None);
    assert_eq!(input.snapshot_rebuild_count, 1);
    assert_eq!(input.consecutive_snapshot_rebuilds, 1);
    assert_eq!(
        input.last_snapshot_rebuild_reason,
        Some(SnapshotRebuildReason::PaintFailure)
    );
    assert!(
        input
            .last_snapshot_rebuild_source
            .as_deref()
            .is_some_and(|source| source.contains("src/window/input/tests.rs"))
    );
    assert_eq!(input.last_snapshot_rebuild_op_id, None);
}

#[test]
fn snapshot_rebuild_accounting_records_last_mirror_operation_id() {
    let _guard = WINDOW_INPUT_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut input = test_input();
    let item = find_element_by_id(&input.dom, "item").expect("fixture should have item");
    if let Node::Element(el) = &mut *item.borrow_mut() {
        el.attributes
            .insert("data-state".to_string(), "ready".to_string());
    }
    let blitz_doc = input
        .blitz_doc
        .as_ref()
        .expect("fixture should have Blitz document");
    assert!(
        blitz_doc
            .borrow_mut()
            .sync_set_attribute(&item, "data-state", "ready")
    );
    let expected_op_id = blitz_doc
        .borrow()
        .last_mirror_mutation_trace()
        .expect("sync should record mutation trace")
        .op_id;

    input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::ExplicitDirty);
    input.sync_blitz_snapshot(800, 600);

    assert_eq!(input.snapshot_rebuild_count, 1);
    assert_eq!(input.last_snapshot_rebuild_op_id, Some(expected_op_id));
    assert_eq!(
        input.last_snapshot_rebuild_reason,
        Some(SnapshotRebuildReason::ExplicitDirty)
    );
}

#[test]
fn mark_dirty_sets_explicit_snapshot_rebuild_reason() {
    let _guard = WINDOW_INPUT_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut input = test_input();

    input.mark_dirty();

    assert!(input.needs_reflow);
    assert!(input.blitz_snapshot_dirty);
    assert_eq!(
        input.pending_snapshot_rebuild_reason,
        Some(SnapshotRebuildReason::ExplicitDirty)
    );
}

#[cfg(debug_assertions)]
#[test]
fn snapshot_rebuild_threshold_parser_defaults_to_warn_at_ten() {
    assert_eq!(
        parse_snapshot_rebuild_threshold(None),
        Some(SnapshotRebuildThreshold {
            max_per_second: 10,
            mode: SnapshotRebuildThresholdMode::Warn,
        })
    );
}

#[cfg(debug_assertions)]
#[test]
fn snapshot_rebuild_threshold_parser_supports_panic_mode_and_disable() {
    assert_eq!(
        parse_snapshot_rebuild_threshold(Some("panic:2".to_string())),
        Some(SnapshotRebuildThreshold {
            max_per_second: 2,
            mode: SnapshotRebuildThresholdMode::Panic,
        })
    );
    assert_eq!(
        parse_snapshot_rebuild_threshold(Some("0".to_string())),
        None
    );
    assert_eq!(
        parse_snapshot_rebuild_threshold(Some("off".to_string())),
        None
    );
}

#[cfg(debug_assertions)]
#[test]
fn snapshot_rebuild_threshold_reports_when_rebuild_rate_exceeds_limit() {
    let _guard = WINDOW_INPUT_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut input = test_input();
    let threshold = SnapshotRebuildThreshold {
        max_per_second: 1,
        mode: SnapshotRebuildThresholdMode::Panic,
    };

    assert_eq!(
        input.debug_record_snapshot_rebuild_event(
            threshold,
            SnapshotRebuildReason::ExplicitDirty,
            Some(7),
        ),
        None
    );
    let message = input
        .debug_record_snapshot_rebuild_event(
            threshold,
            SnapshotRebuildReason::SyncOperationFailed,
            Some(7),
        )
        .expect("second rebuild inside one second should exceed threshold");

    assert!(message.contains("threshold=1"));
    assert!(message.contains("SyncOperationFailed"));
    assert!(message.contains("last_mirror_op_id=Some(7)"));
}
