use super::{AuroraApp, PendingNavigation};

impl AuroraApp {
    pub(in crate::window) fn begin_navigation(&mut self, url: &str, scroll_y: f64) {
        let identity = self.input().identity.clone();
        let tab = self.tab_mut();
        tab.nav_generation = tab.nav_generation.wrapping_add(1);
        let generation = tab.nav_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        tab.pending_navigation = Some(PendingNavigation {
            generation,
            url: url.to_string(),
            scroll_y,
            receiver: rx,
        });
        let url_owned = url.to_string();
        if crate::fetch::replay::start_time_ms().is_some() {
            let result =
                crate::fetch::fetch_document(&url_owned, &identity).map_err(|e| e.to_string());
            let _ = tx.send(result);
            self.poll_pending_navigation();
        } else {
            let _ = std::thread::Builder::new()
                .name("aurora-nav-fetch".to_string())
                .spawn(move || {
                    let result = crate::fetch::fetch_document(&url_owned, &identity)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(result);
                });
        }
    }

    /// Check whether the active tab's off-thread navigation fetch finished,
    /// discarding stale responses whose generation no longer matches.
    pub(in crate::window) fn poll_pending_navigation(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let received = {
            let Some(pending) = self.tabs[self.active].pending_navigation.as_ref() else {
                return false;
            };
            match pending.receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => None,
            }
        };
        let Some(pending) = self.tabs[self.active].pending_navigation.take() else {
            return false;
        };
        if pending.generation != self.tabs[self.active].nav_generation {
            return false;
        }
        match received {
            Some(Ok(page)) => {
                let insets = self.insets();
                self.input_mut().commit_html(&page.url, &page.html, insets);
                let history = &mut self.tab_mut().history;
                history.save_current(Some(page.url), pending.scroll_y);
                let (before, after) = self.tab().history.around();
                if let Some(runtime) = self.input_mut().runtime.as_mut() {
                    runtime.set_session_history_around(before, after);
                }
                let tab = self.tab_mut();
                tab.scroll_y = pending.scroll_y;
                tab.chrome_dirty = true;
                tab.chrome_refreshed = None;
                tab.cached_content_key = None;
                if let Some(doc) = self.input().blitz_doc.as_ref() {
                    doc.borrow_mut().set_scroll_y(pending.scroll_y);
                }
                true
            }
            Some(Err(error)) => {
                eprintln!("Failed to navigate to {}: {}", pending.url, error);
                false
            }
            None => false,
        }
    }
}
