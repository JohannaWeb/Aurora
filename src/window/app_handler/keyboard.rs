use crate::window::app::AuroraApp;
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, NamedKey};

impl AuroraApp {
    /// Keys go to the address bar while it is focused, then to browser
    /// shortcuts, then to the page. A key the page did not cancel, and that
    /// did not go to a focused text field, falls back to the browser's own
    /// default (scrolling, Escape).
    pub(super) fn handle_keyboard(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        event: KeyEvent,
    ) {
        let released = event.state == ElementState::Released;
        if !released {
            // A focused address bar captures typing before the page does.
            // Ctrl-chords deliberately fall through so tab management keeps working.
            if self.url_edit.is_some() && self.handle_url_edit_key(&event.logical_key) {
                self.request_redraw();
                return;
            }
            if self.handle_browser_shortcut(event_loop, &event.logical_key) {
                return;
            }
        } else if self.url_edit.is_some() {
            return;
        }
        let input = key_input(&event, self.modifiers);
        let outcome = match self.input_mut().runtime.as_mut() {
            Some(runtime) => runtime.dispatch_key(&input),
            None => crate::js_engine::KeyOutcome::default(),
        };
        self.sync_fullscreen();
        self.request_redraw();
        if self.follow_pending_navigation() {
            return;
        }
        if released || outcome.default_prevented || outcome.editable_target {
            return;
        }
        self.handle_page_default_key(event_loop, event.logical_key);
    }

    /// Browser-level shortcuts. Returns true when the key was one.
    fn handle_browser_shortcut(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        key: &Key,
    ) -> bool {
        let ctrl = self.modifiers.control_key();
        match key {
            // Focus the address bar, following the usual browser binding.
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("l") => {
                self.url_edit = Some(String::new());
                self.request_redraw();
            }
            // Tab management, following the usual browser bindings.
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("t") => {
                self.open_new_tab();
                self.request_redraw();
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("w") => {
                if !self.close_tab(self.active) {
                    event_loop.exit();
                    return true;
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::Tab) if ctrl => {
                self.cycle_tab(self.modifiers.shift_key());
                self.request_redraw();
            }
            // Browser-level fullscreen toggle (F11).
            Key::Named(NamedKey::F11) => {
                if self.fullscreen {
                    if let Some(rt) = self.input_mut().runtime.as_mut() {
                        rt.exit_fullscreen();
                    }
                    self.set_fullscreen(false);
                } else {
                    self.set_fullscreen(true);
                }
            }
            // Hardware media keys -> Media Session API / active media element.
            Key::Named(NamedKey::MediaPlayPause) => {
                self.dispatch_media_action("playpause");
            }
            Key::Named(NamedKey::MediaPlay) => {
                self.dispatch_media_action("play");
            }
            Key::Named(NamedKey::MediaPause) => {
                self.dispatch_media_action("pause");
            }
            Key::Named(NamedKey::MediaStop) => {
                self.dispatch_media_action("stop");
            }
            Key::Named(NamedKey::MediaTrackNext) => {
                self.dispatch_media_action("nexttrack");
            }
            Key::Named(NamedKey::MediaTrackPrevious) => {
                self.dispatch_media_action("previoustrack");
            }
            // Session history, following the usual browser bindings.
            Key::Named(NamedKey::ArrowLeft) if self.modifiers.alt_key() => self.history_go(-1),
            Key::Named(NamedKey::ArrowRight) if self.modifiers.alt_key() => self.history_go(1),
            Key::Named(NamedKey::BrowserBack) => self.history_go(-1),
            Key::Named(NamedKey::BrowserForward) => self.history_go(1),
            _ => return false,
        }
        true
    }

    fn dispatch_media_action(&mut self, action: &str) -> bool {
        let handled = self
            .input_mut()
            .runtime
            .as_mut()
            .is_some_and(|rt| rt.trigger_media_action(action));
        if handled {
            self.sync_fullscreen();
            self.request_redraw();
        }
        handled
    }

    /// The browser's default for a key the page left alone.
    fn handle_page_default_key(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        key: Key,
    ) {
        let chrome_h = self.chrome_height();
        let no_mods = !self.modifiers.control_key()
            && !self.modifiers.alt_key()
            && !self.modifiers.super_key();
        match key {
            Key::Named(NamedKey::Escape) => {
                if self.fullscreen {
                    if let Some(rt) = self.input_mut().runtime.as_mut() {
                        rt.exit_fullscreen();
                    }
                    self.set_fullscreen(false);
                } else {
                    event_loop.exit();
                }
            }
            Key::Character(ref c) if no_mods && c.eq_ignore_ascii_case("k") => {
                self.dispatch_media_action("playpause");
            }
            Key::Character(ref c) if no_mods && c.eq_ignore_ascii_case("m") => {
                self.dispatch_media_action("mute");
            }
            Key::Character(ref c) if no_mods && c.eq_ignore_ascii_case("f") => {
                self.dispatch_media_action("fullscreen");
            }
            Key::Character(ref c) if no_mods && c.eq_ignore_ascii_case("j") => {
                self.dispatch_media_action("seekbackward10");
            }
            Key::Character(ref c) if no_mods && c.eq_ignore_ascii_case("l") => {
                self.dispatch_media_action("seekforward10");
            }
            Key::Named(NamedKey::ArrowLeft)
                if no_mods && (self.fullscreen || self.has_active_media()) =>
            {
                self.dispatch_media_action("seekbackward");
            }
            Key::Named(NamedKey::ArrowRight)
                if no_mods && (self.fullscreen || self.has_active_media()) =>
            {
                self.dispatch_media_action("seekforward");
            }
            Key::Named(NamedKey::ArrowDown) => {
                if self.fullscreen && self.dispatch_media_action("volumedown") {
                    return;
                }
                self.scroll_by(30.0);
            }
            Key::Named(NamedKey::ArrowUp) => {
                if self.fullscreen && self.dispatch_media_action("volumeup") {
                    return;
                }
                self.scroll_by(-30.0);
            }
            Key::Named(NamedKey::PageDown) => {
                let viewport = *self.input().viewport.borrow();
                let page = (viewport.height - chrome_h - 40.0).max(20.0);
                self.scroll_by(page);
            }
            Key::Named(NamedKey::PageUp) => {
                let viewport = *self.input().viewport.borrow();
                let page = (viewport.height - chrome_h - 40.0).max(20.0);
                self.scroll_by(-page);
            }
            Key::Named(NamedKey::Space) => {
                if (self.fullscreen || self.has_active_media())
                    && self.dispatch_media_action("playpause")
                {
                    return;
                }
                let viewport = *self.input().viewport.borrow();
                let page = (viewport.height - chrome_h - 40.0).max(20.0);
                self.scroll_by(page);
            }
            _ => {}
        }
    }
}

/// The window's key event in DOM terms (`key`, `code`, legacy `keyCode`).
fn key_input(
    event: &KeyEvent,
    modifiers: winit::keyboard::ModifiersState,
) -> crate::js_engine::KeyInput {
    use winit::keyboard::PhysicalKey;
    let key = match &event.logical_key {
        Key::Character(c) => c.to_string(),
        Key::Named(NamedKey::Space) => " ".to_string(),
        Key::Named(named) => format!("{named:?}"),
        Key::Dead(_) => "Dead".to_string(),
        Key::Unidentified(_) => "Unidentified".to_string(),
    };
    let code = match event.physical_key {
        PhysicalKey::Code(code) => format!("{code:?}"),
        PhysicalKey::Unidentified(_) => String::new(),
    };
    crate::js_engine::KeyInput {
        key_code: legacy_key_code(&event.logical_key),
        key,
        code,
        text: event.text.as_ref().map(|t| t.to_string()),
        shift: modifiers.shift_key(),
        ctrl: modifiers.control_key(),
        alt: modifiers.alt_key(),
        meta: modifiers.super_key(),
        released: event.state == ElementState::Released,
    }
}

/// `keyCode` as browsers report it for the common keys; 0 otherwise.
fn legacy_key_code(key: &Key) -> u32 {
    match key {
        Key::Character(c) => match c.chars().next().map(|c| c.to_ascii_uppercase()) {
            Some(ch @ ('A'..='Z' | '0'..='9')) if c.chars().count() == 1 => ch as u32,
            Some(',' | '<') if c.chars().count() == 1 => 188,
            Some('.' | '>') if c.chars().count() == 1 => 190,
            Some('/' | '?') if c.chars().count() == 1 => 191,
            Some('-' | '_') if c.chars().count() == 1 => 189,
            Some('=' | '+') if c.chars().count() == 1 => 187,
            _ => 0,
        },
        Key::Named(named) => match named {
            NamedKey::Backspace => 8,
            NamedKey::Tab => 9,
            NamedKey::Enter => 13,
            NamedKey::Shift => 16,
            NamedKey::Control => 17,
            NamedKey::Alt => 18,
            NamedKey::Escape => 27,
            NamedKey::Space => 32,
            NamedKey::PageUp => 33,
            NamedKey::PageDown => 34,
            NamedKey::End => 35,
            NamedKey::Home => 36,
            NamedKey::ArrowLeft => 37,
            NamedKey::ArrowUp => 38,
            NamedKey::ArrowRight => 39,
            NamedKey::ArrowDown => 40,
            NamedKey::Delete => 46,
            NamedKey::F11 => 122,
            _ => 0,
        },
        _ => 0,
    }
}
