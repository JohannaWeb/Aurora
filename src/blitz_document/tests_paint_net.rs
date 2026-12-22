use vello::Scene;

use crate::dom::{Node, NodePtr};
use crate::fetch::Initiator;
use crate::identity::Identity;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::net::request_bytes;
use super::paint::catch_stylo_panic;
use super::tests_layout::{laid_out, styled_document};
use super::tests_mirror::{attr, document_with_body_children, test_identity};
use super::{BlitzDocument, MAX_CONSECUTIVE_PANICS, PaintResult};

fn styled_div(style: &str) -> NodePtr {
    Node::element_with_attributes("div", attr("style", style), Vec::new())
}

#[test]
fn catch_stylo_panic_repairs_leaked_layout_thread_state() {
    use style::thread_state::{self, ThreadState};

    // Model `resolve_stylist`: it enters the LAYOUT thread-state, then the
    // style traversal panics (stylo#387) before the matching `exit`.
    let result: Option<()> = catch_stylo_panic("test traversal", || {
        thread_state::enter(ThreadState::LAYOUT);
        panic!("simulated stylo#387 traversal panic");
    });
    assert!(result.is_none());

    // Without the repair the leaked LAYOUT flag would wedge every later
    // resolve at `thread_state::enter`'s re-entry assertion. Confirm it is
    // cleared and a fresh enter/exit cycle succeeds.
    assert!(!thread_state::get().intersects(ThreadState::LAYOUT));
    thread_state::enter(ThreadState::LAYOUT);
    thread_state::exit(ThreadState::LAYOUT);
}

#[test]
fn scrolling_paints_content_below_the_first_screen() {
    let document = document_with_body_children(vec![
        styled_div("height:5000px"),
        styled_div("height:100px;background:red"),
    ]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");
    let mut draws_at = |y: f64| {
        let mut scene = Scene::new();
        blitz_doc.set_scroll_y(y);
        assert_eq!(
            blitz_doc.paint_to_scene(&mut scene, 800, 600),
            PaintResult::PaintedCurrentFrame
        );
        scene.encoding().draw_tags.len()
    };

    let top = draws_at(0.0);
    assert!(draws_at(4800.0) > top, "the box in view is painted");
    assert_eq!(draws_at(0.0), top);
}

#[test]
fn fixed_boxes_stay_in_the_viewport_when_it_scrolls() {
    // Nested, so the fixed box is hoisted to the root element; with and
    // without a z-index, which paint through different paths.
    for z_index in ["auto", "1"] {
        let header = Node::element_with_attributes(
            "div",
            attr(
                "style",
                &format!(
                    "position:fixed;top:0;left:0;width:100px;height:50px;background:red;z-index:{z_index}"
                ),
            ),
            Vec::new(),
        );
        let document = document_with_body_children(vec![Node::element(
            "div",
            vec![header.clone(), styled_div("height:5000px")],
        )]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");
        let mut draws_at = |y: f64| {
            let mut scene = Scene::new();
            blitz_doc.set_scroll_y(y);
            assert_eq!(
                blitz_doc.paint_to_scene(&mut scene, 800, 600),
                PaintResult::PaintedCurrentFrame
            );
            scene.encoding().draw_tags.len()
        };

        let top = draws_at(0.0);
        assert_eq!(
            draws_at(3000.0),
            top,
            "z-index {z_index}: the fixed box is painted"
        );
        // Hit testing takes document coordinates, like the window's clicks.
        let hit = blitz_doc.hit_test_dom_node(10.0, 3010.0);
        assert!(
            hit.is_some_and(|node| Rc::ptr_eq(&node, &header)),
            "z-index {z_index}: the fixed box is hit"
        );
    }
}

#[test]
fn paint_to_scene_reports_painted_current_frame_on_success() {
    let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");
    let mut scene = Scene::new();

    assert_eq!(
        blitz_doc.paint_to_scene(&mut scene, 800, 600),
        PaintResult::PaintedCurrentFrame
    );
}

#[test]
fn paint_failure_state_distinguishes_recoverable_from_unhealthy() {
    let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
    let mut blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");

    assert_eq!(
        blitz_doc.finish_paint_attempt("test", false),
        PaintResult::FailedRecoverable
    );

    for _ in 1..MAX_CONSECUTIVE_PANICS {
        let _ = blitz_doc.finish_paint_attempt("test", false);
    }
    assert_eq!(
        blitz_doc.paint_failure_result("test"),
        PaintResult::FailedUnhealthy
    );
    assert!(!blitz_doc.healthy);

    assert_eq!(
        blitz_doc.finish_paint_attempt("test", true),
        PaintResult::PaintedCurrentFrame
    );
    assert!(blitz_doc.healthy);
    assert_eq!(blitz_doc.consecutive_panics, 0);
}

#[test]
fn request_bytes_retries_after_failure_and_coalesces_in_flight_per_profile() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let retry_hits = Arc::new(AtomicUsize::new(0));
    let coalesce_hits = Arc::new(AtomicUsize::new(0));
    let retry_hits_srv = Arc::clone(&retry_hits);
    let coalesce_hits_srv = Arc::clone(&coalesce_hits);

    let server = std::thread::spawn(move || {
        let mut workers = Vec::new();
        // Expect: 2 requests to /flaky + 2 requests to /coalesce (1 per profile).
        for stream in listener.incoming().take(4) {
            let mut stream = stream.expect("accept");
            let retry_hits_srv = Arc::clone(&retry_hits_srv);
            let coalesce_hits_srv = Arc::clone(&coalesce_hits_srv);
            workers.push(std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut hdr = String::new();
                    if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr == "\r\n" {
                        break;
                    }
                }
                if line.contains("/flaky") {
                    let n = retry_hits_srv.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        let _ = stream.write_all(
                            b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 3\r\ncache-control: no-store\r\nconnection: close\r\n\r\nerr",
                        );
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncache-control: no-store\r\nconnection: close\r\n\r\nok",
                        );
                    }
                } else {
                    coalesce_hits_srv.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(80));
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 6\r\ncache-control: no-store\r\nconnection: close\r\n\r\nshared",
                    );
                }
            }));
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let caps = crate::identity::Capabilities::all();
    let id_a = Identity::new(
        "did:aurora:profile-a".to_string(),
        "a".to_string(),
        crate::identity::IdentityKind::Human,
        caps.clone(),
    );
    let id_b = Identity::new(
        "did:aurora:profile-b".to_string(),
        "b".to_string(),
        crate::identity::IdentityKind::Human,
        caps,
    );

    // 1. First request fails (500), second request retries and succeeds (200).
    let flaky_url = format!("http://127.0.0.1:{port}/flaky");
    let (tx1, rx1) = mpsc::channel();
    request_bytes(
        flaky_url.clone(),
        Initiator::user(),
        &id_a,
        Box::new(move |b, ok| {
            let _ = tx1.send((b, ok));
        }),
    );
    let (b1, ok1) = rx1.recv_timeout(Duration::from_secs(5)).expect("first");
    assert!(!ok1);
    assert!(b1.is_empty());

    let (tx2, rx2) = mpsc::channel();
    request_bytes(
        flaky_url,
        Initiator::user(),
        &id_a,
        Box::new(move |b, ok| {
            let _ = tx2.send((b, ok));
        }),
    );
    let (b2, ok2) = rx2.recv_timeout(Duration::from_secs(5)).expect("retry");
    assert!(ok2);
    assert_eq!(b2.as_ref(), b"ok");
    assert_eq!(retry_hits.load(Ordering::SeqCst), 2);

    // 2. Two simultaneous requests for profile A coalesce into 1 upstream hit,
    //    while profile B gets its own upstream hit (no cross-profile coalescing).
    let coalesce_url = format!("http://127.0.0.1:{port}/coalesce");
    let (txa1, rxa1) = mpsc::channel();
    let (txa2, rxa2) = mpsc::channel();
    let (txb, rxb) = mpsc::channel();
    request_bytes(
        coalesce_url.clone(),
        Initiator::user(),
        &id_a,
        Box::new(move |b, ok| {
            let _ = txa1.send((b, ok));
        }),
    );
    request_bytes(
        coalesce_url.clone(),
        Initiator::user(),
        &id_a,
        Box::new(move |b, ok| {
            let _ = txa2.send((b, ok));
        }),
    );
    request_bytes(
        coalesce_url,
        Initiator::user(),
        &id_b,
        Box::new(move |b, ok| {
            let _ = txb.send((b, ok));
        }),
    );

    for rx in [rxa1, rxa2, rxb] {
        let (bytes, ok) = rx.recv_timeout(Duration::from_secs(5)).expect("coalesced");
        assert!(ok);
        assert_eq!(bytes.as_ref(), b"shared");
    }
    assert_eq!(coalesce_hits.load(Ordering::SeqCst), 2);
    server.join().expect("server done");
}

#[test]
fn idle_redraw_and_unchanged_viewport_add_no_layout_generation() {
    let mut blitz_doc = laid_out(&styled_document(
        "body{margin:0} div{height:20px}",
        vec![Node::element("div", Vec::new())],
    ));
    let gen_after_load = blitz_doc.layout_generation();
    let mut scene = Scene::new();
    assert_eq!(
        blitz_doc.paint_to_scene(&mut scene, 800, 600),
        PaintResult::PaintedCurrentFrame
    );
    assert_eq!(blitz_doc.layout_generation(), gen_after_load);

    // Same viewport dimensions must be a no-op and add no layout generation.
    assert!(blitz_doc.set_viewport(800, 600));
    assert!(blitz_doc.ensure_resolved());
    assert_eq!(
        blitz_doc.paint_to_scene(&mut scene, 800, 600),
        PaintResult::PaintedCurrentFrame
    );
    assert_eq!(blitz_doc.layout_generation(), gen_after_load);

    // Changing viewport dimensions triggers exactly one resolve.
    assert!(blitz_doc.set_viewport(1024, 600));
    assert_eq!(
        blitz_doc.paint_to_scene(&mut scene, 1024, 600),
        PaintResult::PaintedCurrentFrame
    );
    assert_eq!(blitz_doc.layout_generation(), gen_after_load + 1);
}
