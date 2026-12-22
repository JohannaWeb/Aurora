use super::{AuroraApp, Tab};
use crate::window::input::WindowInput;

impl AuroraApp {
    /// Open a new tab showing the built-in new-tab page and make it active.
    /// The address bar starts focused so a URL can be typed immediately.
    pub(in crate::window) fn open_new_tab(&mut self) {
        let viewport = *self.input().viewport.borrow();
        let input = WindowInput::blank(
            self.input().identity.clone(),
            viewport,
            self.home_url.as_deref(),
        );
        self.tabs.push(Tab::new(input));
        self.activate_tab(self.tabs.len() - 1);
        self.url_edit = Some(String::new());
    }

    /// Close a tab. Returns false when the last tab was closed, i.e. the
    /// caller should exit the app. Tabs drop in click order, not creation
    /// order — the V8 isolate lifecycle explicitly supports this.
    pub(in crate::window) fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return true;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            return false;
        }
        // Closing a tab left of the active one shifts the active tab down by
        // one; closing the active tab itself falls through to its right
        // neighbour (or the new last tab).
        let next = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        self.activate_tab(next.min(self.tabs.len() - 1));
        true
    }

    pub(in crate::window) fn activate_tab(&mut self, index: usize) {
        self.exit_fullscreen_for_navigation_or_tab_switch();
        self.url_edit = None;
        self.pressed_page_target = None;
        self.hovered_page_node = None;
        if index != self.active
            && let Some(runtime) = self
                .tabs
                .get_mut(self.active)
                .and_then(|tab| tab.input.runtime.as_mut())
        {
            runtime.set_system_focus(false);
        }
        self.active = index.min(self.tabs.len() - 1);
        // The window may have been resized while this tab was inactive;
        // reflow against the real surface size, not the tab's stale viewport.
        if let Some(surface) = self.surface.as_ref() {
            let (w, h) = (surface.config.width, surface.config.height);
            self.reflow(w, h);
        }
    }

    pub(in crate::window) fn cycle_tab(&mut self, backwards: bool) {
        let len = self.tabs.len();
        if len < 2 {
            return;
        }
        let next = if backwards {
            (self.active + len - 1) % len
        } else {
            (self.active + 1) % len
        };
        self.activate_tab(next);
    }

    pub(in crate::window) fn reflow(&mut self, width: u32, height: u32) {
        let chrome_height = self.chrome_height();
        self.tab_mut().chrome_dirty = true;
        self.input_mut()
            .reflow_with_chrome(width, height, chrome_height);
    }
}
