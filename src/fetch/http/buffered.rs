use super::HttpResponse;
use super::headers::{extract_response_head, send_with_redirects};
use super::transport::RUNTIME;
use crate::fetch::{FetchError, authorize_http_url};
use crate::identity::Capabilities;
use url::Url;

async fn send_buffered(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
    capabilities: &Capabilities,
) -> Result<HttpResponse, FetchError> {
    let (response, _final_url) =
        send_with_redirects(url, method, body, headers, document_url, capabilities).await?;
    let head = extract_response_head(&response);
    let body = response
        .bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| FetchError::Network(e.to_string()))?;

    Ok(HttpResponse {
        status: head.status,
        status_text: head.status_text,
        headers: head.headers,
        body,
    })
}

/// Fetch a URL and return the body as bytes, enforcing `capabilities` before
/// replay, cache lookup, or transport I/O and on every redirect hop.
pub fn fetch_bytes_with_capabilities(
    url: &str,
    capabilities: &Capabilities,
) -> Result<Vec<u8>, FetchError> {
    let response = fetch_response_with_capabilities(url, "GET", None, &[], None, capabilities)?;
    if !(200..300).contains(&response.status) {
        return Err(FetchError::HttpStatus(
            response.status,
            response.status_text,
        ));
    }
    Ok(response.body)
}

/// Fetch a URL and return the body as a UTF-8 string under `capabilities`.
pub fn fetch_string_with_capabilities(
    url: &str,
    capabilities: &Capabilities,
) -> Result<String, FetchError> {
    let bytes = fetch_bytes_with_capabilities(url, capabilities)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
pub fn fetch_response_with_method(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
) -> Result<HttpResponse, FetchError> {
    fetch_response_with_capabilities(url, method, body, headers, None, &Capabilities::all())
}

/// Fetch a URL without converting HTTP error statuses into transport errors,
/// authorizing `url` (and every redirect target) against `capabilities` before
/// touching replay, cache, recording, or live transport.
pub fn fetch_response_with_capabilities(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
    capabilities: &Capabilities,
) -> Result<HttpResponse, FetchError> {
    let parsed = Url::parse(url).map_err(|_| FetchError::InvalidUrl(url.to_string()))?;
    authorize_http_url(&parsed, capabilities)?;

    if let Some(replayed) = crate::fetch::replay::serve(method, url, body) {
        if let Ok(response) = &replayed {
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
            document_url,
            capabilities,
        ));
        crate::fetch::recording::record(method, url, body, headers, &result);
        return result;
    }
    let stale = match crate::fetch::cache::lookup(method, url, headers) {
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
                document_url,
                capabilities,
            ))
        }
        None => RUNTIME.block_on(send_buffered(
            url,
            method,
            body,
            headers,
            document_url,
            capabilities,
        )),
    };
    match (result, stale) {
        (Ok(response), Some(revalidate)) if response.status == 304 => {
            Ok(crate::fetch::cache::apply_not_modified(
                url,
                headers,
                revalidate.entry,
                &response,
            ))
        }
        (Ok(response), _) => {
            crate::fetch::cache::store(method, url, headers, &response);
            Ok(response)
        }
        (Err(error), _) => Err(error),
    }
}
