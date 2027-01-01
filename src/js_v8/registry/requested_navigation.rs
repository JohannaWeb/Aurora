use std::cell::RefCell;

use url::Url;

use super::NodeRegistry;

/// The navigation that a page's script, link or form asked for last, until the
/// window performs it. What the user opens doesn't come through here.
#[derive(Default)]
pub(in crate::js_v8) struct RequestedNavigation(RefCell<Option<Url>>);

impl RequestedNavigation {
    /// The page at `address` once more, whatever it is.
    pub(in crate::js_v8) fn reload(&self, address: Url) {
        self.0.replace(Some(address));
    }

    pub(in crate::js_v8) fn take(&self) -> Option<Url> {
        self.0.take()
    }
}

impl NodeRegistry {
    /// Asks the window to leave this page for `target`, if the page may send
    /// the user there.
    pub(in crate::js_v8) fn navigate(&self, target: Url) {
        if may_navigate(&self.url.borrow(), &target) {
            self.requested_navigation.0.replace(Some(target));
        } else {
            let scheme = target.scheme();
            log::warn!(target: "aurora::js", "a page may not navigate to a {scheme}: URL");
        }
    }
}

/// Like other browsers, Aurora lets no page put a document of its own making
/// in its place (`data:`), and no site open the user's files.
fn may_navigate(page: &Url, target: &Url) -> bool {
    match target.scheme() {
        "http" | "https" => true,
        "file" => page.scheme() == "file",
        _ => false,
    }
}
