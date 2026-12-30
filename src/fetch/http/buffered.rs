use std::sync::Arc;

use super::headers::{extract_response_head, send_with_redirects};
use super::transport::RUNTIME;
use super::{CredentialsMode, HttpResponse};
use crate::fetch::{FetchError, FetchedDocument, Initiator, authorize_http_url};
use crate::identity::Capabilities;
use url::Url;

/// Safety cap for general buffered HTTP responses (64 MiB).
pub(super) const DEFAULT_MAX_BUFFERED_BYTES: usize = 64 * 1024 * 1024;

async fn send_buffered(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    initiator: &Initiator,
    credentials: CredentialsMode,
    capabilities: &Capabilities,
    max_bytes: usize,
) -> Result<HttpResponse, FetchError> {
    let (response, final_url) = send_with_redirects(
        url,
        method,
        body,
        headers,
        initiator,
        credentials,
        capabilities,
    )
    .await?;
    read_buffered(response, &final_url, max_bytes).await
}

pub(super) async fn read_buffered(
    mut response: reqwest::Response,
    final_url: &Url,
    max_bytes: usize,
) -> Result<HttpResponse, FetchError> {
    let head = extract_response_head(&response, final_url);

    if let Some(content_len) = response.content_length()
        && usize::try_from(content_len).is_ok_and(|len| len > max_bytes)
    {
        return Err(FetchError::InvalidResponse(format!(
            "response body ({content_len} bytes) exceeds {max_bytes}-byte limit"
        )));
    }

    let mut body_bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| FetchError::Network(e.to_string()))?
    {
        let next_len = body_bytes
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| FetchError::InvalidResponse("response size overflow".to_string()))?;
        if next_len > max_bytes {
            return Err(FetchError::InvalidResponse(format!(
                "response body exceeds {max_bytes}-byte limit"
            )));
        }
        body_bytes.extend_from_slice(&chunk);
    }

    Ok(head.with_body(body_bytes))
}

/// Fetch a URL and return the body as shared immutable bytes, enforcing
/// `capabilities` and `max_bytes` while reading so oversized bodies abort early.
pub fn fetch_shared_bytes_capped_with_capabilities(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
    max_bytes: usize,
) -> Result<Arc<[u8]>, FetchError> {
    Ok(fetch_ok(url, initiator, capabilities, max_bytes)?.body)
}

/// The `Accept` header of a navigation request
/// (<https://fetch.spec.whatwg.org/#document-accept-header-value>).
pub(crate) const DOCUMENT_ACCEPT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

/// Fetch a document for navigation under `capabilities`, as UTF-8 text.
pub fn fetch_document_with_capabilities(
    url: &Url,
    capabilities: &Capabilities,
) -> Result<FetchedDocument, FetchError> {
    let response = fetch_ok(
        url.as_str(),
        &Initiator::user(),
        capabilities,
        DEFAULT_MAX_BUFFERED_BYTES,
    )?;
    Ok(FetchedDocument {
        url: document_url(url, response.final_url.as_deref()),
        html: String::from_utf8_lossy(&response.body).into_owned(),
    })
}

/// Where redirects from `requested` led. A redirect that names no fragment
/// keeps the one that was asked for
/// (<https://fetch.spec.whatwg.org/#concept-response-location-url>).
fn document_url(requested: &Url, last: Option<&str>) -> String {
    // A replay doesn't say.
    let Some(mut url) = last.and_then(|last| Url::parse(last).ok()) else {
        return requested.to_string();
    };
    if url.fragment().is_none() {
        url.set_fragment(requested.fragment());
    }
    url.into()
}

/// The response to a successful GET of `url`, at most `max_bytes` long.
fn fetch_ok(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
    max_bytes: usize,
) -> Result<HttpResponse, FetchError> {
    let response = fetch_response_capped_with_capabilities(
        url,
        "GET",
        None,
        &[],
        initiator,
        CredentialsMode::Include,
        capabilities,
        max_bytes,
    )?;
    if !(200..300).contains(&response.status) {
        return Err(FetchError::HttpStatus(
            response.status,
            response.status_text,
        ));
    }
    if response.body.len() > max_bytes {
        return Err(FetchError::InvalidResponse(format!(
            "response body ({} bytes) exceeds {max_bytes}-byte limit",
            response.body.len()
        )));
    }
    Ok(response)
}

/// Fetch a URL and return the body as shared immutable bytes, enforcing
/// `capabilities` before replay, cache lookup, or transport I/O and on redirects.
pub fn fetch_shared_bytes_with_capabilities(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
) -> Result<Arc<[u8]>, FetchError> {
    fetch_shared_bytes_capped_with_capabilities(
        url,
        initiator,
        capabilities,
        DEFAULT_MAX_BUFFERED_BYTES,
    )
}

/// Fetch a URL and return the body as bytes, enforcing `capabilities` and
/// `max_bytes` while reading so oversized bodies are aborted before buffering.
pub fn fetch_bytes_capped_with_capabilities(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
    max_bytes: usize,
) -> Result<Vec<u8>, FetchError> {
    let shared =
        fetch_shared_bytes_capped_with_capabilities(url, initiator, capabilities, max_bytes)?;
    Ok(shared.to_vec())
}

/// Fetch a URL and return the body as bytes, enforcing `capabilities` before
/// replay, cache lookup, or transport I/O and on every redirect hop.
fn fetch_bytes_with_capabilities(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
) -> Result<Vec<u8>, FetchError> {
    fetch_bytes_capped_with_capabilities(url, initiator, capabilities, DEFAULT_MAX_BUFFERED_BYTES)
}

/// Fetch a URL and return the body as a UTF-8 string under `capabilities`.
pub fn fetch_string_with_capabilities(
    url: &str,
    initiator: &Initiator,
    capabilities: &Capabilities,
) -> Result<String, FetchError> {
    let bytes = fetch_bytes_with_capabilities(url, initiator, capabilities)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
pub fn fetch_response_with_method(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
) -> Result<HttpResponse, FetchError> {
    fetch_response_with_capabilities(
        url,
        method,
        body,
        headers,
        None,
        CredentialsMode::Include,
        &Capabilities::all(),
    )
}

/// Fetch a URL without converting HTTP error statuses into transport errors,
/// authorizing `url` (and every redirect target) against `capabilities` before
/// touching replay, cache, recording, or live transport.
pub fn fetch_response_with_capabilities(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    initiator: impl Into<Initiator>,
    credentials: CredentialsMode,
    capabilities: &Capabilities,
) -> Result<HttpResponse, FetchError> {
    fetch_response_capped_with_capabilities(
        url,
        method,
        body,
        headers,
        &initiator.into(),
        credentials,
        capabilities,
        DEFAULT_MAX_BUFFERED_BYTES,
    )
}

fn fetch_response_capped_with_capabilities(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    initiator: &Initiator,
    credentials: CredentialsMode,
    capabilities: &Capabilities,
    max_bytes: usize,
) -> Result<HttpResponse, FetchError> {
    let parsed = Url::parse(url).map_err(|_| FetchError::InvalidUrl(url.to_string()))?;
    if parsed.scheme() == "data" {
        return crate::fetch::data_url::respond(url);
    }
    authorize_http_url(&parsed, capabilities)?;
    let include = credentials.allows(initiator.document().map(Url::as_str), &parsed);

    if let Some(replayed) = crate::fetch::replay::serve(method, url, body) {
        if include && let Ok(response) = &replayed {
            crate::fetch::cookies::store_response_headers(url, &response.headers);
        }
        return replayed;
    }
    if crate::fetch::recording::is_active() {
        let result = RUNTIME.block_on(send_buffered(
            url,
            method,
            body,
            headers,
            initiator,
            credentials,
            capabilities,
            max_bytes,
        ));
        crate::fetch::recording::record(method, url, body, headers, &result);
        return result;
    }
    let cache_headers = initiator.cache_headers(&parsed, method, headers);
    let stale = match crate::fetch::cache::lookup(method, url, &cache_headers, include) {
        crate::fetch::cache::CacheLookup::Fresh(response) => return Ok(response),
        crate::fetch::cache::CacheLookup::Stale(revalidate) => Some(revalidate),
        crate::fetch::cache::CacheLookup::Miss => None,
    };
    let result = match &stale {
        Some(revalidate) => {
            let mut merged_headers = headers.to_vec();
            merged_headers.extend(revalidate.validators.iter().cloned());
            RUNTIME.block_on(send_buffered(
                url,
                method,
                body,
                &merged_headers,
                initiator,
                credentials,
                capabilities,
                max_bytes,
            ))
        }
        None => RUNTIME.block_on(send_buffered(
            url,
            method,
            body,
            headers,
            initiator,
            credentials,
            capabilities,
            max_bytes,
        )),
    };
    match (result, stale) {
        (Ok(response), Some(revalidate)) if response.status == 304 => {
            Ok(crate::fetch::cache::apply_not_modified(
                url,
                &cache_headers,
                revalidate.entry,
                &response,
                include,
            ))
        }
        (Ok(response), _) => {
            crate::fetch::cache::store(method, url, &cache_headers, &response, include);
            Ok(response)
        }
        (Err(error), _) => Err(error),
    }
}
