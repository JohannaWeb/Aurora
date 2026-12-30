//! Random access to a media resource. Over HTTP it asks for everything from
//! where it reads and takes in the response as it arrives, a little ahead of
//! what is played. Going elsewhere takes another request, if the server has
//! ranges.

use super::Shared;
use crate::fetch::http::{
    CredentialsMode, PollHead, ResponseHead, StreamChunk, StreamingRequest,
    start_streaming_request_with_budget,
};
use crate::fetch::{AuthorizedTarget, authorize_url};
use crate::fetch::{FetchDestination, Initiator};
use crate::identity::Capabilities;
use std::sync::Arc;
use std::time::Duration;

/// How much to receive ahead of reading, how much of what was read to keep, and
/// how far to read on rather than to ask for another range.
const WINDOW_BYTES: usize = if cfg!(test) { 4096 } else { 1024 * 1024 };
/// How much to keep of a response without ranges or a length.
const MAX_KEPT_BYTES: usize = 64 * 1024 * 1024;
/// How often to look whether loading was cancelled.
const CANCEL_INTERVAL: Duration = Duration::from_millis(50);

/// What a media element loads.
#[derive(Clone)]
pub(crate) enum MediaResource {
    Url(String),
    /// The contents of a `Blob`.
    Bytes(Arc<[u8]>),
}

/// On whose behalf a resource is fetched.
#[derive(Clone)]
pub(crate) struct MediaAccess {
    pub(crate) capabilities: Capabilities,
    pub(crate) document_url: String,
}

pub(super) struct ResourceReader {
    source: Source,
    position: u64,
    length: Option<u64>,
    shared: Arc<Shared>,
}

enum Source {
    Whole(Arc<[u8]>),
    Http(Box<Response>),
}

/// The part of a resource that a server is sending.
struct Response {
    url: String,
    access: MediaAccess,
    /// `None` once it was received to its end.
    request: Option<StreamingRequest>,
    /// What was received and kept, and where in the resource that starts.
    received: Vec<u8>,
    start: u64,
    has_ranges: bool,
}

impl ResourceReader {
    pub(super) fn open(
        resource: &MediaResource,
        access: &MediaAccess,
        shared: &Arc<Shared>,
    ) -> Result<Self, String> {
        let whole = |bytes: Arc<[u8]>| (Some(bytes.len() as u64), Source::Whole(bytes));
        let (length, source) = match resource {
            MediaResource::Bytes(bytes) => whole(Arc::clone(bytes)),
            MediaResource::Url(url) => {
                match authorize_url(url, &access.capabilities).map_err(|e| e.to_string())? {
                    AuthorizedTarget::Http(url) => {
                        let mut response = Box::new(Response {
                            url: url.into(),
                            access: access.clone(),
                            request: None,
                            received: Vec::new(),
                            start: 0,
                            has_ranges: false,
                        });
                        (response.open(0, shared)?, Source::Http(response))
                    }
                    AuthorizedTarget::File(path) => {
                        whole(std::fs::read(path).map_err(|e| e.to_string())?.into())
                    }
                    AuthorizedTarget::Data => whole(
                        crate::fetch::decode_data_url(url)
                            .map_err(|e| e.to_string())?
                            .into(),
                    ),
                }
            }
        };
        Ok(Self {
            source,
            position: 0,
            length,
            shared: Arc::clone(shared),
        })
    }

    pub(super) fn length(&self) -> Option<u64> {
        self.length
    }

    /// Whether any position can be read without everything before it.
    pub(super) fn has_random_access(&self) -> bool {
        self.length.is_some()
            || matches!(&self.source, Source::Http(response) if response.has_ranges)
    }

    pub(super) fn position(&self) -> u64 {
        self.position
    }

    pub(super) fn seek(&mut self, position: u64) {
        self.position = position;
    }

    /// Read some bytes at the current position; 0 at the end.
    pub(super) fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
        self.receive()?;
        let (start, bytes): (u64, &[u8]) = match &self.source {
            Source::Whole(bytes) => (0, bytes),
            Source::Http(response) => (response.start, &response.received),
        };
        let available = bytes_at(bytes, start, self.position);
        let count = available.len().min(out.len());
        out[..count].copy_from_slice(&available[..count]);
        self.position += count as u64;
        Ok(count)
    }

    /// Wait until there is something at the current position, unless that is
    /// past the end.
    fn receive(&mut self) -> Result<(), String> {
        let Source::Http(response) = &mut self.source else {
            return Ok(());
        };
        let mut is_retry = false;
        while bytes_at(&response.received, response.start, self.position).is_empty()
            && self.length.is_none_or(|length| self.position < length)
        {
            if !response.gets_to(self.position) {
                let length = response.open(self.position, &self.shared)?;
                self.length = length.or(self.length);
                if response.request.is_none() && response.end() <= self.position {
                    self.length = Some(response.end());
                }
                continue;
            }
            match response.receive_more(self.length.is_some(), &self.shared) {
                Ok(true) => {}
                // It is only now clear how long the resource is.
                Ok(false) => self.length = Some(response.end()),
                // Servers close connections that were idle during a pause.
                Err(_) if response.has_ranges && !is_retry && !self.shared.is_cancelled() => {
                    is_retry = true;
                    response.request = None;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn bytes_at(bytes: &[u8], start: u64, position: u64) -> &[u8] {
    position
        .checked_sub(start)
        .and_then(|offset| bytes.get(usize::try_from(offset).ok()?..))
        .unwrap_or_default()
}

impl Response {
    fn end(&self) -> u64 {
        self.start + self.received.len() as u64
    }

    /// Whether receiving more of this response is the way to `position`.
    fn gets_to(&self, position: u64) -> bool {
        self.request.is_some()
            && position >= self.start
            && (!self.has_ranges || position <= self.end() + WINDOW_BYTES as u64)
    }

    /// Ask for the resource from `start` on. A server may send all of it
    /// instead. Returns the length of the resource, if that is known.
    fn open(&mut self, start: u64, shared: &Shared) -> Result<Option<u64>, String> {
        if start > 0 && !self.has_ranges {
            return Err("the server has no ranges to go back with".into());
        }
        // A recording holds one response per URL, so it needs the whole one.
        let is_recording = crate::fetch::is_recording();
        let headers = if is_recording {
            Vec::new()
        } else {
            // Radio stations make up an answer to a range that has an end.
            vec![("Range".to_string(), format!("bytes={start}-"))]
        };
        let mut request = start_streaming_request_with_budget(
            self.url.clone(),
            "GET".to_string(),
            None,
            headers,
            Initiator::resource(Some(&self.access.document_url), FetchDestination::Video),
            CredentialsMode::Include,
            self.access.capabilities.clone(),
            WINDOW_BYTES,
        );
        let (head, received, is_complete) =
            match wait_for(&mut request, shared, StreamingRequest::try_poll_head)? {
                PollHead::Streaming(head) => (head, Vec::new(), false),
                PollHead::Complete(response) => {
                    let (head, body) = response?.into_parts();
                    (head, body.to_vec(), true)
                }
            };
        let received_length = is_complete.then_some(received.len() as u64);
        let length = match head.status {
            206 => {
                let (first, total) = header(&head, "content-range")
                    .and_then(parse_content_range)
                    .ok_or("unusable Content-Range")?;
                if first != start {
                    return Err("unusable Content-Range".into());
                }
                self.has_ranges = true;
                self.start = start;
                total.or(received_length.map(|length| start + length))
            }
            // Past the end of a resource of unknown length.
            416 if start > 0 => return Ok(Some(start)),
            200..=299 => {
                self.has_ranges = false;
                self.start = 0;
                let stated = || header(&head, "content-length")?.trim().parse().ok();
                received_length.or_else(stated)
            }
            status => return Err(format!("HTTP {status}")),
        };
        self.received = received;
        self.request = (!is_complete).then_some(request);
        while is_recording && length.is_some() && self.receive_more(true, shared)? {}
        Ok(length)
    }

    /// Take in the next piece. Returns whether there was one, or else the end.
    fn receive_more(&mut self, has_length: bool, shared: &Shared) -> Result<bool, String> {
        let Some(request) = self.request.as_mut() else {
            return Ok(false);
        };
        match wait_for(request, shared, StreamingRequest::try_read_chunk)? {
            StreamChunk::Bytes(bytes) => {
                self.received.extend_from_slice(&bytes);
                let limit = match (self.has_ranges, has_length) {
                    (true, _) => 2 * WINDOW_BYTES,
                    (false, false) => MAX_KEPT_BYTES,
                    (false, true) => usize::MAX,
                };
                if self.received.len() > limit {
                    let surplus = self.received.len() - limit / 2;
                    // Not the piece itself, which nobody has read.
                    let surplus = surplus.min(self.received.len() - bytes.len());
                    self.received.drain(..surplus);
                    self.start += surplus as u64;
                }
                Ok(true)
            }
            StreamChunk::Done => {
                self.request = None;
                Ok(false)
            }
            StreamChunk::Error(error) => Err(error),
        }
    }
}

fn header<'a>(head: &'a ResponseHead, name: &str) -> Option<&'a str> {
    let mut headers = head.headers.iter();
    headers
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Wait on the loader thread until `next` has something.
fn wait_for<T>(
    request: &mut StreamingRequest,
    shared: &Shared,
    next: impl Fn(&mut StreamingRequest) -> Option<T>,
) -> Result<T, String> {
    loop {
        if shared.is_cancelled() {
            return Err("cancelled".into());
        }
        match next(request) {
            Some(value) => return Ok(value),
            None => request.wait(CANCEL_INTERVAL),
        }
    }
}

/// The first position and the total length in `bytes first-last/total`.
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let (range, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (first, _last) = range.split_once('-')?;
    Some((first.trim().parse().ok()?, total.trim().parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::parse_content_range;

    #[test]
    fn content_range_gives_start_and_length() {
        assert_eq!(parse_content_range("bytes 5-9/20"), Some((5, Some(20))));
        assert_eq!(parse_content_range("bytes 0-9/*"), Some((0, None)));
        assert_eq!(parse_content_range("bytes */20"), None);
        assert_eq!(parse_content_range("items 0-9/20"), None);
    }
}
