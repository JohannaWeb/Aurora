//! Async HTTP(S) transport on a single dedicated Tokio runtime thread.
//!
//! All live HTTP requests share one `reqwest::Client` (connection pool, TLS
//! sessions, cookie jar) and one `"aurora-net"` runtime thread instead of
//! spawning an OS thread per request. Blocking callers (`fetch_bytes`, sync XHR,
//! HTML loads) drive the same runtime via `block_on`; async JS `fetch` / XHR
//! use [`start_streaming_request`] to receive headers and body chunks as they
//! arrive off the wire and cancel the underlying Tokio task on `abort()`.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue, ORIGIN, REFERER, USER_AGENT,
};
use reqwest::{Client, Method};
use tokio::task::AbortHandle;
use url::Url;

use super::FetchError;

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
    pub body: Vec<u8>,
}

/// Response status and headers delivered as soon as the server sends them,
/// before the body finishes streaming.
#[derive(Clone)]
pub struct ResponseHead {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
}

/// Result of non-blocking head poll on a [`StreamingRequest`].
pub enum PollHead {
    /// Headers and the full body are already complete (replay, cache hit,
    /// small fast response, or transport error before headers).
    Complete(Result<HttpResponse, String>),
    /// Headers arrived and body chunks are streaming asynchronously.
    Streaming(ResponseHead),
}

/// Next incremental chunk from a streaming [`StreamingRequest`].
pub enum StreamChunk {
    Bytes(Vec<u8>),
    Done,
    Error(String),
}

enum StreamEvent {
    Headers(ResponseHead),
    Chunk(Vec<u8>),
    Done,
    Error(String),
}

/// Handle to an in-flight asynchronous HTTP request on the shared `"aurora-net"`
/// runtime. Dropping or calling [`StreamingRequest::abort`] cancels the Tokio
/// task immediately, dropping the underlying socket mid-transfer.
pub struct StreamingRequest {
    receiver: mpsc::Receiver<StreamEvent>,
    abort_handle: Option<AbortHandle>,
    head: Option<ResponseHead>,
    buffered_chunks: VecDeque<Vec<u8>>,
    finished: bool,
    error: Option<String>,
}

impl StreamingRequest {
    fn from_ready(result: Result<HttpResponse, String>) -> Self {
        let (tx, rx) = mpsc::channel();
        match result {
            Ok(response) => {
                let _ = tx.send(StreamEvent::Headers(ResponseHead {
                    status: response.status,
                    status_text: response.status_text,
                    headers: response.headers,
                }));
                if !response.body.is_empty() {
                    let _ = tx.send(StreamEvent::Chunk(response.body));
                }
                let _ = tx.send(StreamEvent::Done);
            }
            Err(error) => {
                let _ = tx.send(StreamEvent::Error(error));
            }
        }
        Self {
            receiver: rx,
            abort_handle: None,
            head: None,
            buffered_chunks: VecDeque::new(),
            finished: false,
            error: None,
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                StreamEvent::Headers(head) => self.head = Some(head),
                StreamEvent::Chunk(chunk) => {
                    if !chunk.is_empty() {
                        self.buffered_chunks.push_back(chunk);
                    }
                }
                StreamEvent::Done => self.finished = true,
                StreamEvent::Error(err) => {
                    self.error = Some(err);
                    self.finished = true;
                }
            }
        }
    }

    /// Non-blocking check for response headers (or full completion when the
    /// whole body is already queued).
    pub fn try_poll_head(&mut self) -> Option<PollHead> {
        self.drain_events();
        if let Some(head) = self.head.take() {
            if self.finished && self.error.is_none() {
                let total_len: usize = self.buffered_chunks.iter().map(Vec::len).sum();
                let mut body = Vec::with_capacity(total_len);
                while let Some(chunk) = self.buffered_chunks.pop_front() {
                    body.extend_from_slice(&chunk);
                }
                return Some(PollHead::Complete(Ok(HttpResponse {
                    status: head.status,
                    status_text: head.status_text,
                    headers: head.headers,
                    body,
                })));
            }
            return Some(PollHead::Streaming(head));
        }
        if let Some(error) = self.error.take() {
            return Some(PollHead::Complete(Err(error)));
        }
        None
    }

    /// Non-blocking read of the next body chunk after [`PollHead::Streaming`].
    pub fn try_read_chunk(&mut self) -> Option<StreamChunk> {
        self.drain_events();
        if let Some(chunk) = self.buffered_chunks.pop_front() {
            return Some(StreamChunk::Bytes(chunk));
        }
        if let Some(error) = self.error.take() {
            return Some(StreamChunk::Error(error));
        }
        if self.finished {
            return Some(StreamChunk::Done);
        }
        None
    }

    /// Cancels the in-flight Tokio task immediately.
    pub fn abort(&mut self) {
        if let Some(handle) = self.abort_handle.take() {
            handle.abort();
        }
    }
}

impl Drop for StreamingRequest {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Spoofed Chrome UA: sites gate their modern bundles on UA sniffing —
/// YouTube serves an ES5 + custom-elements-adapter build to unknown browsers.
/// Also exposed as `navigator.userAgent` by the JS runtimes.
pub(crate) const CHROME_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/137.0.0.0 Safari/537.36";

// Wikimedia API etiquette requires a descriptive UA with contact info.
// Using a spoofed Chrome string causes aggressive rate-limiting on upload.wikimedia.org.
const AURORA_UA: &str =
    "Aurora/0.1 (https://github.com/JohannaWeb/Aurora; experimental browser engine)";

fn ua_for(url: &str) -> &'static str {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default();
    if host.ends_with("wikimedia.org") || host.ends_with("wikipedia.org") {
        AURORA_UA
    } else {
        CHROME_UA
    }
}

/// Single dedicated Tokio runtime thread for all live network I/O.
static RUNTIME: LazyLock<tokio::runtime::Handle> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("aurora-net".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build aurora-net Tokio runtime");
            let _ = tx.send(rt.handle().clone());
            rt.block_on(std::future::pending::<()>());
        })
        .expect("failed to spawn aurora-net thread");
    rx.recv().expect("aurora-net runtime failed to start")
});

static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .use_rustls_tls()
        .user_agent(AURORA_UA)
        .cookie_provider(super::cookies::JAR.clone())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()
        .expect("failed to build async HTTP client")
});

// Per-host token bucket for Wikimedia: at most one outgoing request every
// 150 ms so parallel asset fetches do not trigger 429s.
const REQUEST_INTERVAL: Duration = Duration::from_millis(150);
static RATE_LIMITERS: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn pace_async(url: &str) {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default();

    let throttled = matches!(host.as_str(), "upload.wikimedia.org" | "en.wikipedia.org");
    if !throttled {
        return;
    }

    let sleep_for = {
        let mut map = RATE_LIMITERS.lock().unwrap_or_else(PoisonError::into_inner);
        let last = map
            .entry(host)
            .or_insert_with(|| Instant::now() - REQUEST_INTERVAL);
        let elapsed = last.elapsed();
        let sleep_for = if elapsed < REQUEST_INTERVAL {
            REQUEST_INTERVAL - elapsed
        } else {
            Duration::ZERO
        };
        *last = Instant::now() + sleep_for;
        sleep_for
    };

    if sleep_for > Duration::ZERO {
        tokio::time::sleep(sleep_for).await;
    }
}

/// Computes browser-owned `Origin` and `Referer` headers per WHATWG Fetch and
/// the default `strict-origin-when-cross-origin` referrer policy.
fn browser_origin_and_referer(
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

fn build_request(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    headers: &[(String, String)],
    document_url: Option<&str>,
) -> reqwest::RequestBuilder {
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let (origin, referer) = browser_origin_and_referer(url, &method, document_url);
    // The client's cookie provider adds the jar's `Cookie` header.
    let mut request = CLIENT
        .request(method.clone(), url)
        .header(ACCEPT, "text/html, text/css, */*")
        .header(USER_AGENT, ua_for(url));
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

fn extract_response_head(response: &reqwest::Response) -> ResponseHead {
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

/// Starts an asynchronous HTTP request on the shared `"aurora-net"` runtime
/// thread, delivering response headers and body chunks incrementally as they
/// arrive off the wire.
///
/// Under `AURORA_REPLAY`, the recorded response resolves immediately with no
/// async thread scheduling so replays stay deterministic.
pub fn start_streaming_request(
    url: String,
    method: String,
    body: Option<Vec<u8>>,
    headers: Vec<(String, String)>,
    document_url: Option<String>,
) -> StreamingRequest {
    if let Some(replayed) = super::replay::serve(&method, &url, body.as_deref()) {
        if let Ok(response) = &replayed {
            super::cookies::store_response_headers(&url, &response.headers);
        }
        return StreamingRequest::from_ready(replayed.map_err(|e| e.to_string()));
    }

    let recording = super::recording::is_active();
    let stale = if recording {
        None
    } else {
        match super::cache::lookup(&method, &url, &headers) {
            super::cache::CacheLookup::Fresh(response) => {
                return StreamingRequest::from_ready(Ok(response));
            }
            super::cache::CacheLookup::Stale(revalidate) => Some(revalidate),
            super::cache::CacheLookup::Miss => None,
        }
    };

    let (tx, rx) = mpsc::channel();
    let join = RUNTIME.spawn(async move {
        pace_async(&url).await;
        let outgoing_headers = match &stale {
            Some(revalidate) => {
                let mut merged = headers.clone();
                merged.extend(revalidate.validators.iter().cloned());
                merged
            }
            None => headers.clone(),
        };
        let sent = build_request(
            &url,
            &method,
            body.as_deref(),
            &outgoing_headers,
            document_url.as_deref(),
        )
            .send()
            .await
            .map_err(|e| FetchError::Network(e.to_string()));
        let mut response = match sent {
            Ok(resp) => resp,
            Err(error) => {
                let msg = error.to_string();
                if recording {
                    super::recording::record(&method, &url, body.as_deref(), &headers, &Err(error));
                }
                let _ = tx.send(StreamEvent::Error(msg));
                return;
            }
        };

        let head = extract_response_head(&response);
        if head.status == 304
            && let Some(revalidate) = stale
        {
            let not_modified = HttpResponse {
                status: head.status,
                status_text: head.status_text,
                headers: head.headers,
                body: Vec::new(),
            };
            let refreshed = super::cache::apply_not_modified(
                &url,
                &headers,
                revalidate.entry,
                &not_modified,
            );
            let _ = tx.send(StreamEvent::Headers(ResponseHead {
                status: refreshed.status,
                status_text: refreshed.status_text,
                headers: refreshed.headers,
            }));
            if !refreshed.body.is_empty() {
                let _ = tx.send(StreamEvent::Chunk(refreshed.body));
            }
            let _ = tx.send(StreamEvent::Done);
            return;
        }

        if tx.send(StreamEvent::Headers(head.clone())).is_err() {
            return;
        }

        let collect_for_store = recording || method.eq_ignore_ascii_case("GET");
        let mut accumulated = Vec::new();
        let mut overflowed = false;
        const MAX_ACCUMULATE_BYTES: usize = 16 * 1024 * 1024;

        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if collect_for_store && !overflowed {
                        if accumulated.len() + chunk.len() <= MAX_ACCUMULATE_BYTES || recording {
                            accumulated.extend_from_slice(&chunk);
                        } else {
                            accumulated.clear();
                            overflowed = true;
                        }
                    }
                    if tx.send(StreamEvent::Chunk(chunk.to_vec())).is_err() {
                        return;
                    }
                }
                Ok(None) => {
                    if recording {
                        let full = HttpResponse {
                            status: head.status,
                            status_text: head.status_text,
                            headers: head.headers,
                            body: accumulated,
                        };
                        super::recording::record(&method, &url, body.as_deref(), &headers, &Ok(full));
                    } else if collect_for_store && !overflowed {
                        let full = HttpResponse {
                            status: head.status,
                            status_text: head.status_text,
                            headers: head.headers,
                            body: accumulated,
                        };
                        super::cache::store(&method, &url, &headers, &full);
                    }
                    let _ = tx.send(StreamEvent::Done);
                    return;
                }
                Err(error) => {
                    let fetch_err = FetchError::Network(error.to_string());
                    let msg = fetch_err.to_string();
                    if recording {
                        super::recording::record(
                            &method,
                            &url,
                            body.as_deref(),
                            &headers,
                            &Err(fetch_err),
                        );
                    }
                    let _ = tx.send(StreamEvent::Error(msg));
                    return;
                }
            }
        }
    });

    StreamingRequest {
        receiver: rx,
        abort_handle: Some(join.abort_handle()),
        head: None,
        buffered_chunks: VecDeque::new(),
        finished: false,
        error: None,
    }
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
    if let Some(replayed) = super::replay::serve(method, url, body) {
        if let Ok(response) = &replayed {
            super::cookies::store_response_headers(url, &response.headers);
        }
        return replayed;
    }
    if super::recording::is_active() {
        let result = RUNTIME.block_on(send_buffered(url, method, body, headers, document_url));
        super::recording::record(method, url, body, headers, &result);
        return result;
    }
    let stale = match super::cache::lookup(method, url, headers) {
        super::cache::CacheLookup::Fresh(response) => return Ok(response),
        super::cache::CacheLookup::Stale(revalidate) => Some(revalidate),
        super::cache::CacheLookup::Miss => None,
    };
    let result = match &stale {
        Some(revalidate) => {
            let mut merged_headers = headers.to_vec();
            merged_headers.extend(revalidate.validators.iter().cloned());
            RUNTIME.block_on(send_buffered(url, method, body, &merged_headers, document_url))
        }
        None => RUNTIME.block_on(send_buffered(url, method, body, headers, document_url)),
    };
    match (result, stale) {
        (Ok(response), Some(revalidate)) if response.status == 304 => {
            Ok(super::cache::apply_not_modified(
                url,
                headers,
                revalidate.entry,
                &response,
            ))
        }
        (Ok(response), _) => {
            super::cache::store(method, url, headers, &response);
            Ok(response)
        }
        (Err(error), _) => Err(error),
    }
}

fn is_forbidden_request_header(name: &HeaderName) -> bool {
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

#[cfg(test)]
mod tests {
    use reqwest::Method;
    use reqwest::header::HeaderName;

    use super::{browser_origin_and_referer, is_forbidden_request_header};

    #[test]
    fn browser_origin_and_referer_follows_strict_origin_when_cross_origin() {
        let (origin, referer) = browser_origin_and_referer(
            "https://www.youtube.com/api/stats/atr",
            &Method::POST,
            Some("https://www.youtube.com/watch?v=9Y8OA70vmeY#frag"),
        );
        assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
        assert_eq!(
            referer.unwrap().to_str().unwrap(),
            "https://www.youtube.com/watch?v=9Y8OA70vmeY"
        );

        let (origin, referer) = browser_origin_and_referer(
            "https://rr1.googlevideo.com/videoplayback",
            &Method::POST,
            Some("https://www.youtube.com/watch?v=9Y8OA70vmeY"),
        );
        assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
        assert_eq!(
            referer.unwrap().to_str().unwrap(),
            "https://www.youtube.com/"
        );

        // HTTPS -> HTTP downgrade strips Referer but keeps Origin on cross-origin POST.
        let (origin, referer) = browser_origin_and_referer(
            "http://example.com/ingest",
            &Method::POST,
            Some("https://www.youtube.com/watch?v=1"),
        );
        assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
        assert!(referer.is_none());

        // Same-origin GET sends Referer without Origin.
        let (origin, referer) = browser_origin_and_referer(
            "https://www.youtube.com/ptracking",
            &Method::GET,
            Some("https://www.youtube.com/watch?v=1"),
        );
        assert!(origin.is_none());
        assert_eq!(
            referer.unwrap().to_str().unwrap(),
            "https://www.youtube.com/watch?v=1"
        );

        // Non-HTTP documents emit neither.
        let (origin, referer) = browser_origin_and_referer(
            "https://www.youtube.com/api",
            &Method::POST,
            Some("about:blank"),
        );
        assert!(origin.is_none());
        assert!(referer.is_none());
    }

    #[test]
    fn script_request_headers_respect_the_browser_security_boundary()
    -> Result<(), reqwest::header::InvalidHeaderName> {
        for allowed in [
            "content-type",
            "x-youtube-client-name",
            "x-youtube-client-version",
            "x-goog-visitor-id",
            "authorization",
        ] {
            let name = HeaderName::from_bytes(allowed.as_bytes())?;
            assert!(!is_forbidden_request_header(&name), "{allowed}");
        }
        for forbidden in [
            "host",
            "content-length",
            "cookie",
            "origin",
            "referer",
            "sec-fetch-site",
            "user-agent",
        ] {
            let name = HeaderName::from_bytes(forbidden.as_bytes())?;
            assert!(is_forbidden_request_header(&name), "{forbidden}");
        }
        Ok(())
    }
}
