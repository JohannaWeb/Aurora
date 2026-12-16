use crate::window::app::AuroraApp;

impl AuroraApp {
    /// Performs a navigation or history traversal the page requested
    /// (location, form submission, `history.go`), if there is one. Returns
    /// whether it navigated.
    pub(super) fn follow_pending_navigation(&mut self) -> bool {
        let Some(runtime) = self.input_mut().runtime.as_mut() else {
            return false;
        };
        let traversal = runtime.take_pending_traversal();
        let url = runtime.take_pending_navigation();
        self.pressed_page_target = None;
        self.hovered_page_node = None;
        if let Some(url) = url {
            self.navigate_new(&url);
            return true;
        }
        traversal.is_some_and(|delta| self.traverse_documents(delta))
    }

    /// Navigate to `url` as a new session history entry.
    pub(super) fn navigate_new(&mut self, url: &str) {
        self.leave_document();
        self.tab_mut().history.push(url);
        self.load(url, 0.0);
    }

    /// `history.go(delta)` from the browser (Back/Forward): the page's own
    /// entries first, through its runtime, then whole documents.
    pub(super) fn history_go(&mut self, delta: i32) {
        let handled = self
            .input_mut()
            .runtime
            .as_mut()
            .is_some_and(|runtime| runtime.history_go(delta));
        if !handled {
            self.traverse_documents(delta);
        }
        self.request_redraw();
    }

    /// Load the document `delta` entries away in the tab's session history.
    fn traverse_documents(&mut self, delta: i32) -> bool {
        self.leave_document();
        let Some(entry) = self.tab_mut().history.traverse(delta).cloned() else {
            return false;
        };
        self.load(&entry.url, entry.scroll_y);
        true
    }

    /// Record the current document's URL, scroll offset and pruned forward
    /// entries in the tab's session history before it unloads.
    fn leave_document(&mut self) {
        let scroll_y = self.tab().scroll_y;
        let position = self
            .input_mut()
            .runtime
            .as_mut()
            .and_then(|runtime| runtime.session_history_position());
        let history = &mut self.tabs[self.active].history;
        let (_, after) = history.around();
        match position {
            Some((url, keep)) => {
                if keep < after {
                    history.keep_forward(keep);
                }
                history.save_current(Some(url), scroll_y);
            }
            None => history.save_current(None, scroll_y),
        }
    }

    /// Replace the tab's document with `url`, scrolled to `scroll_y`.
    /// Network I/O runs off the window thread; `poll_pending_navigation`
    /// commits the new DOM/isolate on the owning thread once bytes arrive.
    pub(super) fn load(&mut self, url: &str, scroll_y: f64) {
        self.exit_fullscreen_for_navigation_or_tab_switch();
        self.pressed_page_target = None;
        self.hovered_page_node = None;
        self.begin_navigation(url, scroll_y);
        self.request_redraw();
    }
}
