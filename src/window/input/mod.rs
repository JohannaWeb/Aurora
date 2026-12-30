mod navigation;
mod reflow;
mod snapshot;
#[cfg(test)]
mod tests;

use crate::blitz_document::BlitzDocument;
use crate::dom::NodePtr;
use crate::identity::Identity;
use crate::js_engine::JsRuntime;
use crate::render::{SnapshotRebuildReason, ViewportSize};
use std::cell::RefCell;
#[cfg(debug_assertions)]
use std::collections::VecDeque;
use std::rc::Rc;
#[cfg(debug_assertions)]
use std::time::Instant;

pub struct WindowInput {
    pub dom: NodePtr,
    pub base_url: Option<String>,
    pub identity: Identity,
    pub viewport: Rc<RefCell<ViewportSize>>,
    pub runtime: Option<Box<dyn JsRuntime>>,
    // The live window renderer uses Blitz DOM + Blitz Paint.
    pub blitz_doc: Option<Rc<RefCell<BlitzDocument>>>,
    pub(crate) needs_reflow: bool,
    pub(crate) blitz_snapshot_dirty: bool,
    pub(crate) pending_snapshot_rebuild_reason: Option<SnapshotRebuildReason>,
    pub(crate) pending_snapshot_rebuild_source: Option<String>,
    pub(crate) snapshot_rebuild_count: u64,
    pub(crate) consecutive_snapshot_rebuilds: u64,
    pub(crate) last_snapshot_rebuild_reason: Option<SnapshotRebuildReason>,
    pub(crate) last_snapshot_rebuild_source: Option<String>,
    pub(crate) last_snapshot_rebuild_op_id: Option<u64>,
    #[cfg(debug_assertions)]
    pub(crate) snapshot_rebuild_events: VecDeque<Instant>,
}

impl WindowInput {
    /// Whether this is the page that [`Self::blank`] makes.
    pub(crate) fn is_new_tab(&self) -> bool {
        self.base_url.is_none() && self.runtime.is_none()
    }

    /// Build the input for a freshly opened tab: a small built-in new-tab page
    /// with no JS runtime. When `home_url` is known it is rendered as a plain
    /// link, so the existing click-to-navigate path takes it from there.
    pub(crate) fn blank(
        identity: Identity,
        viewport: ViewportSize,
        insets: crate::window::Insets,
        home_url: Option<&str>,
    ) -> Self {
        let home_link = home_url
            .map(|url| format!("<p><a href=\"{url}\">{url}</a></p>"))
            .unwrap_or_default();
        // It has no background, so the window's shows.
        let html = format!(
            "<html><head><title>New Tab</title><style>\
             body {{ margin: 0; padding-top: 34vh; text-align: center; \
                     font-family: system-ui, sans-serif; color: rgb(255,240,246); }}\
             h1 {{ margin: 0 0 12px; font-size: 44px; letter-spacing: -1px; }}\
             a {{ color: rgb(255,214,230); font-size: 15px; }}\
             </style></head>\
             <body><h1>Aurora</h1>{home_link}</body></html>"
        );
        let dom = crate::html::Parser::new(&html).parse_document();
        let content_viewport = insets.page_size(viewport);
        let blitz_doc = BlitzDocument::try_from_dom(
            &dom,
            None,
            &identity,
            content_viewport.width as u32,
            content_viewport.height as u32,
        )
        .map(|doc| Rc::new(RefCell::new(doc)));

        WindowInput {
            dom,
            base_url: None,
            identity,
            viewport: Rc::new(RefCell::new(viewport)),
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
}
