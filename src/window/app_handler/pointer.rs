use crate::window::app::AuroraApp;
use crate::window::chrome::ChromeHit;

impl AuroraApp {
    fn current_modifiers(&self) -> u32 {
        (self.modifiers.shift_key() as u32)
            | ((self.modifiers.control_key() as u32) << 1)
            | ((self.modifiers.alt_key() as u32) << 2)
            | ((self.modifiers.super_key() as u32) << 3)
    }

    fn content_coords(&self) -> (f32, f32, f32, f32) {
        let insets = self.insets();
        let client_x = self.mouse_x as f32 - insets.left;
        let client_y = self.mouse_y as f32 - insets.top;
        let content_y = client_y + self.tab().scroll_y as f32;
        (client_x, client_y, client_x, content_y)
    }

    /// Whether the pointer is on the page and nothing covers it there.
    pub(super) fn is_over_page(&mut self) -> bool {
        let (x, y, _, _) = self.content_coords();
        let page = self.page_size();
        (0.0..page.width).contains(&x)
            && (0.0..page.height).contains(&y)
            && self.chrome_hit_at_cursor() != Some(ChromeHit::AddressPanel)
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

    fn chrome_hit_at_cursor(&mut self) -> Option<ChromeHit> {
        if self.fullscreen {
            return None;
        }
        (self.chrome).hit_test(self.mouse_x as f32, self.mouse_y as f32)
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

    /// Selects text up to the pointer while the button is held that went
    /// down in a text field of the page.
    fn drag_selection(&mut self) {
        let (client_x, client_y, _, _) = self.content_coords();
        let pressed = self.pressed_page_target.is_some();
        if pressed
            && let Some(runtime) = self.input_mut().runtime.as_mut()
            && runtime.drag_selection(client_x, client_y)
        {
            self.request_redraw();
        }
    }

    pub(super) fn update_hover_and_cursor(&mut self) {
        self.drag_selection();
        self.drag_address();
        if let Some(edge) = self.window_edge() {
            self.move_page_pointer(None);
            self.clear_page_hover();
            self.set_cursor_icon(edge.into());
            return;
        }
        let is_over_page = self.is_over_page();
        let pointer = (!is_over_page).then_some((self.mouse_x as f32, self.mouse_y as f32));
        if self.chrome.point_at(pointer) {
            self.request_redraw();
        }
        if !is_over_page {
            self.move_page_pointer(None);
            self.clear_page_hover();
            let icon = match self.chrome_hit_at_cursor() {
                Some(ChromeHit::Address | ChromeHit::AddressPanel) => {
                    winit::window::CursorIcon::Text
                }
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
        if let Some(edge) = self.window_edge() {
            self.drag_window_edge(edge);
            return;
        }
        let now = std::time::Instant::now();
        self.clicks.press(now, self.mouse_x, self.mouse_y);
        // Any click next to the address panel closes it.
        if !self.is_over_page() {
            self.pressed_page_target = None;
            let hit = self.chrome_hit_at_cursor();
            if !matches!(hit, Some(ChromeHit::Address | ChromeHit::AddressPanel))
                && self.url_edit.take().is_some()
            {
                self.request_redraw();
            }
            match hit {
                Some(ChromeHit::Address) => {
                    if self.url_edit.is_none() {
                        self.edit_address();
                    }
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
                Some(ChromeHit::PinTab(i)) => {
                    self.pin_tab(i);
                    self.request_redraw();
                }
                Some(ChromeHit::Unpin(i)) => {
                    self.unpin(i);
                    self.request_redraw();
                }
                Some(ChromeHit::Essential(i)) => {
                    if let Some(url) = self.open_essential(i) {
                        self.navigate_new(&url);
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
                Some(ChromeHit::CloseWindow) => event_loop.exit(),
                Some(ChromeHit::MinimizeWindow) => {
                    if let Some(window) = &self.window {
                        window.set_minimized(true);
                    }
                }
                Some(ChromeHit::MaximizeWindow) => self.toggle_maximized(),
                Some(ChromeHit::AddressPanel) => self.press_address(),
                None => self.press_window_background(),
            }
            return;
        }
        self.press_page();
    }

    /// The primary button went down over the page.
    pub(super) fn press_page(&mut self) {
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
            let clicks = self.clicks.count();
            if let Some(runtime) = self.input_mut().runtime.as_mut() {
                runtime.dispatch_mouse_down(&node, client_x, client_y, modifiers, clicks);
                self.request_redraw();
            }
            self.follow_pending_navigation();
        }
    }

    pub(super) fn handle_mouse_release(&mut self) {
        self.selecting_address = false;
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
        if tab_idx != self.active || !self.is_over_page() {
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
            let clicks = self.clicks.count();
            if let Some(runtime) = self.input_mut().runtime.as_mut() {
                runtime.dispatch_mouse_up_and_click(
                    &release,
                    click_target.as_ref(),
                    client_x,
                    client_y,
                    modifiers,
                    clicks,
                );
                self.sync_fullscreen();
                self.request_redraw();
            }
            self.follow_pending_navigation();
        }
    }
}

/// Nearest common inclusive ancestor of `a` and `b`, out of shadow trees too.
fn common_dom_ancestor(
    a: &crate::dom::NodePtr,
    b: &crate::dom::NodePtr,
) -> Option<crate::dom::NodePtr> {
    let mut ancestors = Vec::new();
    let mut cur = Some(a.clone());
    while let Some(node) = cur {
        ancestors.push(node.clone());
        cur = node.parent();
    }
    let mut cur_b = Some(b.clone());
    while let Some(node) = cur_b {
        if ancestors.contains(&node) {
            return Some(node);
        }
        cur_b = node.parent();
    }
    None
}
