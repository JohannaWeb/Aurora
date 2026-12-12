use super::HttpResponse;
use super::headers::{build_request, extract_response_head};
use super::transport::{RUNTIME, pace_async};
use crate::fetch::FetchError;

async fn send_buffered(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
) -> Result<HttpResponse, FetchError> {
    pace_async(url).await;
    let response = build_request(url, method, body, headers, document_url)
        .send()
        .await
        .map_err(|e| FetchError::Network(e.to_string()))?;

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

/// Fetch a URL and return the body as bytes.
/// Follows redirects automatically (reqwest handles this natively).
pub fn fetch_bytes(url: &str) -> Result<Vec<u8>, FetchError> {
    fetch_bytes_with_method(url, "GET", None)
}

pub fn fetch_bytes_with_method(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
) -> Result<Vec<u8>, FetchError> {
    let response = fetch_response_with_method(url, method, body, &[])?;
    if !(200..300).contains(&response.status) {
        return Err(FetchError::HttpStatus(
            response.status,
            response.status_text,
        ));
    }
    Ok(response.body)
}

/// Fetch a URL without converting HTTP error statuses into transport errors.
/// Request headers are restricted to names JavaScript is allowed to control;
/// transport-owned headers such as Host, Content-Length, Cookie, and User-Agent
/// remain under Aurora/reqwest control.
pub fn fetch_response_with_method(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
) -> Result<HttpResponse, FetchError> {
    fetch_response_with_context(url, method, body, headers, None)
}

pub fn fetch_response_with_context(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
) -> Result<HttpResponse, FetchError> {
    if let Some(replayed) = crate::fetch::replay::serve(method, url, body) {
        if let Ok(response) = &replayed {
            crate::fetch::cookies::store_response_headers(url, &response.headers);
        }
        return replayed;
    }
    if crate::fetch::recording::is_active() {
        let result = RUNTIME.block_on(send_buffered(url, method, body, headers, document_url));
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
            ))
        }
        None => RUNTIME.block_on(send_buffered(url, method, body, headers, document_url)),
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

/// Fetch a URL and return the body as a UTF-8 string.
pub fn fetch_string(url: &str) -> Result<String, FetchError> {
    let bytes = fetch_bytes(url)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[allow(dead_code)]
pub fn fetch_string_with_method(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
) -> Result<String, FetchError> {
    let bytes = fetch_bytes_with_method(url, method, body)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
