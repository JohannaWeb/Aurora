//! Async HTTP(S) transport on a single dedicated Tokio runtime thread.
//!
//! Live HTTP requests share a connection pool per credentials flag and
//! one `"aurora-net"` runtime thread instead of
//! spawning an OS thread per request. Blocking callers (`fetch_shared_bytes`, sync XHR,
//! HTML loads) drive the same runtime via `block_on`; async JS `fetch` / XHR
//! use [`start_streaming_request`] to receive headers and body chunks as they
//! arrive off the wire and cancel the underlying Tokio task on `abort()`.

use std::sync::Arc;

mod buffered;
#[cfg(feature = "v8")]
pub(crate) mod frame;
mod headers;
#[cfg(any(feature = "v8", test))]
mod stream;
mod transport;

pub(super) use buffered::DOCUMENT_ACCEPT;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub use buffered::fetch_response_with_method;
pub use buffered::{
    fetch_bytes_capped_with_capabilities, fetch_document_with_capabilities,
    fetch_response_with_capabilities, fetch_shared_bytes_with_capabilities,
    fetch_string_with_capabilities,
};
#[cfg(any(feature = "v8", test))]
#[cfg(feature = "v8")]
pub(crate) use headers::is_forbidden_request_header;
pub(crate) use stream::start_streaming_request_with_budget;
#[cfg(any(feature = "v8", test))]
pub use stream::{StreamingRequest, start_streaming_request_with_capabilities};

/// Fetch's credentials mode. With the default script mode a CORS request
/// stays credentialless even if a redirect leads back to the original site.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "v8"), allow(dead_code))]
pub(crate) enum CredentialsMode {
    Omit,
    SameOrigin,
    Include,
}

impl CredentialsMode {
    /// The mode named by a `RequestCredentials` string; anything else is
    /// the default, `same-origin`.
    #[cfg_attr(not(feature = "v8"), allow(dead_code))]
    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "omit" => Self::Omit,
            "include" => Self::Include,
            _ => Self::SameOrigin,
        }
    }

    pub(crate) fn allows(self, document: Option<&str>, target: &url::Url) -> bool {
        match self {
            Self::Omit => false,
            Self::Include => true,
            Self::SameOrigin => document
                .and_then(|url| url::Url::parse(url).ok())
                .is_some_and(|doc| super::origin_policy::is_same_origin(&doc, target)),
        }
    }
}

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

/// The user's preferred languages, most preferred first: exposed as
/// `navigator.languages` and sent as `Accept-Language`, which browsers keep
/// consistent.
pub(crate) const LANGUAGES: [&str; 2] = ["en-US", "en"];

/// `Accept-Language` for [`LANGUAGES`], weighted the way Chrome does
/// (`en-US,en;q=0.9`).
pub(crate) fn accept_language() -> String {
    LANGUAGES
        .iter()
        .enumerate()
        .map(|(index, language)| match index {
            0 => (*language).to_string(),
            _ => format!("{language};q={:.1}", 1.0 - 0.1 * index as f64),
        })
        .collect::<Vec<_>>()
        .join(",")
}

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
    /// Where redirects led; `None` when a replay does not say.
    pub final_url: Option<String>,
    pub body: Arc<[u8]>,
}

impl HttpResponse {
    #[cfg(any(feature = "v8", test))]
    pub(crate) fn into_parts(self) -> (ResponseHead, Arc<[u8]>) {
        let head = ResponseHead {
            status: self.status,
            status_text: self.status_text,
            headers: self.headers,
            final_url: self.final_url,
        };
        (head, self.body)
    }
}

/// Response status and headers delivered as soon as the server sends them,
/// before the body finishes streaming.
#[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
#[derive(Clone)]
pub struct ResponseHead {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub final_url: Option<String>,
}

impl ResponseHead {
    fn with_body(self, body: Vec<u8>) -> HttpResponse {
        HttpResponse {
            status: self.status,
            status_text: self.status_text,
            headers: self.headers,
            final_url: self.final_url,
            body: Arc::from(body),
        }
    }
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
