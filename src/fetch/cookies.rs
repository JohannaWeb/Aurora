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

use std::fs;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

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

pub(crate) struct CookieJar {
    store: RwLock<CookieStore>,
    /// Where the jar is saved after each change; unset means memory only.
    file: OnceLock<PathBuf>,
}

impl CookieJar {
    fn new() -> Self {
        Self {
            store: RwLock::new(CookieStore::new()),
            file: OnceLock::new(),
        }
    }

    fn with_consent_cookies() -> Self {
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
    /// file exists), keeps the consent cookies, and saves every later change
    /// there. Only the first call takes effect.
    fn persist_to(&self, path: PathBuf) {
        if self.file.get().is_some() {
            return;
        }
        match load_file(&path) {
            Ok(Some(saved)) => {
                *self.store.write().unwrap_or_else(PoisonError::into_inner) = saved;
                self.seed_consent_cookies();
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
        if let Err(error) = save_file(store, path) {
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
            .collect();
        if cookies.is_empty() {
            return;
        }
        let mut store = self.store.write().unwrap_or_else(PoisonError::into_inner);
        store.store_response_cookies(cookies.into_iter(), url);
        self.save(&store);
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

fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn load_file(path: &Path) -> Result<Option<CookieStore>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    cookie_store::serde::json::load(BufReader::new(file))
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Saves the persistent, unexpired cookies: written to a sibling temp file
/// (owner-only on Unix) and renamed over `path`, so a crash mid-write never
/// leaves a truncated jar.
fn save_file(store: &CookieStore, path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp).map_err(|error| error.to_string())?;
    cookie_store::serde::json::save(store, &mut file).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())?;
    fs::rename(&tmp, path).map_err(|error| error.to_string())
}

/// `<data dir>/aurora/profiles/<did>/<filename>`, where the data dir is
/// `$XDG_DATA_HOME` or `~/.local/share`. Characters other than ASCII
/// letters, digits, `-` and `_` in the DID become `_`.
#[allow(dead_code)]
pub(crate) fn profile_file(did: &str, filename: &str) -> Option<PathBuf> {
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    let profile: String = did
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(
        data_dir
            .join("aurora/profiles")
            .join(profile)
            .join(filename),
    )
}

#[cfg(test)]
fn profile_cookie_file(did: &str) -> Option<PathBuf> {
    profile_file(did, "cookies.json")
}

/// Whether this run is automated (replay, recording, screenshot, or headless)
/// and must stay isolated from the user's on-disk profile state.
#[allow(dead_code)]
pub(crate) fn is_automated_run() -> bool {
    [
        "AURORA_REPLAY",
        "AURORA_RECORD",
        "AURORA_SCREENSHOT",
        "AURORA_HEADLESS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
}

/// Keeps the shared jar in `did`'s profile across runs. Does nothing for
/// recorded, replayed, headless or screenshot runs: those must start from the
/// same state every time and must not touch the user's cookies.
// Only the binary's main() calls this; the library build doesn't.
#[allow(dead_code)]
pub(crate) fn persist_for_identity(did: &str) {
    if is_automated_run() {
        return;
    }
    if let Some(path) = profile_file(did, "cookies.json") {
        log::info!("Aurora: cookies persist in {}", path.display());
        JAR.persist_to(path);
    }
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
    fn persistent_cookies_survive_a_restart_and_session_ones_do_not() {
        let dir = std::env::temp_dir().join(format!("aurora-cookies-{}", std::process::id()));
        let path = dir.join("profile/cookies.json");
        let _ = fs::remove_dir_all(&dir);
        let page = url("https://www.youtube.com/");

        let first = CookieJar::with_consent_cookies();
        first.persist_to(path.clone());
        first.store(
            &page,
            [
                "VISITOR=v1; Max-Age=3600; HttpOnly",
                "YSC=session",
                "PREF=f1; Max-Age=3600",
            ],
        );
        first.set_script_cookie(&page, "PREF=f2; Max-Age=3600");

        let second = CookieJar::with_consent_cookies();
        second.persist_to(path.clone());
        let sent = second.header_for(&page).unwrap_or_default();
        for expected in ["VISITOR=v1", "PREF=f2", "CONSENT=YES+1", "SOCS=CAI"] {
            assert!(sent.contains(expected), "{expected} missing from {sent}");
        }
        assert!(!sent.contains("YSC"), "{sent}");
        assert!(!dir.join("profile/cookies.json.tmp").exists());

        fs::write(&path, "not json").expect("write");
        let third = CookieJar::with_consent_cookies();
        third.persist_to(path);
        let sent = third.header_for(&page).unwrap_or_default();
        assert!(
            sent.contains("CONSENT=YES+1") && !sent.contains("VISITOR"),
            "{sent}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_file_uses_a_sanitized_did() {
        let path = profile_cookie_file("did:human:jo/../x").expect("HOME is set in tests");
        assert!(
            path.ends_with("aurora/profiles/did_human_jo____x/cookies.json"),
            "{}",
            path.display()
        );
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
