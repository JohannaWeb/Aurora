//! The cookie jar every HTTP request shares (RFC 6265, via `cookie_store`).
//!
//! Live requests reach it through reqwest's cookie provider, which also
//! covers redirect hops. Replayed responses never touch reqwest, so
//! `fetch_response_with_method` stores their `Set-Cookie` headers here
//! directly; a replayed session builds the same jar a live one would.
//!
//! An interactive session keeps the jar in the identity's profile
//! ([`persist_for_identity`]): persistent cookies are loaded at startup and
//! the file is rewritten after every change. Session cookies (no `Expires`
//! or `Max-Age`) are never written, as in other browsers.

mod storage;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use cookie_store::{CookieStore, RawCookie};
use reqwest::header::HeaderValue;
use url::Url;

#[cfg(any(feature = "v8", test))]
pub(crate) use storage::{is_automated_run, profile_file, write_profile_file};
// Only the binary's main() calls this; the library build doesn't.
#[allow(unused_imports)]
pub(crate) use storage::persist_for_identity;

// Without a cookie-consent signal, YouTube/Google serve a stripped
// "accept cookies to see recommendations" page in place of real content
// (e.g. home's feed collapses to a single feedNudgeRenderer). Real browsers
// carry these once a user has clicked through the consent wall. Until Aurora
// handles the consent flow itself, the jar starts with them.
const CONSENT_COOKIES: &[(&str, &str)] = &[
    ("https://www.youtube.com/", "youtube.com"),
    ("https://www.google.com/", "google.com"),
    ("https://i.ytimg.com/", "ytimg.com"),
];

pub(crate) struct CookieJar {
    store: RwLock<CookieStore>,
    /// Where the jar is saved after each change; unset means memory only.
    file: OnceLock<PathBuf>,
}

impl CookieJar {
    pub(crate) fn new() -> Self {
        Self {
            store: RwLock::new(CookieStore::new()),
            file: OnceLock::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_consent_cookies() -> Self {
        let jar = Self::new();
        jar.seed_consent_cookies();
        jar
    }

    fn seed_consent_cookies(&self) {
        for (url, domain) in CONSENT_COOKIES {
            let Ok(url) = Url::parse(url) else { continue };
            for value in ["CONSENT=YES+1", "SOCS=CAI"] {
                self.store(&url, [format!("{value}; Domain={domain}; Path=/")]);
            }
        }
    }

    /// Replaces the jar with the persistent cookies saved at `path` (if the
    /// file exists), and saves every later change there. Only the first call
    /// takes effect.
    pub(super) fn persist_to(&self, path: PathBuf) {
        if self.file.get().is_some() {
            return;
        }
        match storage::load_file(&path) {
            Ok(Some(saved)) => {
                *self.store.write().unwrap_or_else(PoisonError::into_inner) = saved;
            }
            Ok(None) => {}
            Err(error) => log::warn!(
                "Aurora: cookies in {} could not be loaded, starting empty: {error}",
                path.display()
            ),
        }
        let _ = self.file.set(path);
    }

    /// Writes `store` to the jar's file, if it has one. Called with the write
    /// lock held so saves never interleave.
    fn save(&self, store: &CookieStore) {
        let Some(path) = self.file.get() else { return };
        if let Err(error) = storage::save_file(store, path) {
            log::warn!(
                "Aurora: cookies could not be saved to {}: {error}",
                path.display()
            );
        }
    }

    /// Stores the cookies in `set_cookie` headers received from `url`.
    /// Headers that don't parse, or that `url` may not set, are ignored.
    pub(crate) fn store<I, S>(&self, url: &Url, set_cookie: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let cookies: Vec<RawCookie<'static>> = set_cookie
            .into_iter()
            .filter_map(|header| RawCookie::parse(header.as_ref().to_owned()).ok())
            .filter_map(|cookie| within_one_site(cookie, url))
            .collect();
        if cookies.is_empty() {
            return;
        }
        let mut store = self.store.write().unwrap_or_else(PoisonError::into_inner);
        store.store_response_cookies(cookies.into_iter(), url);
        self.save(&store);
    }

    /// Stores the `Set-Cookie` headers of a response directly into this jar.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn store_response_headers(&self, url: &str, headers: &[(String, String)]) {
        let Ok(url) = Url::parse(url) else { return };
        self.store(
            &url,
            headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
                .map(|(_, value)| value.as_str()),
        );
    }

    /// The `Cookie` request header value for `url`, if any cookie matches.
    pub(crate) fn header_for(&self, url: &Url) -> Option<String> {
        let store = self.store.read().unwrap_or_else(PoisonError::into_inner);
        let pairs: Vec<String> = store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    /// `document.cookie` for a document at `url`: the cookies a request to it
    /// would send, minus HttpOnly ones.
    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-cookie>
    #[cfg(any(feature = "v8", test))]
    pub(crate) fn script_cookies(&self, url: &Url) -> String {
        if !is_http(url) {
            return String::new();
        }
        let store = self.store.read().unwrap_or_else(PoisonError::into_inner);
        store
            .matches(url)
            .into_iter()
            .filter(|cookie| !cookie.http_only().unwrap_or(false))
            .map(|cookie| {
                let (name, value) = cookie.name_value();
                format!("{name}={value}")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Setting `document.cookie`: stores one cookie as if received from
    /// `url` by a non-HTTP API (RFC 6265 §5.3 steps 10-11), so it may neither
    /// be HttpOnly nor replace an HttpOnly cookie of the same name.
    #[cfg(any(feature = "v8", test))]
    pub(crate) fn set_script_cookie(&self, url: &Url, cookie: &str) {
        if !is_http(url) {
            return;
        }
        let Some(raw) = RawCookie::parse(cookie.to_owned())
            .ok()
            .and_then(|cookie| within_one_site(cookie, url))
        else {
            return;
        };
        if raw.http_only().unwrap_or(false) {
            return;
        }
        let mut store = self.store.write().unwrap_or_else(PoisonError::into_inner);
        let shadows_http_only = store
            .matches(url)
            .into_iter()
            .any(|existing| existing.name() == raw.name() && existing.http_only().unwrap_or(false));
        if !shadows_http_only {
            store.store_response_cookies(std::iter::once(raw), url);
            self.save(&store);
        }
    }
}

/// Refuses a cookie for a public suffix such as `co.uk`, which every site
/// below it would receive. A host that is itself a public suffix may set one,
/// for that host alone.
/// <https://httpwg.org/http-extensions/draft-ietf-httpbis-rfc6265bis.html#name-storage-model>
fn within_one_site(mut cookie: RawCookie<'static>, url: &Url) -> Option<RawCookie<'static>> {
    let Some(domain) = cookie.domain() else {
        return Some(cookie);
    };
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    if psl::suffix_str(&domain) == Some(domain.as_str()) {
        if url.host_str() != Some(domain.as_str()) {
            return None;
        }
        cookie.unset_domain();
    }
    Some(cookie)
}

#[cfg(any(feature = "v8", test))]
fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

impl reqwest::cookie::CookieStore for CookieJar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        self.store(url, headers.filter_map(|value| value.to_str().ok()));
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        self.header_for(url)
            .and_then(|header| HeaderValue::from_str(&header).ok())
    }
}

pub(crate) static JAR: LazyLock<Arc<CookieJar>> = LazyLock::new(|| {
    let jar = CookieJar::new();
    if matches!(
        std::env::var("AURORA_COMPAT_YOUTUBE_CONSENT").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    ) {
        jar.seed_consent_cookies();
    }
    Arc::new(jar)
});

/// Stores the `Set-Cookie` headers of a response that did not come through
/// reqwest (a replayed one).
pub(super) fn store_response_headers(url: &str, headers: &[(String, String)]) {
    let Ok(url) = Url::parse(url) else { return };
    JAR.store(
        &url,
        headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value.as_str()),
    );
}
