use std::collections::VecDeque;
use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::AbortHandle;

use super::headers::{extract_response_head, send_with_redirects};
use super::transport::RUNTIME;
use super::{CredentialsMode, HttpResponse, PollHead, ResponseHead, StreamChunk};
use crate::fetch::{FetchError, Initiator, authorize_http_url};
use crate::identity::Capabilities;
use url::Url;

/// Bounded number of in-flight events queued between the network and the consumer.
const STREAM_CHANNEL_CAPACITY: usize = 32;

/// Maximum unread body bytes buffered per stream before backpressure pauses
/// socket reads on the network runtime (4 MiB).
pub(super) const STREAM_BUFFER_BUDGET_BYTES: usize = 4 * 1024 * 1024;

/// Maximum bytes accumulated for HTTP cache / recording capture (16 MiB).
const MAX_ACCUMULATE_BYTES: usize = 16 * 1024 * 1024;

enum StreamEvent {
    Headers(ResponseHead),
    Chunk(Vec<u8>, Option<OwnedSemaphorePermit>),
    Done,
    Error(String),
}

struct QueuedChunk {
    bytes: Vec<u8>,
    _permit: Option<OwnedSemaphorePermit>,
}

/// Handle to an in-flight asynchronous HTTP request on the shared `"aurora-net"`
/// runtime with bounded channel + byte-permit backpressure. Dropping or calling
/// [`StreamingRequest::abort`] cancels the Tokio task immediately, including
/// while waiting for backpressure capacity.
pub struct StreamingRequest {
    receiver: mpsc::Receiver<StreamEvent>,
    abort_handle: Option<AbortHandle>,
    head: Option<ResponseHead>,
    buffered_chunks: VecDeque<QueuedChunk>,
    finished: bool,
    error: Option<String>,
}

impl StreamingRequest {
    pub(crate) fn from_ready(result: Result<HttpResponse, String>) -> Self {
        let (tx, rx) = mpsc::channel(4);
        match result {
            Ok(response) => {
                let _ = tx.try_send(StreamEvent::Headers(ResponseHead {
                    status: response.status,
                    status_text: response.status_text,
                    headers: response.headers,
                }));
                if !response.body.is_empty() {
                    let _ = tx.try_send(StreamEvent::Chunk(response.body.to_vec(), None));
                }
                let _ = tx.try_send(StreamEvent::Done);
            }
            Err(error) => {
                let _ = tx.try_send(StreamEvent::Error(error));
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
                StreamEvent::Chunk(bytes, permit) => {
                    if !bytes.is_empty() {
                        self.buffered_chunks.push_back(QueuedChunk {
                            bytes,
                            _permit: permit,
                        });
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

    #[cfg(test)]
    pub(super) fn buffered_bytes(&self) -> usize {
        self.buffered_chunks.iter().map(|c| c.bytes.len()).sum()
    }

    /// Non-blocking check for response headers (or full completion when the
    /// whole body is already queued).
    pub fn try_poll_head(&mut self) -> Option<PollHead> {
        self.drain_events();
        if let Some(head) = self.head.take() {
            if self.finished && self.error.is_none() {
                let total_len: usize = self.buffered_chunks.iter().map(|c| c.bytes.len()).sum();
                let mut body = Vec::with_capacity(total_len);
                while let Some(chunk) = self.buffered_chunks.pop_front() {
                    body.extend_from_slice(&chunk.bytes);
                }
                return Some(PollHead::Complete(Ok(HttpResponse {
                    status: head.status,
                    status_text: head.status_text,
                    headers: head.headers,
                    body: Arc::from(body),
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
    /// Dropping the returned chunk's permit releases backpressure capacity.
    pub fn try_read_chunk(&mut self) -> Option<StreamChunk> {
        self.drain_events();
        if let Some(chunk) = self.buffered_chunks.pop_front() {
            return Some(StreamChunk::Bytes(chunk.bytes));
        }
        if let Some(error) = self.error.take() {
            return Some(StreamChunk::Error(error));
        }
        if self.finished {
            return Some(StreamChunk::Done);
        }
        None
    }

    /// Lets the request finish unread, as beacons do: dropping it no longer cancels it.
    pub fn detach(mut self) {
        self.abort_handle = None;
    }

    /// Cancels the in-flight Tokio task immediately.
    pub fn abort(&mut self) {
        if let Some(handle) = self.abort_handle.take() {
            handle.abort();
        }
        self.buffered_chunks.clear();
    }
}

impl Drop for StreamingRequest {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Starts an asynchronous HTTP request on the shared `"aurora-net"` runtime
/// thread, authorizing `url` (and every redirect target) against `capabilities`
/// before checking replay, cache, or live transport.
///
/// Under `AURORA_REPLAY`, the recorded response resolves immediately with no
/// async thread scheduling so replays stay deterministic.
pub fn start_streaming_request_with_capabilities(
    url: String,
    method: String,
    body: Option<Vec<u8>>,
    headers: Vec<(String, String)>,
    initiator: impl Into<Initiator>,
    credentials: CredentialsMode,
    capabilities: Capabilities,
) -> StreamingRequest {
    start_streaming_request_with_budget(
        url,
        method,
        body,
        headers,
        initiator.into(),
        credentials,
        capabilities,
        STREAM_BUFFER_BUDGET_BYTES,
    )
}

pub(super) fn start_streaming_request_with_budget(
    url: String,
    method: String,
    body: Option<Vec<u8>>,
    headers: Vec<(String, String)>,
    initiator: Initiator,
    credentials: CredentialsMode,
    capabilities: Capabilities,
    byte_budget: usize,
) -> StreamingRequest {
    let parsed = match Url::parse(&url) {
        Ok(parsed) => parsed,
        Err(_) => {
            return StreamingRequest::from_ready(Err(FetchError::InvalidUrl(url).to_string()));
        }
    };
    if let Err(err) = authorize_http_url(&parsed, &capabilities) {
        return StreamingRequest::from_ready(Err(err.to_string()));
    }

    let include = credentials.allows(initiator.document().map(Url::as_str), &parsed);
    if let Some(replayed) = crate::fetch::replay::serve(&method, &url, body.as_deref()) {
        if include && let Ok(response) = &replayed {
            crate::fetch::cookies::store_response_headers(&url, &response.headers);
        }
        return StreamingRequest::from_ready(replayed.map_err(|e| e.to_string()));
    }

    let cache_headers = initiator.cache_headers(&parsed, &method, &headers);
    let recording = crate::fetch::recording::is_active();
    let stale = if recording {
        None
    } else {
        match crate::fetch::cache::lookup(&method, &url, &cache_headers, include) {
            crate::fetch::cache::CacheLookup::Fresh(response) => {
                return StreamingRequest::from_ready(Ok(response));
            }
            crate::fetch::cache::CacheLookup::Stale(revalidate) => Some(revalidate),
            crate::fetch::cache::CacheLookup::Miss => None,
        }
    };

    let budget = byte_budget.max(64 * 1024);
    let permits = Arc::new(Semaphore::new(budget));
    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let join = RUNTIME.spawn(async move {
        let mut outgoing_headers = headers.clone();
        if let Some(revalidate) = &stale {
            outgoing_headers.extend(revalidate.validators.iter().cloned());
        }
        let sent = send_with_redirects(
            &url,
            &method,
            body.as_deref(),
            &outgoing_headers,
            &initiator,
            credentials,
            &capabilities,
        )
        .await;
        let (mut response, _final_url) = match sent {
            Ok(pair) => pair,
            Err(error) => {
                let msg = error.to_string();
                if recording {
                    crate::fetch::recording::record(
                        &method,
                        &url,
                        body.as_deref(),
                        &headers,
                        &Err(error),
                    );
                }
                let _ = tx.send(StreamEvent::Error(msg)).await;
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
                body: Arc::from([]),
            };
            let refreshed = crate::fetch::cache::apply_not_modified(
                &url,
                &cache_headers,
                revalidate.entry,
                &not_modified,
                include,
            );
            let _ = tx
                .send(StreamEvent::Headers(ResponseHead {
                    status: refreshed.status,
                    status_text: refreshed.status_text,
                    headers: refreshed.headers,
                }))
                .await;
            if !refreshed.body.is_empty() {
                let _ = tx
                    .send(StreamEvent::Chunk(refreshed.body.to_vec(), None))
                    .await;
            }
            let _ = tx.send(StreamEvent::Done).await;
            return;
        }

        if tx.send(StreamEvent::Headers(head.clone())).await.is_err() {
            return;
        }

        let collect_for_store = recording || method.eq_ignore_ascii_case("GET");
        let mut accumulated = Vec::new();
        let mut overflowed = false;

        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if collect_for_store && !overflowed {
                        if accumulated
                            .len()
                            .checked_add(chunk.len())
                            .is_some_and(|n| n <= MAX_ACCUMULATE_BYTES)
                        {
                            accumulated.extend_from_slice(&chunk);
                        } else {
                            accumulated.clear();
                            overflowed = true;
                        }
                    }
                    let slice = chunk.as_ref();
                    // Split oversized network chunks so permit requests never exceed `budget`.
                    for piece in slice.chunks(budget) {
                        let cost = u32::try_from(piece.len().max(1)).unwrap_or(u32::MAX);
                        let Ok(permit) = Arc::clone(&permits).acquire_many_owned(cost).await else {
                            return;
                        };
                        if tx
                            .send(StreamEvent::Chunk(piece.to_vec(), Some(permit)))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                Ok(None) => {
                    if recording && !overflowed {
                        let full = HttpResponse {
                            status: head.status,
                            status_text: head.status_text,
                            headers: head.headers,
                            body: Arc::from(accumulated),
                        };
                        crate::fetch::recording::record(
                            &method,
                            &url,
                            body.as_deref(),
                            &headers,
                            &Ok(full),
                        );
                    } else if collect_for_store && !overflowed {
                        let full = HttpResponse {
                            status: head.status,
                            status_text: head.status_text,
                            headers: head.headers,
                            body: Arc::from(accumulated),
                        };
                        crate::fetch::cache::store(&method, &url, &cache_headers, &full, include);
                    }
                    let _ = tx.send(StreamEvent::Done).await;
                    return;
                }
                Err(error) => {
                    let fetch_err = FetchError::Network(error.to_string());
                    let msg = fetch_err.to_string();
                    if recording {
                        crate::fetch::recording::record(
                            &method,
                            &url,
                            body.as_deref(),
                            &headers,
                            &Err(fetch_err),
                        );
                    }
                    let _ = tx.send(StreamEvent::Error(msg)).await;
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
