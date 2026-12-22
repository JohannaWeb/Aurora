use std::cell::RefCell;
use std::rc::Rc;

use crate::blitz_document::BlitzDocument;
use crate::dom::NodePtr;
use crate::js_v8::style_class::computed_style::ComputedStyleTarget;

use super::NodeRegistry;

impl NodeRegistry {
    /// The render document with style and layout brought up to date. Reading
    /// geometry forces layout in browsers (iron-fit sets `position: fixed`,
    /// then measures the box it just moved); without this, script sees the
    /// boxes of the last frame. Resolves only when something changed, and
    /// skips the flush when the document is already borrowed further up.
    ///
    /// If an earlier mirror mutation failed, the render tree is missing part
    /// of the DOM until the frame loop rebuilds it; measuring then gives
    /// wrong boxes (YouTube's consent dialog measured 121 px of its 903), so
    /// the rebuild happens here first and the frame loop skips it.
    pub(super) fn laid_out_render_document(&self) -> Option<Rc<RefCell<BlitzDocument>>> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        if let Ok(mut doc) = render_document.try_borrow_mut() {
            let dom = self.document.borrow().clone();
            if let Some(dom) = dom
                && self.snapshot_rebuild_reason.borrow().is_some()
                && doc.rebuild_from_dom(&dom)
            {
                let reason = self.snapshot_rebuild_reason.borrow_mut().take();
                log::warn!(
                    "Rebuilt Blitz snapshot from legacy DOM before a geometry read: reason={reason:?}"
                );
            }
            doc.ensure_resolved();
        }
        Some(render_document)
    }

    /// `node`'s border box relative to the viewport, for
    /// `getBoundingClientRect`; `None` when it is not laid out.
    pub(in crate::js_v8) fn client_rect(
        &self,
        node: &NodePtr,
    ) -> Option<crate::blitz_document::LayoutMetrics> {
        let render_document = self.laid_out_render_document()?;
        render_document.borrow().dom_node_client_rect(node)
    }

    /// `node`'s boxes for ResizeObserver; `None` when it is not laid out.
    pub(in crate::js_v8) fn box_sizes(
        &self,
        node: &NodePtr,
    ) -> Option<crate::blitz_document::BoxSizes> {
        let render_document = self.laid_out_render_document()?;
        render_document.borrow().dom_node_box_sizes(node)
    }

    /// The document's scrollable size in CSS pixels: at least the viewport.
    pub(in crate::js_v8) fn scrolling_area(&self) -> Option<(f32, f32)> {
        let render_document = self.laid_out_render_document()?;
        let doc = render_document.borrow();
        let (width, height) = doc.viewport_css_size();
        Some((width, doc.document_height().max(height)))
    }

    /// Blitz/Stylo border-box geometry for `node`, if a render document is
    /// attached and the node is laid out. Backs the JS layout accessors.
    pub(in crate::js_v8) fn layout_metrics(
        &self,
        node: &NodePtr,
    ) -> Option<crate::blitz_document::LayoutMetrics> {
        let render_document = self.laid_out_render_document()?;
        render_document.borrow().dom_node_layout_metrics(node)
    }

    /// Whether stylesheets still hold back rendering.
    pub(in crate::js_v8) fn is_render_blocked(&self) -> bool {
        let render_document = self.render_document.borrow().as_ref().cloned();
        render_document.is_some_and(|document| document.borrow().has_pending_critical_resources())
    }

    pub(in crate::js_v8) fn layout_generation(&self) -> Option<u64> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        let generation = render_document.borrow().layout_generation();
        Some(generation)
    }

    pub(in crate::js_v8) fn is_rendered(&self, node: &NodePtr) -> bool {
        let render_document = self.laid_out_render_document();
        render_document.is_some_and(|document| document.borrow().is_rendered(node))
    }

    /// Starts loading an image for script to observe; `None` without a render
    /// document.
    pub(in crate::js_v8) fn load_image(
        &self,
        src: &str,
    ) -> Option<crate::blitz_document::ImageLoad> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        let load = render_document.borrow().load_image(src);
        Some(load)
    }

    /// Starts loading a stylesheet for `<link>` `load`/`error` events; `None`
    /// without a render document.
    pub(in crate::js_v8) fn load_stylesheet(
        &self,
        href: &str,
    ) -> Option<crate::blitz_document::StylesheetLoad> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        let load = render_document.borrow().load_stylesheet(href);
        Some(load)
    }

    /// Starts fetching a script through the renderer's resource loader or
    /// directly for a child document that has no render surface yet.
    pub(in crate::js_v8) fn load_script(
        &self,
        src: &str,
    ) -> Option<crate::blitz_document::TextLoad> {
        if let Some(render_document) = self.render_document.borrow().as_ref() {
            return Some(render_document.borrow().load_script(src));
        }
        if !self.is_child_frame {
            return None;
        }
        let url = self.base_url().join(src).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let capabilities = self.capabilities.borrow().clone();
        let initiator = crate::fetch::Initiator::resource(
            Some(self.origin_url().as_str()),
            crate::fetch::FetchDestination::Script,
        );
        Some(crate::blitz_document::TextLoad::fetch(move || {
            let bytes = crate::fetch::http::fetch_bytes_capped_with_capabilities(
                url.as_str(),
                &initiator,
                &capabilities,
                16 * 1024 * 1024,
            )
            .map_err(|error| error.to_string())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }))
    }

    /// Scrolls the viewport for page script, clamped to the document, and asks
    /// the window to follow. Returns whether the position changed. The window
    /// only scrolls vertically, so `x` stays 0.
    pub(in crate::js_v8) fn scroll_viewport_to(&self, _x: f64, y: f64) -> bool {
        let max_y = self
            .render_document
            .borrow()
            .as_ref()
            .map(|doc| {
                let doc = doc.borrow();
                f64::from(doc.document_height() - doc.viewport_css_size().1).max(0.0)
            })
            .unwrap_or(0.0);
        let y = if y.is_finite() {
            y.clamp(0.0, max_y)
        } else {
            0.0
        };
        let position = (0.0, y);
        if position == self.scroll.get() {
            return false;
        }
        self.set_scroll(position);
        self.scroll_requested.set(true);
        self.scroll_event_pending.set(true);
        true
    }

    /// Moves the viewport, in the render document too, so layout reads
    /// (`getBoundingClientRect`, `elementFromPoint`) see it before the next
    /// paint does.
    pub(in crate::js_v8) fn set_scroll(&self, position: (f64, f64)) {
        self.scroll.set(position);
        if let Some(doc) = self.render_document.borrow().as_ref() {
            doc.borrow_mut().set_scroll_y(position.1);
        }
    }

    /// The viewport's scroll position.
    pub(in crate::js_v8) fn scroll_position(&self) -> (f64, f64) {
        self.scroll.get()
    }

    /// The viewport size in CSS pixels, without a render document `None`.
    pub(in crate::js_v8) fn viewport_size(&self) -> Option<(f32, f32)> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        let size = render_document.borrow().viewport_css_size();
        Some(size)
    }

    /// Evaluates a CSS media query against the render document's Stylo device.
    pub(in crate::js_v8) fn match_media(&self, query: &str) -> (bool, String) {
        let Some(render_document) = self.render_document.borrow().as_ref().cloned() else {
            return (false, query.to_string());
        };
        let mut doc = render_document.borrow_mut();
        doc.matches_media_query(query)
    }

    pub(in crate::js_v8) fn register_computed_style_target(
        &self,
        node: &NodePtr,
        pseudo: Option<crate::blitz_document::ComputedPseudo>,
        valid_pseudo: bool,
    ) -> u32 {
        let key = (Rc::as_ptr(node) as usize, pseudo, valid_pseudo);
        let mut ids = self.computed_style_ids.borrow_mut();
        if let Some(&id) = ids.get(&key) {
            return id;
        }
        let mut targets = self.computed_style_targets.borrow_mut();
        let id = targets.len() as u32;
        targets.push(ComputedStyleTarget {
            node: node.clone(),
            pseudo,
            valid_pseudo,
        });
        ids.insert(key, id);
        id
    }

    pub(in crate::js_v8) fn lookup_computed_style_target(
        &self,
        id: u32,
    ) -> Option<ComputedStyleTarget> {
        self.computed_style_targets
            .borrow()
            .get(id as usize)
            .cloned()
    }

    pub(in crate::js_v8) fn computed_style_property(
        &self,
        node: &NodePtr,
        pseudo: Option<crate::blitz_document::ComputedPseudo>,
        property: &str,
    ) -> Option<String> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        let mut doc = render_document.borrow_mut();
        doc.computed_style_property(node, pseudo, property)
    }

    pub(in crate::js_v8) fn computed_style_property_names(
        &self,
        node: &NodePtr,
        pseudo: Option<crate::blitz_document::ComputedPseudo>,
    ) -> Vec<String> {
        let Some(render_document) = self.render_document.borrow().as_ref().cloned() else {
            return Vec::new();
        };
        let mut doc = render_document.borrow_mut();
        doc.computed_style_property_names(node, pseudo)
    }
}
