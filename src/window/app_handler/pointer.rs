use crate::window::app::AuroraApp;
use crate::window::chrome::{ChromeHit, chrome_hit_test};

impl AuroraApp {
    fn current_modifiers(&self) -> u32 {
        (self.modifiers.shift_key() as u32)
            | ((self.modifiers.control_key() as u32) << 1)
            | ((self.modifiers.alt_key() as u32) << 2)
            | ((self.modifiers.super_key() as u32) << 3)
    }

    fn content_coords(&self) -> (f32, f32, f32, f32) {
        let chrome_h = self.chrome_height() as f64;
        let client_x = self.mouse_x as f32;
        let client_y = (self.mouse_y - chrome_h) as f32;
        let content_x = client_x;
        let content_y = (self.mouse_y - chrome_h + self.tab().scroll_y) as f32;
        (client_x, client_y, content_x, content_y)
    }

    pub(super) fn sync_blitz_scroll(&self) {
        let scroll_y = self.tab().scroll_y;
        if let Some(doc) = self.input().blitz_doc.as_ref() {
            doc.borrow_mut().set_scroll_y(scroll_y);
        }
    }

    fn hit_test_content(&self, content_x: f32, content_y: f32) -> Option<crate::dom::NodePtr> {
        self.sync_blitz_scroll();
        self.input()
            .blitz_doc
            .as_ref()
            .and_then(|doc| doc.borrow().hit_test_dom_node(content_x, content_y))
            .or_else(|| self.input().layout.borrow().hit_test(content_x, content_y))
    }

    pub(super) fn set_cursor_icon(&self, icon: winit::window::CursorIcon) {
        if let Some(window) = &self.window {
            window.set_cursor(icon);
        }
    }

    pub(super) fn clear_page_hover(&mut self) {
        let changed = self
            .input()
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow_mut().clear_hover());
        if changed {
            self.request_redraw();
        }
    }

    fn chrome_hit_at_cursor(&self) -> Option<ChromeHit> {
        let width = self
            .surface
            .as_ref()
            .map(|s| s.config.width as f64)
            .unwrap_or_else(|| self.input().viewport.borrow().width as f64);
        chrome_hit_test(self.mouse_x, self.mouse_y, self.tabs.len(), width)
    }

    /// Sends the page the pointer's move onto `target` (`None`: off the page).
    pub(super) fn move_page_pointer(&mut self, target: Option<crate::dom::NodePtr>) {
        let previous = std::mem::replace(&mut self.hovered_page_node, target.clone());
        if previous.is_none() && target.is_none() {
            return;
        }
        let (client_x, client_y, _, _) = self.content_coords();
        let modifiers = self.current_modifiers();
        let ran = self.input_mut().runtime.as_mut().is_some_and(|runtime| {
            runtime.dispatch_pointer_move(
                previous.as_ref(),
                target.as_ref(),
                client_x,
                client_y,
                modifiers,
            )
        });
        if ran {
            self.request_redraw();
            self.follow_pending_navigation();
        }
    }

    pub(super) fn update_hover_and_cursor(&mut self) {
        if self.mouse_y < self.chrome_height() as f64 {
            self.move_page_pointer(None);
            self.clear_page_hover();
            let icon = match self.chrome_hit_at_cursor() {
                Some(ChromeHit::UrlBar) => winit::window::CursorIcon::Text,
                Some(_) => winit::window::CursorIcon::Pointer,
                None => winit::window::CursorIcon::Default,
            };
            self.set_cursor_icon(icon);
            return;
        }
        let (_, _, content_x, content_y) = self.content_coords();
        self.sync_blitz_scroll();
        let (hover_changed, cursor) = match self.input().blitz_doc.as_ref() {
            Some(doc) => {
                let mut doc = doc.borrow_mut();
                let changed = doc.set_hover_to(content_x, content_y);
                let cursor = doc
                    .cursor_icon()
                    .unwrap_or(winit::window::CursorIcon::Default);
                (changed, cursor)
            }
            None => (false, winit::window::CursorIcon::Default),
        };
        if hover_changed {
            self.request_redraw();
        }
        self.set_cursor_icon(cursor);
        let target = self.hit_test_content(content_x, content_y);
        self.move_page_pointer(target);
    }

    pub(super) fn handle_mouse_press(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        // Clicks in the chrome band go to the tab strip or address bar, not
        // the page. Any click that isn't on the bar drops bar focus.
        if self.mouse_y < self.chrome_height() as f64 {
            self.pressed_page_target = None;
            let hit = self.chrome_hit_at_cursor();
            if !matches!(hit, Some(ChromeHit::UrlBar)) && self.url_edit.take().is_some() {
                self.request_redraw();
            }
            match hit {
                Some(ChromeHit::UrlBar) => {
                    if self.url_edit.is_none() {
                        self.url_edit = Some(String::new());
                    }
                    self.request_redraw();
                }
                Some(ChromeHit::ActivateTab(i)) => {
                    self.activate_tab(i);
                    self.request_redraw();
                }
                Some(ChromeHit::CloseTab(i)) => {
                    if !self.close_tab(i) {
                        event_loop.exit();
                        return;
                    }
                    self.request_redraw();
                }
                Some(ChromeHit::NewTab) => {
                    self.open_new_tab();
                    self.request_redraw();
                }
                Some(ChromeHit::Back) => self.history_go(-1),
                Some(ChromeHit::Forward) => self.history_go(1),
                Some(ChromeHit::Reload) => {
                    let url = self
                        .input_mut()
                        .runtime
                        .as_mut()
                        .and_then(|runtime| runtime.session_history_position())
                        .map(|(url, _)| url)
                        .or_else(|| self.input().base_url.clone());
                    if let Some(url) = url {
                        self.load(&url, 0.0);
                    }
                }
                None => {}
            }
            return;
        }

        // A click into the page drops address-bar focus.
        if self.url_edit.take().is_some() {
            self.request_redraw();
        }

        let (client_x, client_y, content_x, content_y) = self.content_coords();
        self.sync_blitz_scroll();
        let active_changed = self.input().blitz_doc.as_ref().is_some_and(|doc| {
            let mut doc = doc.borrow_mut();
            let hover_changed = doc.set_hover_to(content_x, content_y);
            doc.activate_hover_node() || hover_changed
        });
        if active_changed {
            self.request_redraw();
        }

        let press_node = self.hit_test_content(content_x, content_y);
        self.pressed_page_target = press_node
            .as_ref()
            .map(|n| (self.active, n.clone(), client_x, client_y));
        if let Some(node) = press_node {
            let modifiers = self.current_modifiers();
            if let Some(runtime) = self.input_mut().runtime.as_mut() {
                runtime.dispatch_mouse_down(&node, client_x, client_y, modifiers);
                self.request_redraw();
            }
            self.follow_pending_navigation();
        }
    }

    pub(super) fn handle_mouse_release(&mut self) {
        let pressed = self.pressed_page_target.take();
        let active_cleared = self
            .input()
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow_mut().unactivate_hover_node());
        if active_cleared {
            self.request_redraw();
        }

        let Some((tab_idx, press_node, press_x, press_y)) = pressed else {
            return;
        };
        if tab_idx != self.active || self.mouse_y < self.chrome_height() as f64 {
            return;
        }

        let (client_x, client_y, content_x, content_y) = self.content_coords();
        let release_node = self.hit_test_content(content_x, content_y);
        let click_target = release_node.as_ref().and_then(|release| {
            common_dom_ancestor(&press_node, release).or_else(|| {
                ((client_x - press_x).hypot(client_y - press_y) <= 8.0).then(|| release.clone())
            })
        });

        if self.input().runtime.is_none() {
            if click_target.is_some()
                && let Some(href) = self
                    .input()
                    .blitz_doc
                    .as_ref()
                    .and_then(|doc| doc.borrow().hit_test_anchor(content_x, content_y))
            {
                let full_url = match &self.input().base_url {
                    Some(base) => crate::fetch::resolve_relative_url(base, &href).unwrap_or(href),
                    None => href,
                };
                self.navigate_new(&full_url);
            }
            return;
        }

        if let Some(release) = release_node {
            let modifiers = self.current_modifiers();
            if let Some(runtime) = self.input_mut().runtime.as_mut() {
                runtime.dispatch_mouse_up_and_click(
                    &release,
                    click_target.as_ref(),
                    client_x,
                    client_y,
                    modifiers,
                );
                self.sync_fullscreen();
                self.request_redraw();
            }
            self.follow_pending_navigation();
        }
    }
}

/// Nearest common inclusive DOM ancestor of `a` and `b` (crossing shadow hosts
/// via `SyntheticShadowTreeBackend` so slotted/shadow children resolve cleanly).
fn common_dom_ancestor(
    a: &crate::dom::NodePtr,
    b: &crate::dom::NodePtr,
) -> Option<crate::dom::NodePtr> {
    use crate::dom::ShadowTreeBackend;
    let next_parent = |node: &crate::dom::NodePtr| {
        crate::dom::parent_ptr(node)
            .or_else(|| crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(node))
    };
    let mut ancestors = Vec::new();
    let mut cur = Some(a.clone());
    while let Some(node) = cur {
        ancestors.push(node.clone());
        cur = next_parent(&node);
    }
    let mut cur_b = Some(b.clone());
    while let Some(node) = cur_b {
        if ancestors
            .iter()
            .any(|cand| std::rc::Rc::ptr_eq(cand, &node))
        {
            return Some(node);
        }
        cur_b = next_parent(&node);
    }
    None
}
