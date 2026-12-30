use crate::clipboard;
use crate::js_engine::KeyInput;
use crate::text_edit::{Action, Step, TextEdit};
use crate::window::app::AuroraApp;

impl AuroraApp {
    /// Opens the panel with the page's address, selected: typing replaces it.
    pub(super) fn edit_address(&mut self) {
        let mut edit = TextEdit::new(self.input().address());
        // The caret is in front, so that the host can be seen.
        edit.select(edit.text().len(), 0);
        self.url_edit = Some(edit);
        self.request_redraw();
    }

    /// Keys while an address is being typed. Returns true when the key was
    /// consumed by the editor; what is left are the browser's own shortcuts.
    pub(super) fn handle_url_edit_key(&mut self, key: &KeyInput) -> bool {
        let Some(edit) = self.url_edit.as_mut() else {
            return false;
        };
        if key.key == "Escape" {
            self.url_edit = None;
            return true;
        }
        // Alt with an arrow goes back and forward.
        let travels = key.alt && key.key.starts_with("Arrow");
        let Some(action) = Action::of(key).filter(|_| !travels) else {
            return false;
        };
        match action {
            Action::Insert(text) => edit.replace(edit.range(), text),
            Action::Enter => {
                let typed = normalize_typed_url(edit.text());
                self.url_edit = None;
                if let Some(url) = typed {
                    self.navigate_new(&url);
                }
            }
            Action::Delete(step, way) => edit.replace(edit.deletion(step, way), ""),
            Action::Move { step, way, extend } => edit.step(step, way, extend),
            Action::MoveLine { way, extend } => edit.step(Step::All, way, extend),
            Action::SelectAll => edit.select_all(),
            Action::Copy | Action::Cut => {
                if !edit.range().is_empty() {
                    clipboard::write_text(edit.selected().to_owned());
                }
                if action == Action::Cut {
                    edit.replace(edit.range(), "");
                }
            }
            Action::Paste => {
                // An address that was broken into lines is still one.
                let text = clipboard::read_text().unwrap_or_default();
                edit.replace(edit.range(), &text.replace(['\r', '\n'], ""));
            }
            Action::Undo | Action::Redo => {}
        }
        true
    }

    /// The button went down on the panel: puts the caret there.
    pub(super) fn press_address(&mut self) {
        let point = (self.mouse_x as f32, self.mouse_y as f32);
        let (clicks, extend) = (self.clicks.count(), self.modifiers.shift_key());
        if let Some(edit) = self.url_edit.as_mut()
            && let Some((anchor, focus)) = self.chrome.press_address(point, clicks, extend)
        {
            edit.select(anchor, focus);
            self.selecting_address = true;
            self.request_redraw();
        }
    }

    /// The pointer moved while the button is held that went down on the panel.
    pub(super) fn drag_address(&mut self) {
        let point = (self.mouse_x as f32, self.mouse_y as f32);
        if self.selecting_address
            && let Some(edit) = self.url_edit.as_mut()
            && let Some((anchor, focus)) = self.chrome.drag_address(point)
        {
            edit.select(anchor, focus);
            self.request_redraw();
        }
    }
}

/// Turn what was typed in the address bar into a navigable URL: schemed input
/// passes through, anything else is assumed to be a host and gets `https://`.
/// Returns None when there is nothing to navigate to.
fn normalize_typed_url(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    if typed.contains("://") {
        return Some(typed.to_string());
    }
    Some(format!("https://{typed}"))
}

#[cfg(test)]
mod tests {
    use super::normalize_typed_url;

    #[test]
    fn normalize_typed_url_handles_schemes_hosts_and_junk() {
        assert_eq!(
            normalize_typed_url("https://example.com/a"),
            Some("https://example.com/a".to_string())
        );
        assert_eq!(
            normalize_typed_url("http://localhost:8000"),
            Some("http://localhost:8000".to_string())
        );
        assert_eq!(
            normalize_typed_url("example.com/path?q=1"),
            Some("https://example.com/path?q=1".to_string())
        );
        assert_eq!(
            normalize_typed_url("  example.com  "),
            Some("https://example.com".to_string())
        );
        assert_eq!(normalize_typed_url(""), None);
        assert_eq!(normalize_typed_url("   "), None);
    }
}
