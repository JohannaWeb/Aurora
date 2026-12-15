use crate::blitz_document::BlitzDocument;
use crate::css::Stylesheet;
use crate::html::Parser;
use crate::identity::Identity;
use crate::layout::{LayoutTree, ViewportSize};
use crate::render::SnapshotRebuildReason;
use crate::runner::images::{load_images, load_svgs};
use crate::style::StyleTree;
use std::cell::RefCell;
use std::env;
use std::rc::Rc;

use super::pump::BootPump;
use super::scripts::run_scripts;

/// Result of constructing a complete document session (DOM, Blitz mirror,
/// script execution, stylesheet, and optional legacy layout caches).
pub(crate) struct BuiltDocument {
    pub(crate) window_input: crate::window::WindowInput,
    pub(crate) style_tree: Option<StyleTree>,
}

/// Shared document builder used by both initial startup (`run_browser`) and
/// in-tab navigation (`WindowInput::commit_html`) so script execution, style
/// extraction, parent linking, and layout setup follow one exact order.
pub(crate) fn build_document(
    html: &str,
    base_url: Option<String>,
    identity: Identity,
    viewport: ViewportSize,
    chrome_height: f32,
    build_legacy_layout: bool,
    boot: BootPump,
) -> BuiltDocument {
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

    let mut stylesheet = Stylesheet::from_dom(&dom, base_url.as_deref(), &identity);
    stylesheet.merge(Stylesheet::user_agent_stylesheet());
    let sync_legacy_layout = blitz_doc.is_none()
        || build_legacy_layout
        || matches!(
            env::var("AURORA_LEGACY_LAYOUT_SYNC").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        );
    let (style_tree, layout, images, svgs, media) = if sync_legacy_layout {
        let style_tree = StyleTree::from_dom(&dom, &stylesheet);
        let layout = LayoutTree::from_style_tree_with_viewport(&style_tree, content_viewport);
        let images = load_images(layout.root(), base_url.as_deref(), &identity);
        let svgs = load_svgs(layout.root(), base_url.as_deref(), &identity);
        let media = crate::MediaCache::load(layout.root(), base_url.as_deref(), &identity);
        (Some(style_tree), layout, images, svgs, media)
    } else {
        (
            None,
            LayoutTree::placeholder(content_viewport),
            crate::ImageCache::default(),
            crate::SvgCache::default(),
            crate::MediaCache::default(),
        )
    };

    let stylesheet_rc = Rc::new(RefCell::new(stylesheet));
    let viewport_rc = Rc::new(RefCell::new(viewport));
    let layout_rc = Rc::new(RefCell::new(layout));
    if let Some(runtime) = runtime.as_mut() {
        runtime.set_shared_state(
            layout_rc.clone(),
            stylesheet_rc.clone(),
            viewport_rc.clone(),
        );
        runtime.set_render_document(blitz_doc.clone());
        runtime.clear_dirty_bits();
    }

    let missing_blitz = blitz_doc.is_none();
    let mut window_input = crate::window::WindowInput {
        dom,
        stylesheet: stylesheet_rc,
        base_url,
        identity,
        viewport: viewport_rc,
        layout: layout_rc,
        images,
        svgs,
        media,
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

    BuiltDocument {
        window_input,
        style_tree,
    }
}
