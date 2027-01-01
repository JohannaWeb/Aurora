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
        self.sync_blitz_snapshot(content_w, content_h);

        self.needs_reflow = false;
    }
}
