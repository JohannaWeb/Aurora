use crate::window::app::AuroraApp;
use winit::keyboard::{Key, NamedKey};

impl AuroraApp {
    /// Keys while the address bar is focused. Returns true when the key was
    /// consumed by the editor.
    pub(super) fn handle_url_edit_key(&mut self, key: &Key) -> bool {
        if self.modifiers.control_key() {
            return false;
        }
        match key {
            Key::Character(c) => {
                if let Some(buffer) = self.url_edit.as_mut() {
                    buffer.push_str(c);
                }
                true
            }
            Key::Named(NamedKey::Space) => {
                if let Some(buffer) = self.url_edit.as_mut() {
                    buffer.push(' ');
                }
                true
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(buffer) = self.url_edit.as_mut() {
                    buffer.pop();
                }
                true
            }
            Key::Named(NamedKey::Escape) => {
                self.url_edit = None;
                true
            }
            Key::Named(NamedKey::Enter) => {
                let typed = self.url_edit.take().unwrap_or_default();
                if let Some(url) = normalize_typed_url(&typed) {
                    self.navigate_new(&url);
                }
                true
            }
            // No caret movement yet; swallow these so they don't scroll the
            // page out from under the user mid-edit.
            Key::Named(
                NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::PageUp
                | NamedKey::PageDown,
            ) => true,
            _ => false,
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
