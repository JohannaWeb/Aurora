use super::WindowInput;
use crate::layout::{LayoutTree, ViewportSize};
use crate::style::StyleTree;

impl WindowInput {
    pub(crate) fn reflow(&mut self, width: u32, height: u32) {
        self.reflow_with_chrome(width, height, crate::window::BROWSER_CHROME_HEIGHT);
    }

    pub(crate) fn reflow_with_chrome(&mut self, width: u32, height: u32, chrome_height: f32) {
        if width == 0 || height == 0 {
            return;
        }

        let viewport = ViewportSize {
            width: width as f32,
            height: height as f32,
        };
        let content_viewport = ViewportSize {
            width: viewport.width,
            height: (viewport.height - chrome_height).max(1.0),
        };

        *self.viewport.borrow_mut() = viewport;

        let content_w = content_viewport.width as u32;
        let content_h = content_viewport.height as u32;
        if let Some(blitz_doc) = self.blitz_doc.as_ref() {
            let mut doc = blitz_doc.borrow_mut();
            doc.set_viewport(content_w, content_h);
            doc.ensure_resolved();
        }
        if let Some(runtime) = self.runtime.as_mut()
            && let Some(reason) = runtime.take_snapshot_rebuild_reason()
        {
            self.mark_blitz_snapshot_dirty(reason);
        }
        self.sync_blitz_snapshot(content_w, content_h);

        let sync_legacy_layout = matches!(
            std::env::var("AURORA_LEGACY_LAYOUT_SYNC").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        );
        if sync_legacy_layout {
            let style_tree = StyleTree::from_dom(&self.dom, &self.stylesheet.borrow());
            *self.layout.borrow_mut() =
                LayoutTree::from_style_tree_with_viewport(&style_tree, content_viewport);

            let layout_borrow = self.layout.borrow();
            crate::load_missing_images(
                layout_borrow.root(),
                self.base_url.as_deref(),
                &self.identity,
                &mut self.images,
            );
            crate::load_missing_svgs(
                layout_borrow.root(),
                self.base_url.as_deref(),
                &self.identity,
                &mut self.svgs,
            );
            self.media.load_missing(
                layout_borrow.root(),
                self.base_url.as_deref(),
                &self.identity,
            );
        }
        self.needs_reflow = false;
    }
}
