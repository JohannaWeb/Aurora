use reqwest::Method;
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue, LOCATION,
    ORIGIN, REFERER, USER_AGENT,
};
use url::Url;

use super::transport::{client, pace_async, ua_for};
use super::{CredentialsMode, ResponseHead};
use crate::fetch::origin_policy::{FetchDestination, check_mixed_content};
use crate::fetch::{FetchError, authorize_http_url};
use crate::identity::Capabilities;

const MAX_REDIRECTS: usize = 20;

/// Send an HTTP request while following redirects per WHATWG Fetch, re-checking
/// capability policy on every redirect hop before touching the network.
pub(super) async fn send_with_redirects(
    initial_url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
    credentials: CredentialsMode,
    capabilities: &Capabilities,
) -> Result<(reqwest::Response, Url), FetchError> {
    let mut current_url =
        Url::parse(initial_url).map_err(|_| FetchError::InvalidUrl(initial_url.to_string()))?;
    authorize_http_url(&current_url, capabilities)?;
    let parsed_doc_url = document_url.and_then(|u| Url::parse(u).ok());
    check_mixed_content(
        parsed_doc_url.as_ref(),
        &current_url,
        FetchDestination::Connect,
    )
    .map_err(|_| FetchError::CapabilityDenied("mixed content blocked"))?;

    let mut current_method = method.to_string();
    let mut current_body: Option<Vec<u8>> = body.map(|b| b.to_vec());
    let mut current_headers = headers.to_vec();
    let mut include_credentials = credentials.allows(document_url, &current_url);

    for hops in 0..=MAX_REDIRECTS {
        pace_async(current_url.as_str()).await;
        let response = build_request(
            current_url.as_str(),
            &current_method,
            current_body.as_deref(),
            &current_headers,
            document_url,
            include_credentials,
        )
        .send()
        .await
        .map_err(|e| FetchError::Network(e.to_string()))?;

        let status = response.status().as_u16();
        let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok());
        let Some(location) = location.filter(|_| is_redirect) else {
            return Ok((response, current_url));
        };
        if hops == MAX_REDIRECTS {
            return Err(FetchError::TooManyRedirects);
        }

        let next_url = current_url
            .join(location)
            .map_err(|_| FetchError::InvalidUrl(location.to_string()))?;
        authorize_http_url(&next_url, capabilities)?;
        check_mixed_content(
            parsed_doc_url.as_ref(),
            &next_url,
            FetchDestination::Connect,
        )
        .map_err(|_| FetchError::CapabilityDenied("mixed content blocked"))?;

        if current_url.origin() != next_url.origin() {
            include_credentials = credentials == CredentialsMode::Include;
            current_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
        }
        let drop_body_for_get = status == 303
            || (matches!(status, 301 | 302) && current_method.eq_ignore_ascii_case("POST"));
        if drop_body_for_get {
            current_method = "GET".to_string();
            current_body = None;
            current_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
        }
        current_url = next_url;
    }

    Err(FetchError::TooManyRedirects)
}

/// Computes browser-owned `Origin` and `Referer` headers per WHATWG Fetch and
/// the default `strict-origin-when-cross-origin` referrer policy.
pub(super) fn browser_origin_and_referer(
    target_url: &str,
    method: &Method,
    document_url: Option<&str>,
) -> (Option<HeaderValue>, Option<HeaderValue>) {
    let Some(doc_raw) = document_url else {
        return (None, None);
    };
    let (Ok(doc), Ok(target)) = (Url::parse(doc_raw), Url::parse(target_url)) else {
        return (None, None);
    };
    if !matches!(doc.scheme(), "http" | "https") || !matches!(target.scheme(), "http" | "https") {
        return (None, None);
    }
    let origin_str = doc.origin().ascii_serialization();
    if origin_str == "null" {
        return (None, None);
    }
    let same_origin = doc.origin() == target.origin();
    let needs_origin = !same_origin
        || matches!(
            *method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        );
    let origin = if needs_origin {
        HeaderValue::from_str(&origin_str).ok()
    } else {
        None
    };
    let referer = if same_origin {
        let mut clean = doc.clone();
        clean.set_fragment(None);
        HeaderValue::from_str(clean.as_str()).ok()
    } else if !(doc.scheme() == "https" && target.scheme() == "http") {
        HeaderValue::from_str(&format!("{origin_str}/")).ok()
    } else {
        None
    };
    (origin, referer)
}

pub(super) fn build_request(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
    include_credentials: bool,
) -> reqwest::RequestBuilder {
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let (origin, referer) = browser_origin_and_referer(url, &method, document_url);
    let mut request = client(include_credentials)
        .request(method.clone(), url)
        .header(USER_AGENT, ua_for(url));
    // A request's default `Accept` is `*/*` (Fetch §4.1 "fetch", step 12);
    // navigations set their own.
    let caller_sets_accept = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept"));
    if !caller_sets_accept {
        request = request.header(ACCEPT, "*/*");
    }
    let page_sets_language = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept-language"));
    if !page_sets_language {
        request = request.header(ACCEPT_LANGUAGE, super::accept_language());
    }
    if let Some(origin) = origin {
        request = request.header(ORIGIN, origin);
    }
    if let Some(referer) = referer {
        request = request.header(REFERER, referer);
    }

    let mut has_content_type = false;
    for (name, value) in headers {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        if is_forbidden_request_header(&name) {
            continue;
        }
        let Ok(value) = HeaderValue::from_str(value) else {
            continue;
        };
        if name == CONTENT_TYPE {
            has_content_type = true;
        }
        request = request.header(name, value);
    }
    if let Some(body) = body {
        if !has_content_type
            && matches!(body.first(), Some(b'{' | b'['))
            && std::str::from_utf8(body).is_ok()
        {
            request = request.header(CONTENT_TYPE, "application/json");
        }
        if body.is_empty() && matches!(method, Method::POST | Method::PUT | Method::PATCH) {
            request = request.header(CONTENT_LENGTH, "0");
        }
        request = request.body(body.to_vec());
    } else if matches!(method, Method::POST | Method::PUT | Method::PATCH) {
        // Explicit `Content-Length: 0` so HTTP servers (like Google's ESF) do
        // not reject empty-body POST/PUT/PATCH requests with 411 Length Required.
        request = request.header(CONTENT_LENGTH, "0").body(Vec::new());
    }
    request
}

pub(super) fn extract_response_head(response: &reqwest::Response) -> ResponseHead {
    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_string();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect();
    ResponseHead {
        status,
        status_text,
        headers,
    }
}

pub(super) fn is_forbidden_request_header(name: &HeaderName) -> bool {
    let name = name.as_str();
    name == "host"
        || name == CONTENT_LENGTH.as_str()
        || name == USER_AGENT.as_str()
        || name == "accept-encoding"
        || name == "connection"
        || name == "cookie"
        || name == "origin"
        || name == "referer"
        || name == "set-cookie"
        || name == "te"
        || name == "trailer"
        || name == "transfer-encoding"
        || name == "upgrade"
        || name.starts_with("proxy-")
        || name.starts_with("sec-")
}
