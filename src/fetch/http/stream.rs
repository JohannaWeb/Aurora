use std::collections::VecDeque;
use std::sync::mpsc;

use tokio::task::AbortHandle;

use super::headers::{extract_response_head, send_with_redirects};
use super::transport::RUNTIME;
use super::{HttpResponse, PollHead, ResponseHead, StreamChunk};
use crate::fetch::{FetchError, authorize_http_url};
use crate::identity::Capabilities;
use url::Url;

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
    pub(crate) fn from_ready(result: Result<HttpResponse, String>) -> Self {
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
    document_url: Option<String>,
    capabilities: Capabilities,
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

    if let Some(replayed) = crate::fetch::replay::serve(&method, &url, body.as_deref()) {
        if let Ok(response) = &replayed {
            crate::fetch::cookies::store_response_headers(&url, &response.headers);
        }
        return StreamingRequest::from_ready(replayed.map_err(|e| e.to_string()));
    }

    let recording = crate::fetch::recording::is_active();
    let stale = if recording {
        None
    } else {
        match crate::fetch::cache::lookup(&method, &url, &headers) {
            crate::fetch::cache::CacheLookup::Fresh(response) => {
                return StreamingRequest::from_ready(Ok(response));
            }
            crate::fetch::cache::CacheLookup::Stale(revalidate) => Some(revalidate),
            crate::fetch::cache::CacheLookup::Miss => None,
        }
    };

    let (tx, rx) = mpsc::channel();
    let join = RUNTIME.spawn(async move {
        let outgoing_headers = match &stale {
            Some(revalidate) => {
                let mut merged = headers.clone();
                merged.extend(revalidate.validators.iter().cloned());
                merged
            }
            None => headers.clone(),
        };
        let sent = send_with_redirects(
            &url,
            &method,
            body.as_deref(),
            &outgoing_headers,
            document_url.as_deref(),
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
            let refreshed = crate::fetch::cache::apply_not_modified(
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
                            body: accumulated,
                        };
                        crate::fetch::cache::store(&method, &url, &headers, &full);
                    }
                    let _ = tx.send(StreamEvent::Done);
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
