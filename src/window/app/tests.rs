use super::render::LastGoodSceneState;
use super::{AuroraApp, PendingNavigation};
use crate::blitz_document::PaintResult;
use crate::fetch::FetchedDocument;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::render::{SnapshotRebuildReason, ViewportSize};
use crate::text_edit::TextEdit;
use crate::window::input::WindowInput;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use vello::Scene;
use vello::kurbo::{Affine, Rect};
use vello::peniko::{Color, Fill};

fn scene_with_rect() -> Scene {
    let mut scene = Scene::new();
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::BLACK,
        None,
        &Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    scene
}

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

pub(in crate::window) fn test_input() -> WindowInput {
    let dom = crate::html::Parser::new("<html><body><p id='item'>hello</p></body></html>")
        .parse_document();
    let identity = test_identity();
    let viewport = ViewportSize {
        width: 800.0,
        height: 600.0,
    };

    WindowInput {
        dom,
        base_url: None,
        identity,
        viewport: Rc::new(RefCell::new(viewport)),
        runtime: None,
        blitz_doc: None,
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
        snapshot_rebuild_events: std::collections::VecDeque::new(),
    }
}

#[test]
fn last_good_scene_records_successful_paint() {
    let mut state = LastGoodSceneState::default();
    let scene = scene_with_rect();
    let painted_at = Instant::now();

    state.record_successful_paint(&scene, 800, 540, painted_at);

    assert!(state.last_good_scene.is_some());
    assert_eq!(state.last_good_scene_size, Some((800, 540)));
    assert_eq!(state.last_successful_paint_time, Some(painted_at));
    assert_eq!(state.consecutive_paint_failures, 0);
}

#[test]
fn recoverable_failure_preserves_matching_last_good_scene() {
    let mut state = LastGoodSceneState::default();
    let scene = scene_with_rect();
    state.record_successful_paint(&scene, 800, 540, Instant::now());
    let mut failed_scene = Scene::new();

    let result =
        state.finish_failed_paint(PaintResult::FailedRecoverable, &mut failed_scene, 800, 540);

    assert_eq!(result, PaintResult::PreservedLastGoodFrame);
    assert_eq!(state.consecutive_paint_failures, 1);
    assert_eq!(
        failed_scene.encoding().n_paths,
        scene.encoding().n_paths,
        "preserved scene should replace the failed frame"
    );
}

#[test]
fn recoverable_failure_without_matching_size_clears_failed_scene() {
    let mut state = LastGoodSceneState::default();
    state.record_successful_paint(&scene_with_rect(), 800, 540, Instant::now());
    let mut failed_scene = scene_with_rect();

    let result =
        state.finish_failed_paint(PaintResult::FailedRecoverable, &mut failed_scene, 1024, 700);

    assert_eq!(result, PaintResult::FailedRecoverable);
    assert_eq!(state.consecutive_paint_failures, 1);
    assert_eq!(failed_scene.encoding().n_paths, 0);
}

#[test]
fn unhealthy_failure_does_not_preserve_last_good_scene() {
    let mut state = LastGoodSceneState::default();
    state.record_successful_paint(&scene_with_rect(), 800, 540, Instant::now());
    let mut failed_scene = scene_with_rect();

    let result =
        state.finish_failed_paint(PaintResult::FailedUnhealthy, &mut failed_scene, 800, 540);

    assert_eq!(result, PaintResult::FailedUnhealthy);
    assert_eq!(state.consecutive_paint_failures, 1);
    assert_eq!(failed_scene.encoding().n_paths, 0);
}

#[test]
fn open_new_tab_appends_and_activates() {
    let mut app = AuroraApp::new(test_input());
    assert_eq!(app.tabs.len(), 1);

    app.open_new_tab();

    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.active, 1);
    // The new tab shows the built-in new-tab page, not the first tab's DOM.
    assert!(app.input().base_url.is_none());
    // ...with the address bar focused and empty, ready for typing.
    assert_eq!(app.url_edit, Some(TextEdit::default()));
}

#[test]
fn switching_tabs_drops_an_in_progress_url_edit() {
    let mut app = AuroraApp::new(test_input());
    app.open_new_tab();
    app.url_edit = Some(TextEdit::new("example.co"));

    app.activate_tab(0);

    assert!(app.url_edit.is_none());
}

#[test]
fn close_tab_left_of_active_keeps_active_page() {
    let mut app = AuroraApp::new(test_input());
    app.open_new_tab();
    app.open_new_tab();
    assert_eq!(app.active, 2);

    assert!(app.close_tab(0));

    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.active, 1, "active index shifts down with the removal");
}

#[test]
fn close_active_tab_falls_through_to_right_neighbour_or_last() {
    let mut app = AuroraApp::new(test_input());
    app.open_new_tab();
    app.open_new_tab();

    // Close the middle tab while it is active.
    app.activate_tab(1);
    assert!(app.close_tab(1));
    assert_eq!(app.active, 1, "right neighbour takes the slot");

    // Close the last tab while it is active.
    assert!(app.close_tab(1));
    assert_eq!(app.active, 0);
}

#[test]
fn closing_the_only_tab_signals_exit() {
    let mut app = AuroraApp::new(test_input());
    assert!(!app.close_tab(0));
    assert!(app.tabs.is_empty());
}

#[test]
fn cycle_tab_wraps_in_both_directions() {
    let mut app = AuroraApp::new(test_input());
    app.open_new_tab();
    app.open_new_tab();
    app.activate_tab(2);

    app.cycle_tab(false);
    assert_eq!(app.active, 0, "forward cycle wraps to the first tab");
    app.cycle_tab(true);
    assert_eq!(app.active, 2, "backward cycle wraps to the last tab");
}

#[test]
fn recoverable_content_paint_failure_preserves_scene_and_schedules_recovery() {
    let mut app = AuroraApp::new(test_input());
    let scene = scene_with_rect();
    app.tab_mut()
        .frame_cache
        .record_successful_paint(&scene, 800, 540, Instant::now());
    let mut failed_scene = Scene::new();

    let result = app.handle_content_paint_failure(
        PaintResult::FailedRecoverable,
        &mut failed_scene,
        800,
        540,
    );

    assert_eq!(result, PaintResult::PreservedLastGoodFrame);
    assert_eq!(failed_scene.encoding().n_paths, scene.encoding().n_paths);
    assert!(app.input().blitz_snapshot_dirty);
    assert!(app.input().needs_reflow);
    assert_eq!(
        app.input().pending_snapshot_rebuild_reason,
        Some(SnapshotRebuildReason::PaintFailure)
    );
}

fn fetched(url: &str, html: &str) -> FetchedDocument {
    FetchedDocument {
        url: url.to_string(),
        html: html.to_string(),
    }
}

/// Answers one request with `answer`. Returns the server's origin.
fn serve_once(answer: String) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let _ = stream.write_all(answer.as_bytes());
    });
    origin
}

#[test]
fn a_page_belongs_to_the_site_that_a_redirect_led_to() {
    let html = "<title>There</title>";
    let length = html.len();
    let there = serve_once(format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{html}"
    ));
    let here = serve_once(format!(
        "HTTP/1.1 302 Found\r\nlocation: {there}/page\r\n\
         content-length: 0\r\nconnection: close\r\n\r\n"
    ));

    let mut app = AuroraApp::new(test_input());
    app.tab_mut().history.push(&here);
    app.begin_navigation(&format!("{here}/#part"), 0.0);
    let start = std::time::Instant::now();
    while !app.poll_pending_navigation() {
        assert!(start.elapsed().as_secs() < 10, "no page");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let page = format!("{there}/page#part");
    assert_eq!(app.input().base_url.as_ref(), Some(&page));
    assert_eq!(app.input().display_url(), page);
    let runtime = app.input_mut().runtime.as_mut().unwrap();
    assert_eq!(runtime.document_url(), Some(page.clone()));
    // Coming back to it doesn't go through the redirect again.
    app.tab_mut().history.push("https://next.test/");
    let entry = app.tab_mut().history.traverse(-1).cloned();
    assert_eq!(entry.map(|entry| entry.url), Some(page));
}

#[test]
fn async_navigation_discards_stale_response_and_preserves_document_on_failure() {
    let mut app = AuroraApp::new(test_input());
    let original_url = app.input().base_url.clone();

    // 1. Navigation failure preserves the previous document.
    let (tx_err, rx_err) = std::sync::mpsc::channel();
    app.tab_mut().nav_generation = 1;
    app.tab_mut().pending_navigation = Some(PendingNavigation {
        generation: 1,
        url: "https://broken.test/".to_string(),
        scroll_y: 42.0,
        receiver: rx_err,
    });
    tx_err.send(Err("connection refused".to_string())).unwrap();
    assert!(!app.poll_pending_navigation());
    assert_eq!(app.input().base_url, original_url);
    assert!(app.tab().pending_navigation.is_none());

    // 2. Stale response whose generation lags behind nav_generation is ignored.
    let (tx_stale, rx_stale) = std::sync::mpsc::channel();
    app.tab_mut().nav_generation = 3;
    app.tab_mut().pending_navigation = Some(PendingNavigation {
        generation: 2,
        url: "https://stale.test/".to_string(),
        scroll_y: 10.0,
        receiver: rx_stale,
    });
    tx_stale
        .send(Ok(fetched(
            "https://stale.test/",
            "<html><body>stale</body></html>",
        )))
        .unwrap();
    assert!(!app.poll_pending_navigation());
    assert_eq!(app.input().base_url, original_url);

    // 3. Matching generation commits on the owning thread and restores scroll_y.
    let (tx_ok, rx_ok) = std::sync::mpsc::channel();
    app.tab_mut().nav_generation = 4;
    app.tab_mut().pending_navigation = Some(PendingNavigation {
        generation: 4,
        url: "https://fresh.test/page".to_string(),
        scroll_y: 120.0,
        receiver: rx_ok,
    });
    tx_ok
        .send(Ok(fetched(
            "https://fresh.test/page",
            "<html><head><title>Fresh</title></head><body>ok</body></html>",
        )))
        .unwrap();
    assert!(app.poll_pending_navigation());
    assert_eq!(
        app.input().base_url.as_deref(),
        Some("https://fresh.test/page")
    );
    assert_eq!(app.tab().scroll_y, 120.0);

    // 4. Closing a tab while a background navigation is still in flight drops cleanly.
    app.open_new_tab();
    let (tx_live, rx_live) = std::sync::mpsc::channel();
    app.tab_mut().nav_generation = 1;
    app.tab_mut().pending_navigation = Some(PendingNavigation {
        generation: 1,
        url: "https://slow.test/".to_string(),
        scroll_y: 0.0,
        receiver: rx_live,
    });
    assert!(app.close_tab(1));
    assert!(tx_live.send(Ok(fetched("https://slow.test/", ""))).is_err());
}
