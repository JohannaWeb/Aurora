use std::time::{Duration, SystemTime};

use chrono::DateTime;

#[derive(Default)]
pub(super) struct CacheControl {
    pub(super) no_store: bool,
    pub(super) no_cache: bool,
    pub(super) max_age: Option<u64>,
}

impl CacheControl {
    pub(super) fn parse<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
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

pub(super) fn freshness_lifetime(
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

pub(super) fn extract_vary_headers(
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

pub(super) fn vary_matches(
    vary_headers: &[(String, String)],
    request_headers: &[(String, String)],
) -> bool {
    vary_headers
        .iter()
        .all(|(name, expected)| joined_header(request_headers, name) == *expected)
}

pub(super) fn merge_304_headers(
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

pub(super) fn is_cacheable_status(status: u16) -> bool {
    matches!(status, 200 | 203 | 204 | 300 | 301 | 404 | 410)
}

pub(super) fn is_unsafe_method(method: &str) -> bool {
    !matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS" | "TRACE"
    )
}

pub(super) fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
}

pub(super) fn first_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

pub(super) fn header_values<'a>(
    headers: &'a [(String, String)],
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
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
