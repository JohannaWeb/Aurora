//! Random access to a media resource, read over HTTP in ranges so that a long
//! file is only fetched as far as it is played.

use super::Shared;
use crate::fetch::http::{CredentialsMode, fetch_response_with_capabilities};
use crate::fetch::{AuthorizedTarget, authorize_url};
use crate::fetch::{FetchDestination, Initiator};
use crate::identity::Capabilities;
use std::sync::Arc;

const CHUNK_BYTES: u64 = if cfg!(test) { 4096 } else { 1024 * 1024 };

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
    /// The URL to fetch further ranges from; `None` once `chunk` is all of it.
    ranged_url: Option<String>,
    access: MediaAccess,
    chunk: Arc<[u8]>,
    chunk_start: u64,
    position: u64,
    length: Option<u64>,
    shared: Arc<Shared>,
}

impl ResourceReader {
    pub(super) fn open(
        resource: &MediaResource,
        access: &MediaAccess,
        shared: &Arc<Shared>,
    ) -> Result<Self, String> {
        let mut reader = Self {
            ranged_url: None,
            access: access.clone(),
            chunk: Arc::from([]),
            chunk_start: 0,
            position: 0,
            length: None,
            shared: Arc::clone(shared),
        };
        match resource {
            MediaResource::Bytes(bytes) => reader.set_whole(Arc::clone(bytes)),
            MediaResource::Url(url) => {
                match authorize_url(url, &access.capabilities).map_err(|e| e.to_string())? {
                    AuthorizedTarget::Http(url) => {
                        reader.ranged_url = Some(url.into());
                        reader.fetch_chunk()?;
                    }
                    AuthorizedTarget::File(path) => {
                        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                        reader.set_whole(bytes.into());
                    }
                    AuthorizedTarget::Data => {
                        let bytes =
                            crate::fetch::decode_data_url(url).map_err(|e| e.to_string())?;
                        reader.set_whole(bytes.into());
                    }
                }
            }
        }
        Ok(reader)
    }

    pub(super) fn length(&self) -> Option<u64> {
        self.length
    }

    pub(super) fn position(&self) -> u64 {
        self.position
    }

    pub(super) fn seek(&mut self, position: u64) {
        self.position = position;
    }

    /// Read some bytes at the current position; 0 at the end.
    pub(super) fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
        if self.available().is_empty() && self.length.is_none_or(|len| self.position < len) {
            self.fetch_chunk()?;
        }
        let available = self.available();
        let count = available.len().min(out.len());
        out[..count].copy_from_slice(&available[..count]);
        self.position += count as u64;
        Ok(count)
    }

    fn available(&self) -> &[u8] {
        self.position
            .checked_sub(self.chunk_start)
            .and_then(|offset| self.chunk.get(usize::try_from(offset).ok()?..))
            .unwrap_or_default()
    }

    fn set_whole(&mut self, bytes: Arc<[u8]>) {
        self.ranged_url = None;
        self.length = Some(bytes.len() as u64);
        self.chunk_start = 0;
        self.chunk = bytes;
    }

    /// Fetch the range at the current position. A server may answer with the
    /// whole resource instead.
    fn fetch_chunk(&mut self) -> Result<(), String> {
        let Some(url) = self.ranged_url.as_deref() else {
            return Ok(());
        };
        if self.shared.is_cancelled() {
            return Err("cancelled".into());
        }
        let start = self.position;
        // A recording holds one response per URL, so it needs the whole one.
        let headers = if crate::fetch::is_recording() {
            Vec::new()
        } else {
            let range = format!("bytes={start}-{}", start + CHUNK_BYTES - 1);
            vec![("Range".to_string(), range)]
        };
        let response = fetch_response_with_capabilities(
            url,
            "GET",
            None,
            &headers,
            Initiator::resource(Some(&self.access.document_url), FetchDestination::Video),
            CredentialsMode::Include,
            &self.access.capabilities,
        )
        .map_err(|error| error.to_string())?;
        match response.status {
            206 => {
                let range = response
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-range"))
                    .and_then(|(_, value)| parse_content_range(value))
                    .filter(|&(first, _)| first == start)
                    .ok_or("unusable Content-Range")?;
                self.length = range.1.or(self.length);
                self.chunk_start = start;
                self.chunk = response.body;
            }
            // Past the end of a resource of unknown length.
            416 if start > 0 => self.length = Some(start),
            200..=299 => self.set_whole(response.body),
            status => return Err(format!("HTTP {status}")),
        }
        Ok(())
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
