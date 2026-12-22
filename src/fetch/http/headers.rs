use reqwest::Method;
use reqwest::header::{
    ACCEPT, ACCEPT_LANGUAGE, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue, LOCATION,
    USER_AGENT,
};
use url::Url;

use super::transport::{client, pace_async, ua_for};
use super::{CredentialsMode, ResponseHead};
use crate::fetch::initiator::{Initiator, RedirectMode, Relation};
use crate::fetch::origin_policy::check_mixed_content;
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
    initiator: &Initiator,
    credentials: CredentialsMode,
    capabilities: &Capabilities,
) -> Result<(reqwest::Response, Url), FetchError> {
    let mut current_url =
        Url::parse(initial_url).map_err(|_| FetchError::InvalidUrl(initial_url.to_string()))?;
    authorize_http_url(&current_url, capabilities)?;
    initiator.authorize(&current_url)?;
    let document = initiator.document();
    check_mixed_content(document, &current_url, initiator.destination())
        .map_err(|_| FetchError::CapabilityDenied("mixed content blocked"))?;

    let mut current_method = method.to_string();
    let mut current_body: Option<Vec<u8>> = body.map(|b| b.to_vec());
    let mut current_headers = headers.to_vec();
    let mut include_credentials = credentials.allows(document.map(Url::as_str), &current_url);
    let mut site = initiator.site(&current_url);

    for hops in 0..=MAX_REDIRECTS {
        pace_async(current_url.as_str()).await;
        let response = build_request(
            &current_url,
            &current_method,
            current_body.as_deref(),
            &current_headers,
            initiator,
            site,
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
        match initiator.redirect() {
            RedirectMode::Follow => {}
            RedirectMode::Manual => return Ok((response, current_url)),
            RedirectMode::Error => {
                return Err(FetchError::Network("the request was redirected".into()));
            }
        }
        if hops == MAX_REDIRECTS {
            return Err(FetchError::TooManyRedirects);
        }

        let next_url = current_url
            .join(location)
            .map_err(|_| FetchError::InvalidUrl(location.to_string()))?;
        authorize_http_url(&next_url, capabilities)?;
        initiator.authorize(&next_url)?;
        check_mixed_content(document, &next_url, initiator.destination())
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
        site = site.max(initiator.site(&next_url));
        current_url = next_url;
    }

    Err(FetchError::TooManyRedirects)
}

pub(super) fn build_request(
    url: &Url,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    initiator: &Initiator,
    site: Relation,
    include_credentials: bool,
) -> reqwest::RequestBuilder {
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let mut request = client(include_credentials)
        .request(method.clone(), url.clone())
        .header(USER_AGENT, ua_for(url.as_str()));
    let caller_sets_accept = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept"));
    if !caller_sets_accept {
        request = request.header(ACCEPT, initiator.accept());
    }
    let page_sets_language = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept-language"));
    if !page_sets_language {
        request = request.header(ACCEPT_LANGUAGE, super::accept_language());
    }
    for (name, value) in initiator.headers(url, &method, site) {
        request = request.header(name, value);
    }

    let mut has_content_type = false;
    for (name, value) in headers {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        if !script_may_send(&name) {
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

pub(super) fn extract_response_head(response: &reqwest::Response, final_url: &Url) -> ResponseHead {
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
        final_url: Some(final_url.to_string()),
    }
}

/// Whether a header page script set goes out. The browser's own `User-Agent`
/// always wins.
pub(super) fn script_may_send(name: &HeaderName) -> bool {
    name != USER_AGENT && !is_forbidden_request_header(name.as_str())
}

/// Whether page script may not set the header `name`, given in lower case.
/// <https://fetch.spec.whatwg.org/#forbidden-request-header>
pub(crate) fn is_forbidden_request_header(name: &str) -> bool {
    matches!(
        name,
        "accept-charset"
            | "accept-encoding"
            | "access-control-request-headers"
            | "access-control-request-method"
            | "connection"
            | "content-length"
            | "cookie"
            | "cookie2"
            | "date"
            | "dnt"
            | "expect"
            | "host"
            | "keep-alive"
            | "origin"
            | "referer"
            | "set-cookie"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "via"
    ) || name.starts_with("proxy-")
        || name.starts_with("sec-")
}
