//! Web origin enforcement in trusted Rust fetch code: same-origin checks,
//! Fetch CORS response validation and header filtering, mixed-content blocking,
//! and Content Security Policy (CSP) directive evaluation.

use std::collections::HashMap;
use std::fmt;

use url::{Host, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FetchDestination {
    Document,
    Frame,
    Script,
    Worker,
    Style,
    Image,
    Font,
    Video,
    Connect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OriginPolicyError {
    Cors(String),
    MixedContent(String),
    Csp(String),
}

impl fmt::Display for OriginPolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cors(msg) => write!(f, "CORS blocked: {msg}"),
            Self::MixedContent(msg) => write!(f, "Mixed content blocked: {msg}"),
            Self::Csp(msg) => write!(f, "CSP blocked: {msg}"),
        }
    }
}

impl std::error::Error for OriginPolicyError {}

pub(crate) fn is_same_origin(a: &Url, b: &Url) -> bool {
    a.origin().is_tuple() && a.origin() == b.origin()
}

pub(crate) fn origin_serialization(url: &Url) -> Option<String> {
    url.origin()
        .is_tuple()
        .then(|| url.origin().ascii_serialization())
}

/// True for localhost/loopback addresses considered potentially trustworthy by
/// W3C Secure Contexts, so local loopback tests and dev servers still work.
pub(crate) fn is_loopback_trustworthy(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => {
            domain.eq_ignore_ascii_case("localhost")
                || domain.to_ascii_lowercase().ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// W3C Mixed Content check: blocks `https:` documents from loading active or
/// subresource `http:` targets unless the target is a loopback trustworthy host.
pub(crate) fn check_mixed_content(
    document_url: Option<&Url>,
    target_url: &Url,
    destination: FetchDestination,
) -> Result<(), OriginPolicyError> {
    let Some(doc) = document_url else {
        return Ok(());
    };
    if doc.scheme() != "https" || target_url.scheme() != "http" {
        return Ok(());
    }
    if is_loopback_trustworthy(target_url) {
        return Ok(());
    }
    let blockable = matches!(
        destination,
        FetchDestination::Script
            | FetchDestination::Worker
            | FetchDestination::Style
            | FetchDestination::Font
            | FetchDestination::Connect
            | FetchDestination::Frame
    );
    if blockable {
        return Err(OriginPolicyError::MixedContent(format!(
            "secure document {} cannot load insecure {}",
            doc.as_str(),
            target_url.as_str()
        )));
    }
    Ok(())
}

/// Fetch Standard CORS check (https://fetch.spec.whatwg.org/#cors-check).
pub(crate) fn check_cors_response(
    initiator_url: Option<&Url>,
    request_url: &Url,
    credentials_include: bool,
    response_headers: &[(String, String)],
) -> Result<(), OriginPolicyError> {
    let Some(initiator) = initiator_url else {
        return Ok(());
    };
    if is_same_origin(initiator, request_url) {
        return Ok(());
    }
    let initiator_origin = origin_serialization(initiator).unwrap_or_else(|| "null".to_string());
    let acao = header_value(response_headers, "access-control-allow-origin");
    let acac = header_value(response_headers, "access-control-allow-credentials");

    let Some(acao) = acao.map(str::trim) else {
        return Err(OriginPolicyError::Cors(format!(
            "missing Access-Control-Allow-Origin for {}",
            request_url.as_str()
        )));
    };
    if credentials_include {
        if acao == "*" {
            return Err(OriginPolicyError::Cors(
                "wildcard Access-Control-Allow-Origin is forbidden with credentials".to_string(),
            ));
        }
        if acao != initiator_origin {
            return Err(OriginPolicyError::Cors(format!(
                "Access-Control-Allow-Origin '{acao}' does not match '{initiator_origin}'"
            )));
        }
        if acac.map(str::trim) != Some("true") {
            return Err(OriginPolicyError::Cors(
                "Access-Control-Allow-Credentials must be 'true' with credentials".to_string(),
            ));
        }
        return Ok(());
    }
    if acao == "*" || acao == initiator_origin {
        Ok(())
    } else {
        Err(OriginPolicyError::Cors(format!(
            "Access-Control-Allow-Origin '{acao}' does not match '{initiator_origin}'"
        )))
    }
}

/// Filter response headers exposed to cross-origin JS per Fetch CORS-safelisted
/// response-header rules.
pub(crate) fn filter_cors_response_headers(
    initiator_url: Option<&Url>,
    request_url: &Url,
    credentials_include: bool,
    response_headers: &[(String, String)],
) -> Vec<(String, String)> {
    let same_origin = initiator_url.is_none_or(|doc| is_same_origin(doc, request_url));
    if same_origin {
        return response_headers
            .iter()
            .filter(|(k, _)| !is_forbidden_response_header(k))
            .cloned()
            .collect();
    }

    let mut exposed: Vec<String> = Vec::new();
    let mut expose_wildcard = false;
    for (name, value) in response_headers {
        if name.eq_ignore_ascii_case("access-control-expose-headers") {
            for token in value.split(',') {
                let token = token.trim().to_ascii_lowercase();
                if token == "*" && !credentials_include {
                    expose_wildcard = true;
                } else if !token.is_empty() {
                    exposed.push(token);
                }
            }
        }
    }

    response_headers
        .iter()
        .filter(|(name, _)| {
            if is_forbidden_response_header(name) {
                return false;
            }
            expose_wildcard
                || is_cors_safelisted_response_header(name)
                || exposed.iter().any(|h| h.eq_ignore_ascii_case(name))
        })
        .cloned()
        .collect()
}

pub(crate) fn is_forbidden_response_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("set-cookie") || name.eq_ignore_ascii_case("set-cookie2")
}

fn is_cors_safelisted_response_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cache-control"
            | "content-language"
            | "content-length"
            | "content-type"
            | "expires"
            | "last-modified"
            | "pragma"
    )
}

fn header_value<'a>(headers: &'a [(String, String)], target: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target))
        .map(|(_, v)| v.as_str())
}

/// Redacts sensitive credential headers before writing routine diagnostic logs.
pub(crate) fn redact_sensitive_header<'a>(name: &str, value: &'a str) -> &'a str {
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "set-cookie2"
    ) {
        "<redacted>"
    } else {
        value
    }
}

/// Parsed subset of W3C Content Security Policy Level 3 directives.
#[derive(Debug, Default, Clone)]
pub(crate) struct ContentSecurityPolicy {
    directives: HashMap<String, Vec<String>>,
}

impl ContentSecurityPolicy {
    pub(crate) fn parse(header_value: &str) -> Self {
        let mut directives = HashMap::new();
        for raw in header_value.split(';') {
            let mut parts = raw.split_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            let key = name.to_ascii_lowercase();
            // Per CSP spec, the first occurrence of a directive wins.
            directives
                .entry(key)
                .or_insert_with(|| parts.map(str::to_string).collect());
        }
        Self { directives }
    }

    pub(crate) fn check(
        &self,
        destination: FetchDestination,
        target: &Url,
        document_url: &Url,
    ) -> Result<(), OriginPolicyError> {
        let directive_name = match destination {
            FetchDestination::Script => "script-src",
            FetchDestination::Worker => "worker-src",
            FetchDestination::Style => "style-src",
            FetchDestination::Image => "img-src",
            FetchDestination::Font => "font-src",
            FetchDestination::Video => "media-src",
            FetchDestination::Frame => "frame-src",
            FetchDestination::Connect => "connect-src",
            FetchDestination::Document => "default-src",
        };
        let Some(sources) = self
            .directives
            .get(directive_name)
            .or_else(|| self.directives.get("default-src"))
        else {
            return Ok(());
        };
        if sources
            .iter()
            .any(|src| csp_source_matches(src, target, document_url))
        {
            Ok(())
        } else {
            Err(OriginPolicyError::Csp(format!(
                "{directive_name} disallows {}",
                target.as_str()
            )))
        }
    }
}

fn csp_source_matches(source: &str, target: &Url, document_url: &Url) -> bool {
    let token = source.trim();
    if token.eq_ignore_ascii_case("'none'") {
        return false;
    }
    if token == "*" {
        return matches!(target.scheme(), "http" | "https");
    }
    if token.eq_ignore_ascii_case("'self'") {
        return is_same_origin(target, document_url);
    }
    if let Some(scheme) = token.strip_suffix(':') {
        return target.scheme().eq_ignore_ascii_case(scheme);
    }
    if let Ok(parsed) = Url::parse(token) {
        return parsed.origin() == target.origin()
            && (parsed.path() == "/" || target.path().starts_with(parsed.path()));
    }
    if let Some(suffix) = token.strip_prefix("*.") {
        return target.host_str().is_some_and(|h| {
            h.to_ascii_lowercase()
                .ends_with(&format!(".{}", suffix.to_ascii_lowercase()))
        });
    }
    target
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case(token))
}
