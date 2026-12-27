use super::WindowInput;
use crate::render::ViewportSize;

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

        self.needs_reflow = false;
    }
}
