//! In-memory HTTP cache with conditional revalidation (RFC 9111).
//!
//! Caches `GET` responses according to `Cache-Control` (`max-age`, `no-cache`,
//! `no-store`), `Expires`, `Age`, `Vary`, `ETag`, and `Last-Modified`. Stale
//! entries that carry validators trigger conditional requests (`If-None-Match`
//! / `If-Modified-Since`) and merge `304 Not Modified` header updates back into
//! the cached representation. Unsafe methods invalidate the target URL.
//!
//! Replay and recording bypass this cache so offline captures and scorecards
//! stay deterministic.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::DateTime;

use super::http::HttpResponse;

const MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;

pub(super) enum CacheLookup {
    Miss,
    Fresh(HttpResponse),
    Stale(Revalidate),
}

pub(super) struct Revalidate {
    pub(super) entry: HttpResponse,
    pub(super) validators: Vec<(String, String)>,
}

struct CachedEntry {
    response: HttpResponse,
    expires_at: Instant,
    etag: Option<String>,
    last_modified: Option<String>,
    /// Selected request header values that must match (`Vary` excluding
    /// `Accept-Encoding`, which reqwest manages uniformly).
    vary_headers: Vec<(String, String)>,
    last_used: u64,
}

#[derive(Default)]
pub(super) struct HttpCache {
    entries: HashMap<String, CachedEntry>,
    total_bytes: usize,
    tick: u64,
}

impl HttpCache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub(super) fn lookup(
        &mut self,
        method: &str,
        url: &str,
        request_headers: &[(String, String)],
        now: Instant,
    ) -> CacheLookup {
        if !method.eq_ignore_ascii_case("GET") {
            if is_unsafe_method(method) {
                self.remove(url);
            }
            return CacheLookup::Miss;
        }
        if has_header(request_headers, "range")
            || has_header(request_headers, "if-none-match")
            || has_header(request_headers, "if-modified-since")
        {
            return CacheLookup::Miss;
        }
        let req_cc = CacheControl::parse(header_values(request_headers, "cache-control"));
        if req_cc.no_store {
            return CacheLookup::Miss;
        }

        let Some(entry) = self.entries.get(url) else {
            return CacheLookup::Miss;
        };
        if !vary_matches(&entry.vary_headers, request_headers) {
            return CacheLookup::Miss;
        }

        let force_revalidate = req_cc.no_cache || req_cc.max_age == Some(0);
        if !force_revalidate && now < entry.expires_at {
            let tick = self.next_tick();
            let entry = self.entries.get_mut(url).expect("checked present");
            entry.last_used = tick;
            return CacheLookup::Fresh(entry.response.clone());
        }

        let mut validators = Vec::new();
        if let Some(etag) = &entry.etag {
            validators.push(("if-none-match".to_string(), etag.clone()));
        }
        if let Some(last_modified) = &entry.last_modified {
            validators.push(("if-modified-since".to_string(), last_modified.clone()));
        }
        if validators.is_empty() {
            return CacheLookup::Miss;
        }
        CacheLookup::Stale(Revalidate {
            entry: entry.response.clone(),
            validators,
        })
    }

    pub(super) fn store(
        &mut self,
        method: &str,
        url: &str,
        request_headers: &[(String, String)],
        response: &HttpResponse,
        now: Instant,
    ) {
        if !method.eq_ignore_ascii_case("GET") {
            return;
        }
        if has_header(request_headers, "range") {
            return;
        }
        let req_cc = CacheControl::parse(header_values(request_headers, "cache-control"));
        if req_cc.no_store {
            return;
        }
        if !is_cacheable_status(response.status) {
            return;
        }
        let resp_cc = CacheControl::parse(header_values(&response.headers, "cache-control"));
        if resp_cc.no_store {
            self.remove(url);
            return;
        }
        let Some(vary_headers) = extract_vary_headers(&response.headers, request_headers) else {
            // `Vary: *` is never reusable.
            self.remove(url);
            return;
        };

        let etag = first_header(&response.headers, "etag").map(str::to_owned);
        let last_modified = first_header(&response.headers, "last-modified").map(str::to_owned);
        let Some(lifetime) = freshness_lifetime(&response.headers, &resp_cc, etag.is_some() || last_modified.is_some()) else {
            return;
        };

        if response.body.len() > MAX_ENTRY_BYTES {
            self.remove(url);
            return;
        }

        let initial_age = first_header(&response.headers, "age")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::ZERO);
        let expires_at = now + lifetime.saturating_sub(initial_age);
        let tick = self.next_tick();

        self.remove(url);
        self.evict_for(response.body.len());
        self.total_bytes += response.body.len();
        self.entries.insert(
            url.to_owned(),
            CachedEntry {
                response: response.clone(),
                expires_at,
                etag,
                last_modified,
                vary_headers,
                last_used: tick,
            },
        );
    }

    /// Merges a `304 Not Modified` response's headers into the cached entry,
    /// refreshes its freshness window, and returns the updated `HttpResponse`.
    pub(super) fn apply_not_modified(
        &mut self,
        url: &str,
        request_headers: &[(String, String)],
        cached: HttpResponse,
        not_modified: &HttpResponse,
        now: Instant,
    ) -> HttpResponse {
        let mut refreshed = cached;
        refreshed.headers = merge_304_headers(&refreshed.headers, &not_modified.headers);
        self.store("GET", url, request_headers, &refreshed, now);
        refreshed
    }

    fn remove(&mut self, url: &str) {
        if let Some(old) = self.entries.remove(url) {
            self.total_bytes = self.total_bytes.saturating_sub(old.response.body.len());
        }
    }

    fn evict_for(&mut self, incoming_bytes: usize) {
        while (self.total_bytes + incoming_bytes > MAX_CACHE_BYTES
            || self.entries.len() >= MAX_ENTRIES)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
        {
            self.remove(&oldest_key);
        }
    }
}

static CACHE: LazyLock<Mutex<HttpCache>> = LazyLock::new(|| Mutex::new(HttpCache::default()));

pub(super) fn lookup(
    method: &str,
    url: &str,
    request_headers: &[(String, String)],
) -> CacheLookup {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .lookup(method, url, request_headers, Instant::now())
}

pub(super) fn store(
    method: &str,
    url: &str,
    request_headers: &[(String, String)],
    response: &HttpResponse,
) {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .store(method, url, request_headers, response, Instant::now());
}

pub(super) fn apply_not_modified(
    url: &str,
    request_headers: &[(String, String)],
    cached: HttpResponse,
    not_modified: &HttpResponse,
) -> HttpResponse {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .apply_not_modified(url, request_headers, cached, not_modified, Instant::now())
}

#[derive(Default)]
struct CacheControl {
    no_store: bool,
    no_cache: bool,
    max_age: Option<u64>,
}

impl CacheControl {
    fn parse<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut cc = Self::default();
        for header in values {
            for token in header.split(',') {
                let token = token.trim();
                if token.is_empty() {
                    continue;
                }
                let (name, value) = match token.split_once('=') {
                    Some((n, v)) => (n.trim(), Some(v.trim().trim_matches('"'))),
                    None => (token, None),
                };
                if name.eq_ignore_ascii_case("no-store") {
                    cc.no_store = true;
                } else if name.eq_ignore_ascii_case("no-cache") {
                    cc.no_cache = true;
                } else if name.eq_ignore_ascii_case("max-age")
                    && let Some(secs) = value.and_then(|v| v.parse::<u64>().ok())
                {
                    cc.max_age = Some(secs);
                }
            }
        }
        cc
    }
}

fn freshness_lifetime(
    headers: &[(String, String)],
    cc: &CacheControl,
    has_validator: bool,
) -> Option<Duration> {
    if cc.no_cache {
        return has_validator.then_some(Duration::ZERO);
    }
    if let Some(secs) = cc.max_age {
        return Some(Duration::from_secs(secs));
    }
    if let Some(expires_raw) = first_header(headers, "expires") {
        let expires = parse_http_date(expires_raw);
        let base = first_header(headers, "date")
            .and_then(parse_http_date)
            .unwrap_or_else(SystemTime::now);
        return match expires {
            Some(exp) => Some(exp.duration_since(base).unwrap_or(Duration::ZERO)),
            // RFC 9111 §5.3: invalid Expires (e.g. "0") means already expired.
            None => has_validator.then_some(Duration::ZERO),
        };
    }
    has_validator.then_some(Duration::ZERO)
}

fn parse_http_date(raw: &str) -> Option<SystemTime> {
    DateTime::parse_from_rfc2822(raw.trim())
        .ok()
        .map(SystemTime::from)
}

fn extract_vary_headers(
    response_headers: &[(String, String)],
    request_headers: &[(String, String)],
) -> Option<Vec<(String, String)>> {
    let mut vary = Vec::new();
    for raw in header_values(response_headers, "vary") {
        for field in raw.split(',') {
            let field = field.trim().to_ascii_lowercase();
            if field.is_empty() || field == "accept-encoding" {
                continue;
            }
            if field == "*" {
                return None;
            }
            if !vary.iter().any(|(name, _)| name == &field) {
                let value = joined_header(request_headers, &field);
                vary.push((field, value));
            }
        }
    }
    Some(vary)
}

fn vary_matches(vary_headers: &[(String, String)], request_headers: &[(String, String)]) -> bool {
    vary_headers
        .iter()
        .all(|(name, expected)| joined_header(request_headers, name) == *expected)
}

fn merge_304_headers(
    cached: &[(String, String)],
    updates: &[(String, String)],
) -> Vec<(String, String)> {
    let updated_names: Vec<String> = updates
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    let mut merged: Vec<(String, String)> = cached
        .iter()
        .filter(|(name, _)| !updated_names.contains(&name.to_ascii_lowercase()))
        .cloned()
        .collect();
    merged.extend(updates.iter().cloned());
    merged
}

fn is_cacheable_status(status: u16) -> bool {
    matches!(status, 200 | 203 | 204 | 300 | 301 | 404 | 410)
}

fn is_unsafe_method(method: &str) -> bool {
    !matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS" | "TRACE"
    )
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
}

fn first_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn header_values<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn joined_header(headers: &[(String, String)], name: &str) -> String {
    header_values(headers, name)
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> HttpResponse {
        HttpResponse {
            status,
            status_text: if status == 200 {
                "OK".to_string()
            } else if status == 304 {
                "Not Modified".to_string()
            } else {
                String::new()
            },
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            body: Arc::from(body),
        }
    }

    #[test]
    fn max_age_age_no_store_and_invalidation() {
        let mut cache = HttpCache::default();
        let t0 = Instant::now();
        let url = "https://example.test/asset.js";

        // `no-store` is never cached.
        cache.store(
            "GET",
            url,
            &[],
            &response(200, &[("cache-control", "no-store, max-age=60")], b"secret"),
            t0,
        );
        assert!(matches!(cache.lookup("GET", url, &[], t0), CacheLookup::Miss));

        // `max-age=60` with `age=20` stays fresh for 40s.
        cache.store(
            "GET",
            url,
            &[],
            &response(
                200,
                &[
                    ("cache-control", "public, max-age=60"),
                    ("age", "20"),
                    ("etag", "\"v1\""),
                ],
                b"body-v1",
            ),
            t0,
        );
        match cache.lookup("GET", url, &[], t0 + Duration::from_secs(39)) {
            CacheLookup::Fresh(r) => assert_eq!(r.body.as_ref(), b"body-v1"),
            _ => panic!("expected fresh hit"),
        }
        match cache.lookup("GET", url, &[], t0 + Duration::from_secs(41)) {
            CacheLookup::Stale(reval) => {
                assert_eq!(reval.entry.body.as_ref(), b"body-v1");
                assert_eq!(
                    reval.validators,
                    vec![("if-none-match".to_string(), "\"v1\"".to_string())]
                );
            }
            _ => panic!("expected stale entry with ETag validator"),
        }

        // Unsafe POST invalidates the cached GET.
        assert!(matches!(
            cache.lookup("POST", url, &[], t0 + Duration::from_secs(10)),
            CacheLookup::Miss
        ));
        assert!(matches!(
            cache.lookup("GET", url, &[], t0 + Duration::from_secs(10)),
            CacheLookup::Miss
        ));
    }

    #[test]
    fn vary_and_304_header_merge() {
        let mut cache = HttpCache::default();
        let t0 = Instant::now();
        let url = "https://example.test/api";
        let req_a = vec![("x-client".to_string(), "1".to_string())];
        let req_b = vec![("x-client".to_string(), "2".to_string())];

        cache.store(
            "GET",
            url,
            &req_a,
            &response(
                200,
                &[
                    ("cache-control", "no-cache"),
                    ("vary", "Accept-Encoding, X-Client"),
                    ("etag", "\"abc\""),
                    ("last-modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                    ("x-keep", "yes"),
                ],
                b"payload",
            ),
            t0,
        );

        // Mismatched Vary header misses; matching Vary forces revalidation (`no-cache`).
        assert!(matches!(cache.lookup("GET", url, &req_b, t0), CacheLookup::Miss));
        let reval = match cache.lookup("GET", url, &req_a, t0) {
            CacheLookup::Stale(reval) => reval,
            _ => panic!("expected stale entry for no-cache"),
        };
        assert_eq!(reval.validators.len(), 2);

        // 304 updates Cache-Control to fresh max-age=120 while keeping cached body and x-keep.
        let refreshed = cache.apply_not_modified(
            url,
            &req_a,
            reval.entry,
            &response(
                304,
                &[
                    ("cache-control", "max-age=120"),
                    ("etag", "\"abc\""),
                ],
                b"",
            ),
            t0 + Duration::from_secs(5),
        );
        assert_eq!(refreshed.status, 200);
        assert_eq!(refreshed.body.as_ref(), b"payload");
        assert_eq!(first_header(&refreshed.headers, "x-keep"), Some("yes"));
        assert!(matches!(
            cache.lookup("GET", url, &req_a, t0 + Duration::from_secs(60)),
            CacheLookup::Fresh(_)
        ));

        // `Vary: *` is never stored.
        let star_url = "https://example.test/star";
        cache.store(
            "GET",
            star_url,
            &[],
            &response(200, &[("cache-control", "max-age=60"), ("vary", "*")], b"x"),
            t0,
        );
        assert!(matches!(cache.lookup("GET", star_url, &[], t0), CacheLookup::Miss));
    }

    #[test]
    fn fetch_revalidates_with_if_none_match_and_serves_fresh_hit() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let hits = Arc::new(AtomicUsize::new(0));
        let server_hits = hits.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut if_none_match = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((name, val)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("if-none-match")
                    {
                        if_none_match = Some(val.trim().to_string());
                    }
                }
                let n = server_hits.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    assert_eq!(if_none_match, None);
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncache-control: max-age=0\r\netag: \"v1\"\r\ncontent-length: 10\r\nconnection: close\r\n\r\npayload-v1"
                    )
                    .expect("write 200");
                } else {
                    assert_eq!(if_none_match.as_deref(), Some("\"v1\""));
                    write!(
                        stream,
                        "HTTP/1.1 304 Not Modified\r\ncache-control: max-age=60\r\netag: \"v1\"\r\nconnection: close\r\n\r\n"
                    )
                    .expect("write 304");
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/reval");
        let r1 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
            .expect("first fetch");
        assert_eq!(r1.status, 200);
        assert_eq!(r1.body.as_ref(), b"payload-v1");

        // Second request revalidates with If-None-Match and receives 304 -> cached 200 body.
        let r2 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
            .expect("revalidated fetch");
        assert_eq!(r2.status, 200);
        assert_eq!(r2.body.as_ref(), b"payload-v1");

        // Third request is served directly from cache (no third network hit).
        let r3 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
            .expect("cached fetch");
        assert_eq!(r3.status, 200);
        assert_eq!(r3.body.as_ref(), b"payload-v1");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }
}
