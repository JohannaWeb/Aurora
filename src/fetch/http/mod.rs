//! Async HTTP(S) transport on a single dedicated Tokio runtime thread.
//!
//! All live HTTP requests share one `reqwest::Client` (connection pool, TLS
//! sessions, cookie jar) and one `"aurora-net"` runtime thread instead of
//! spawning an OS thread per request. Blocking callers (`fetch_bytes`, sync XHR,
//! HTML loads) drive the same runtime via `block_on`; async JS `fetch` / XHR
//! use [`start_streaming_request`] to receive headers and body chunks as they
//! arrive off the wire and cancel the underlying Tokio task on `abort()`.

use std::sync::Arc;

mod buffered;
mod headers;
#[cfg(any(feature = "v8", test))]
mod stream;
mod transport;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use buffered::fetch_response_with_method;
pub use buffered::{
    fetch_bytes_capped_with_capabilities, fetch_bytes_with_capabilities,
    fetch_response_with_capabilities, fetch_shared_bytes_with_capabilities,
    fetch_string_with_capabilities,
};
#[cfg(any(feature = "v8", test))]
pub use stream::{StreamingRequest, start_streaming_request_with_capabilities};

/// Aurora's `User-Agent`, in Ladybird's form: the browser's own name and
/// version, then a compatibility token, because sites gate their modern
/// bundles on finding `Chrome/` (YouTube serves an ES5 +
/// custom-elements-adapter build to unknown browsers). Update the token
/// to a recent Chrome version from time to time. Also exposed as
/// `navigator.userAgent` by the JS runtimes.
pub(crate) const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (Linux; x86_64) Aurora/",
    env!("CARGO_PKG_VERSION"),
    // The compatibility token.
    " Chrome/146.0.0.0 AppleWebKit/537.36 Safari/537.36"
);

/// An HTTP response before browser-facing status handling is applied.
///
/// `fetch_bytes_with_method` keeps the historical Aurora behavior of turning
/// non-success statuses into `FetchError::HttpStatus`. JavaScript `fetch` and
/// XHR need the status and response body even for 4xx/5xx responses, so they
/// use this lower-level representation instead.
#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Arc<[u8]>,
}

/// Response status and headers delivered as soon as the server sends them,
/// before the body finishes streaming.
#[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
#[derive(Clone)]
pub struct ResponseHead {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
}

/// Result of non-blocking head poll on a [`StreamingRequest`].
#[cfg(any(feature = "v8", test))]
pub enum PollHead {
    /// Headers and the full body are already complete (replay, cache hit,
    /// small fast response, or transport error before headers).
    Complete(Result<HttpResponse, String>),
    /// Headers arrived and body chunks are streaming asynchronously.
    Streaming(ResponseHead),
}

/// Next incremental chunk from a streaming [`StreamingRequest`].
#[cfg(any(feature = "v8", test))]
pub enum StreamChunk {
    Bytes(Vec<u8>),
    Done,
    Error(String),
}
