//! The cookie jar every HTTP request shares (RFC 6265, via `cookie_store`).
//!
//! Live requests reach it through reqwest's cookie provider, which also
//! covers redirect hops. Replayed responses never touch reqwest, so
//! `fetch_response_with_method` stores their `Set-Cookie` headers here
//! directly; a replayed session builds the same jar a live one would.

use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use cookie_store::{CookieStore, RawCookie};
use reqwest::header::HeaderValue;
use url::Url;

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

pub(crate) struct CookieJar(RwLock<CookieStore>);

impl CookieJar {
    fn new() -> Self {
        Self(RwLock::new(CookieStore::new()))
    }

    fn with_consent_cookies() -> Self {
        let jar = Self::new();
        for (url, domain) in CONSENT_COOKIES {
            let Ok(url) = Url::parse(url) else { continue };
            for value in ["CONSENT=YES+1", "SOCS=CAI"] {
                jar.store(&url, [format!("{value}; Domain={domain}; Path=/")]);
            }
        }
        jar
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
            .collect();
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .store_response_cookies(cookies.into_iter(), url);
    }

    /// The `Cookie` request header value for `url`, if any cookie matches.
    pub(crate) fn header_for(&self, url: &Url) -> Option<String> {
        let store = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let pairs: Vec<String> = store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    /// `document.cookie` for a document at `url`: the cookies a request to it
    /// would send, minus HttpOnly ones.
    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-cookie>
    pub(crate) fn script_cookies(&self, url: &Url) -> String {
        if !is_http(url) {
            return String::new();
        }
        let store = self.0.read().unwrap_or_else(PoisonError::into_inner);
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
    pub(crate) fn set_script_cookie(&self, url: &Url, cookie: &str) {
        if !is_http(url) {
            return;
        }
        let Ok(raw) = RawCookie::parse(cookie.to_owned()) else {
            return;
        };
        if raw.http_only().unwrap_or(false) {
            return;
        }
        let mut store = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let shadows_http_only = store
            .matches(url)
            .into_iter()
            .any(|existing| existing.name() == raw.name() && existing.http_only().unwrap_or(false));
        if !shadows_http_only {
            store.store_response_cookies(std::iter::once(raw), url);
        }
    }
}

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

pub(crate) static JAR: LazyLock<Arc<CookieJar>> =
    LazyLock::new(|| Arc::new(CookieJar::with_consent_cookies()));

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

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).expect("test URL")
    }

    #[test]
    fn stores_and_sends_cookies_by_domain_and_path() {
        let jar = CookieJar::new();
        jar.store(
            &url("https://www.youtube.com/results"),
            [
                "YSC=abc; Domain=.youtube.com; Path=/; Secure; HttpOnly",
                "PREF=f6=40; Path=/results",
                "EVIL=1; Domain=google.com",
            ],
        );

        assert_eq!(
            jar.header_for(&url("https://m.youtube.com/watch"))
                .as_deref(),
            Some("YSC=abc")
        );
        let results = jar
            .header_for(&url("https://www.youtube.com/results?q=1"))
            .unwrap_or_default();
        assert!(results.contains("YSC=abc") && results.contains("PREF=f6=40"));
        // Secure cookies stay off plain HTTP; foreign domains were rejected.
        assert_eq!(jar.header_for(&url("http://www.youtube.com/")), None);
        assert_eq!(jar.header_for(&url("https://www.google.com/")), None);
    }

    #[test]
    fn later_cookies_replace_and_expired_ones_delete() {
        let jar = CookieJar::new();
        let page = url("https://example.com/");
        jar.store(&page, ["a=1", "b=2"]);
        jar.store(&page, ["a=3", "b=; Max-Age=0"]);
        assert_eq!(jar.header_for(&page).as_deref(), Some("a=3"));
    }

    #[test]
    fn consent_cookies_are_seeded_for_google_hosts_only() {
        let jar = CookieJar::with_consent_cookies();
        for host in [
            "https://www.youtube.com/",
            "https://i.ytimg.com/vi/x.jpg",
            "https://accounts.google.com/",
        ] {
            let header = jar.header_for(&url(host)).unwrap_or_default();
            assert!(
                header.contains("CONSENT=YES+1") && header.contains("SOCS=CAI"),
                "{host}: {header}"
            );
        }
        assert_eq!(jar.header_for(&url("https://example.com/")), None);
    }

    #[test]
    fn script_cookies_hide_and_cannot_touch_http_only_ones() {
        let jar = CookieJar::new();
        let page = url("https://www.youtube.com/watch?v=1");
        jar.store(&page, ["YSC=server; HttpOnly", "PREF=a"]);

        jar.set_script_cookie(&page, "PREF=b; Path=/");
        jar.set_script_cookie(&page, "js=1; Max-Age=600");
        jar.set_script_cookie(&page, "YSC=script");
        jar.set_script_cookie(&page, "sneaky=1; HttpOnly");
        jar.set_script_cookie(&page, "=");

        let visible = jar.script_cookies(&page);
        let mut names: Vec<&str> = visible.split("; ").collect();
        names.sort_unstable();
        assert_eq!(names, ["PREF=b", "js=1"]);
        let sent = jar.header_for(&page).unwrap_or_default();
        assert!(
            sent.contains("YSC=server") && !sent.contains("sneaky"),
            "{sent}"
        );

        jar.set_script_cookie(&page, "js=; Max-Age=0");
        assert_eq!(jar.script_cookies(&page), "PREF=b");
        assert_eq!(jar.script_cookies(&url("about:blank")), "");
    }

    #[test]
    fn replayed_set_cookie_headers_reach_the_shared_jar() {
        store_response_headers(
            "https://replay.cookies.test/page",
            &[
                ("content-type".into(), "text/html".into()),
                ("Set-Cookie".into(), "VISITOR=v1; Path=/".into()),
            ],
        );
        assert_eq!(
            JAR.header_for(&url("https://replay.cookies.test/next"))
                .as_deref(),
            Some("VISITOR=v1")
        );
    }
}
