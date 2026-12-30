//! `data:` URLs, <https://fetch.spec.whatwg.org/#data-urls>.

use std::sync::Arc;

use super::FetchError;
use super::http::HttpResponse;

/// Cap decoded inline `data:` payloads so a single URI cannot exhaust memory.
const MAX_DATA_URL_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn decode(url: &str) -> Result<Vec<u8>, FetchError> {
    process(url).map(|(_, body)| body)
}

/// What `fetch()` answers for a `data:` URL.
pub(super) fn respond(url: &str) -> Result<HttpResponse, FetchError> {
    let (mime_type, body) = process(url)?;
    Ok(HttpResponse {
        status: 200,
        status_text: "OK".to_string(),
        headers: vec![("content-type".to_string(), mime_type)],
        final_url: Some(url.to_string()),
        body: Arc::from(body),
    })
}

/// The MIME type and body of `url`.
fn process(url: &str) -> Result<(String, Vec<u8>), FetchError> {
    let invalid = || FetchError::InvalidUrl(url.chars().take(64).collect());
    let too_large = || FetchError::InvalidResponse("data URL exceeds maximum size".to_string());
    // Percent-encoding takes three bytes for one.
    if url.len() > MAX_DATA_URL_BYTES.saturating_mul(3) {
        return Err(too_large());
    }
    let parsed = data_url::DataUrl::process(url).map_err(|_| invalid())?;
    let (body, _fragment) = parsed.decode_to_vec().map_err(|_| invalid())?;
    if body.len() > MAX_DATA_URL_BYTES {
        return Err(too_large());
    }
    Ok((parsed.mime_type().to_string(), body))
}

/// <https://infra.spec.whatwg.org/#forgiving-base64-encode>
pub(crate) fn base64(input: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push(CHARS[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

/// A `data:` URL for `body`.
pub(crate) fn encode(mime_type: &str, body: &[u8]) -> String {
    format!("data:{mime_type};base64,{}", base64(body))
}
