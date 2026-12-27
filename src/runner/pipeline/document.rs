use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::identity::Identity;
use crate::render::{SnapshotRebuildReason, ViewportSize};
use std::cell::RefCell;
use std::rc::Rc;

use super::pump::BootPump;
use super::scripts::run_scripts;

/// Shared document builder used by both initial startup (`run_browser`) and
/// in-tab navigation (`WindowInput::commit_html`) so script execution, parent
/// linking, and layout setup follow one exact order.
pub(crate) fn build_document(
    html: &str,
    base_url: Option<String>,
    identity: Identity,
    viewport: ViewportSize,
    chrome_height: f32,
    boot: BootPump,
) -> crate::window::WindowInput {
    // `Parser::parse_document` links parent back-pointers once per document.
    let dom = Parser::new(html).parse_document();

    let content_viewport = ViewportSize {
        width: viewport.width,
        height: (viewport.height - chrome_height).max(1.0),
    };
    let content_w = content_viewport.width as u32;
    let content_h = content_viewport.height as u32;

    // Build the live renderer document before script execution and share it
    // with V8 so DOM mutations apply directly to Blitz as they happen.
    let blitz_doc =
        BlitzDocument::try_from_dom(&dom, base_url.as_deref(), &identity, content_w, content_h)
            .map(|doc| Rc::new(RefCell::new(doc)));

    let mut runtime = run_scripts(
        &dom,
        base_url.as_deref(),
        &identity,
        blitz_doc.clone(),
        boot,
    );

    if let Some(runtime) = runtime.as_mut() {
        runtime.set_render_document(blitz_doc.clone());
        runtime.clear_dirty_bits();
    }

    let missing_blitz = blitz_doc.is_none();
    let mut window_input = crate::window::WindowInput {
        dom,
        base_url,
        identity,
        viewport: Rc::new(RefCell::new(viewport)),
        runtime,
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
        snapshot_rebuild_events: std::collections::VecDeque::new(),
    };
    if missing_blitz {
        window_input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::InitialLoad);
    }

    window_input
}
