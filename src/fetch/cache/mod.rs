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

mod headers;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use headers::{
    CacheControl, extract_vary_headers, first_header, freshness_lifetime, has_header,
    header_values, is_cacheable_status, is_unsafe_method, merge_304_headers, vary_matches,
};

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
        let Some(lifetime) = freshness_lifetime(
            &response.headers,
            &resp_cc,
            etag.is_some() || last_modified.is_some(),
        ) else {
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

// A credentialless request must not reuse a body or validators populated
// by a credentialled request, including when a server omits Vary: Cookie.
static CACHES: LazyLock<Mutex<[HttpCache; 2]>> = LazyLock::new(Mutex::default);

pub(super) fn lookup(
    method: &str,
    url: &str,
    request_headers: &[(String, String)],
    credentials: bool,
) -> CacheLookup {
    let mut caches = CACHES.lock().unwrap_or_else(PoisonError::into_inner);
    if is_unsafe_method(method) {
        caches[usize::from(!credentials)].remove(url);
    }
    caches[usize::from(credentials)].lookup(method, url, request_headers, Instant::now())
}

pub(super) fn store(
    method: &str,
    url: &str,
    request_headers: &[(String, String)],
    response: &HttpResponse,
    credentials: bool,
) {
    CACHES.lock().unwrap_or_else(PoisonError::into_inner)[usize::from(credentials)].store(
        method,
        url,
        request_headers,
        response,
        Instant::now(),
    );
}

pub(super) fn apply_not_modified(
    url: &str,
    request_headers: &[(String, String)],
    cached: HttpResponse,
    not_modified: &HttpResponse,
    credentials: bool,
) -> HttpResponse {
    CACHES.lock().unwrap_or_else(PoisonError::into_inner)[usize::from(credentials)]
        .apply_not_modified(url, request_headers, cached, not_modified, Instant::now())
}
