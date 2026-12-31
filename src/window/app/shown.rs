//! Whether the window shows how things are. It is drawn again only when
//! something would look different: scripts run far more often than that.

use super::{AuroraApp, Tab};
use crate::render::ViewportSize;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What a page looks like, apart from its videos: its document, width, height,
/// scroll position and layout.
pub(super) type ContentKey = (usize, u32, u32, u64, u64);

/// What the browser's bar shows that script can change without changing the
/// page: its address, and whether there is somewhere to go back and forward to.
pub(super) type BarKey = (String, (bool, bool));

impl Tab {
    /// `None` while there is no document.
    pub(super) fn content_key(&self, page: ViewportSize) -> Option<ContentKey> {
        let document = self.input.blitz_doc.as_ref()?;
        Some((
            Rc::as_ptr(document) as usize,
            page.width as u32,
            page.height as u32,
            self.scroll_y.to_bits(),
            document.borrow().layout_generation(),
        ))
    }

    /// Whether the page of the last frame, drawn at the size `page`, is how it
    /// is now.
    pub(super) fn is_drawn(&self, page: ViewportSize) -> bool {
        let Some(document) = self.input.blitz_doc.as_ref() else {
            return false;
        };
        !document.borrow().needs_repaint() && self.cached_content_key == self.content_key(page)
    }

    /// Whether every video shows its latest frame.
    fn videos_are_drawn(&self) -> bool {
        let document = self.input.blitz_doc.as_ref();
        document.is_none_or(|it| !it.borrow().has_pending_gpu_video_frames())
    }

    pub(super) fn bar_key(&self) -> BarKey {
        (self.input.display_url(), self.can_traverse())
    }

    /// Notes that the page may have changed, and with it what the browser
    /// shows about it.
    pub(super) fn follow_page_changes(&mut self) {
        let state = self.input.blitz_doc.as_ref().map(|document| {
            let generation = document.borrow().layout_generation();
            (Rc::as_ptr(document) as usize, generation)
        });
        if state.is_none() || state != self.bar_state {
            self.bar_state = state;
            self.chrome_dirty = true;
        }
    }
}

impl AuroraApp {
    /// Whether script or media changed something that is to be seen.
    pub(super) fn is_outdated(&self) -> bool {
        let tab = self.tab();
        !tab.is_drawn(self.page_size())
            || !tab.videos_are_drawn()
            || !self.fullscreen && tab.shown_bar.as_ref() != Some(&tab.bar_key())
    }

    /// When to draw what the browser shows about the page again.
    pub(in crate::window) fn bar_deadline(&self, now: Instant) -> Option<Instant> {
        let tab = self.tab();
        tab.chrome_deadline(now).filter(|_| !self.fullscreen)
    }

    /// When to look whether a tab's icon or the wallpaper has arrived.
    pub(in crate::window) fn picture_deadline(&self, now: Instant) -> Option<Instant> {
        let is_loading =
            self.glass.is_loading() || self.tabs.iter().any(|tab| tab.icon.is_loading());
        is_loading.then(|| now + Duration::from_millis(50))
    }

    /// Takes the icons and the wallpaper that have arrived. Returns whether
    /// there were any.
    pub(in crate::window) fn take_pictures(&mut self) -> bool {
        let mut arrived = self.glass.poll();
        if arrived {
            self.place_glass();
        }
        for index in 0..self.tabs.len() {
            if self.tabs[index].icon.poll() {
                self.keep_essential_icon(index);
                arrived = true;
            }
        }
        arrived
    }
}
