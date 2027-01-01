use url::Url;

use super::origin_policy::is_same_origin;

/// Who asks for a request. What they may see of the answer depends on it, so
/// not knowing a page's origin is not the same as nobody asking.
#[derive(Debug, Clone)]
pub(crate) enum Requester {
    /// The user opens a page. No script gets to see the answer.
    User,
    /// A page or worker with a web origin, and its address.
    Page(Url),
    /// A page or worker with an opaque origin, a stranger to every site:
    /// `data:`, `file:`, `about:blank`, sandboxed, or without an address.
    /// <https://html.spec.whatwg.org/multipage/browsers.html#concept-origin-opaque>
    Opaque,
}

impl Requester {
    /// The page or worker whose origin comes from `address`.
    pub(super) fn page(address: Option<&str>) -> Self {
        match address.and_then(|address| Url::parse(address).ok()) {
            Some(url) if matches!(url.scheme(), "http" | "https") => Self::Page(url),
            _ => Self::Opaque,
        }
    }

    /// The address of a page with a web origin.
    pub(super) fn url(&self) -> Option<&Url> {
        match self {
            Self::Page(url) => Some(url),
            Self::User | Self::Opaque => None,
        }
    }

    pub(super) fn is_same_origin(&self, target: &Url) -> bool {
        self.url().is_some_and(|page| is_same_origin(page, target))
    }

    /// <https://html.spec.whatwg.org/multipage/browsers.html#ascii-serialisation-of-an-origin>
    pub(super) fn serialized_origin(&self) -> String {
        match self.url() {
            Some(page) => page.origin().ascii_serialization(),
            None => "null".to_string(),
        }
    }
}
