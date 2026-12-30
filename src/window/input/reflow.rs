use super::WindowInput;
use crate::render::ViewportSize;

impl WindowInput {
    pub(crate) fn reflow(&mut self, width: u32, height: u32) {
        self.reflow_within(width, height, crate::window::Insets::BROWSER);
    }

    /// Lays the page out for a window of that size with `insets` around it.
    pub(crate) fn reflow_within(&mut self, width: u32, height: u32, insets: crate::window::Insets) {
        if width == 0 || height == 0 {
            return;
        }

        let viewport = ViewportSize {
            width: width as f32,
            height: height as f32,
        };
        let content_viewport = insets.page_size(viewport);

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

        self.needs_reflow = false;
    }
}
