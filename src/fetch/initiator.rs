//! Who asked for a request and what for: the parts of a Fetch request that
//! decide its `Accept`, `Origin`, `Referer` and `Sec-Fetch-*` headers.

use reqwest::Method;
use url::Url;

use super::FetchError;
use super::origin_policy::{FetchDestination, is_loopback_trustworthy};
use super::requester::Requester;

/// <https://fetch.spec.whatwg.org/#concept-request-mode>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Navigate,
    SameOrigin,
    NoCors,
    Cors,
}

/// <https://fetch.spec.whatwg.org/#concept-request-redirect-mode>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedirectMode {
    Follow,
    Error,
    Manual,
}

/// How a request's URLs relate to the page that asked, closest first:
/// <https://w3c.github.io/webappsec-fetch-metadata/#sec-fetch-site-header>.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Relation {
    /// The user asked, not a page.
    None,
    SameOrigin,
    SameSite,
    CrossSite,
}

#[derive(Debug, Clone)]
pub struct Initiator {
    requester: Requester,
    destination: FetchDestination,
    mode: Mode,
    redirect: RedirectMode,
}

impl Initiator {
    fn new(requester: Requester, destination: FetchDestination, mode: Mode) -> Self {
        Self {
            requester,
            destination,
            mode,
            redirect: RedirectMode::Follow,
        }
    }

    /// `fetch()` on `document` with those options.
    pub(crate) fn script(document: Option<&str>, mode: Mode, redirect: RedirectMode) -> Self {
        Self {
            redirect,
            ..Self::new(Requester::page(document), FetchDestination::Connect, mode)
        }
    }

    /// The user opening a page.
    pub(crate) fn user() -> Self {
        Self::new(Requester::User, FetchDestination::Document, Mode::Navigate)
    }

    /// An `<iframe>` on `document` loading its page.
    pub(crate) fn frame(document: &str) -> Self {
        let parent = Requester::page(Some(document));
        Self::new(parent, FetchDestination::Frame, Mode::Navigate)
    }

    /// `document` starting a worker.
    pub(crate) fn worker(document: &str) -> Self {
        let page = Requester::page(Some(document));
        Self::new(page, FetchDestination::Worker, Mode::SameOrigin)
    }

    /// `document` loading one of its resources.
    pub(crate) fn resource(document: Option<&str>, destination: FetchDestination) -> Self {
        // Fonts are the resources whose bytes a page can only use with CORS.
        let mode = match destination {
            FetchDestination::Font => Mode::Cors,
            _ => Mode::NoCors,
        };
        Self::new(Requester::page(document), destination, mode)
    }

    pub(super) fn requester(&self) -> &Requester {
        &self.requester
    }

    pub(super) fn destination(&self) -> FetchDestination {
        self.destination
    }

    pub(crate) fn mode(&self) -> Mode {
        self.mode
    }

    pub(crate) fn redirect(&self) -> RedirectMode {
        self.redirect
    }

    /// Whether a cached response, which is from the end of the redirects, can
    /// answer the request.
    pub(super) fn follows_redirects(&self) -> bool {
        self.redirect == RedirectMode::Follow
    }

    /// Whether the request may go to `target` at all.
    pub(super) fn authorize(&self, target: &Url) -> Result<(), FetchError> {
        if self.mode == Mode::SameOrigin && !self.requester.is_same_origin(target) {
            return Err(FetchError::CapabilityDenied("not a same-origin URL"));
        }
        if self.mode == Mode::NoCors && self.redirect != RedirectMode::Follow {
            return Err(FetchError::CapabilityDenied(
                "no-cors requests must follow redirects",
            ));
        }
        Ok(())
    }

    /// The default `Accept`: step 13 of <https://fetch.spec.whatwg.org/#fetching>.
    pub(super) fn accept(&self) -> &'static str {
        match self.destination {
            FetchDestination::Document | FetchDestination::Frame => super::http::DOCUMENT_ACCEPT,
            FetchDestination::Style => "text/css,*/*;q=0.1",
            FetchDestination::Image => "image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5",
            _ => "*/*",
        }
    }

    pub(super) fn site(&self, target: &Url) -> Relation {
        match &self.requester {
            Requester::User => Relation::None,
            page if page.is_same_origin(target) => Relation::SameOrigin,
            Requester::Page(page) if is_same_site(page, target) => Relation::SameSite,
            Requester::Page(_) | Requester::Opaque => Relation::CrossSite,
        }
    }

    /// `Origin`, `Referer` and `Sec-Fetch-*` for a request to `target`, whose
    /// URLs so far were at most as far away as `site`.
    pub(super) fn headers(
        &self,
        target: &Url,
        method: &Method,
        site: Relation,
    ) -> Vec<(&'static str, String)> {
        let mut headers = Vec::new();
        let (origin, referer) = self.origin_and_referer(target, method);
        headers.extend(origin.map(|origin| ("origin", origin)));
        headers.extend(referer.map(|referer| ("referer", referer)));
        // <https://w3c.github.io/webappsec-fetch-metadata/#abstract-opdef-set-dest>:
        // only to URLs a network attacker cannot answer for.
        if target.scheme() != "https" && !is_loopback_trustworthy(target) {
            return headers;
        }
        let destination = match self.destination {
            FetchDestination::Document => "document",
            FetchDestination::Frame => "iframe",
            FetchDestination::Script => "script",
            FetchDestination::Worker => "worker",
            FetchDestination::Style => "style",
            FetchDestination::Image => "image",
            FetchDestination::Font => "font",
            FetchDestination::Video => "video",
            FetchDestination::Connect => "empty",
        };
        let mode = match self.mode {
            Mode::Navigate => "navigate",
            Mode::SameOrigin => "same-origin",
            Mode::NoCors => "no-cors",
            Mode::Cors => "cors",
        };
        let site = match site {
            Relation::None => "none",
            Relation::SameOrigin => "same-origin",
            Relation::SameSite => "same-site",
            Relation::CrossSite => "cross-site",
        };
        headers.push(("sec-fetch-dest", destination.to_string()));
        headers.push(("sec-fetch-mode", mode.to_string()));
        headers.push(("sec-fetch-site", site.to_string()));
        if matches!(self.requester, Requester::User) && self.mode == Mode::Navigate {
            headers.push(("sec-fetch-user", "?1".to_string()));
        }
        headers
    }

    /// `Origin` (<https://fetch.spec.whatwg.org/#append-a-request-origin-header>)
    /// and `Referer` under the default referrer policy,
    /// `strict-origin-when-cross-origin`.
    fn origin_and_referer(
        &self,
        target: &Url,
        method: &Method,
    ) -> (Option<String>, Option<String>) {
        let is_http = matches!(target.scheme(), "http" | "https");
        if !is_http || matches!(self.requester, Requester::User) {
            return (None, None);
        }
        let origin = self.requester.serialized_origin();
        let same_origin = self.requester.is_same_origin(target);
        let referer = self.requester.url().and_then(|document| {
            if same_origin {
                let mut page = document.clone();
                page.set_fragment(None);
                // Neither can fail: the URL has a host.
                let _ = page.set_username("");
                let _ = page.set_password(None);
                return Some(page.into());
            }
            let downgrade = document.scheme() == "https" && target.scheme() == "http";
            (!downgrade).then(|| format!("{origin}/"))
        });
        let cors = self.mode == Mode::Cors && !same_origin;
        let sends_origin = cors || !matches!(*method, Method::GET | Method::HEAD);
        (sends_origin.then_some(origin), referer)
    }

    /// `headers` with the ones above, which a response's `Vary` can name.
    pub(super) fn cache_headers(
        &self,
        target: &Url,
        method: &str,
        headers: &[(String, String)],
    ) -> Vec<(String, String)> {
        let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
        let own = self.headers(target, &method, self.site(target));
        headers
            .iter()
            .cloned()
            .chain(
                own.into_iter()
                    .map(|(name, value)| (name.to_string(), value)),
            )
            .collect()
    }
}

/// <https://html.spec.whatwg.org/multipage/browsers.html#same-site>
fn is_same_site(a: &Url, b: &Url) -> bool {
    let (Some(host_a), Some(host_b)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    let registrable = |url: &Url| match url.host() {
        Some(url::Host::Domain(host)) => psl::domain_str(host).map(str::to_string),
        _ => None,
    };
    a.scheme() == b.scheme()
        && (host_a == host_b || registrable(a).is_some_and(|site| registrable(b) == Some(site)))
}
