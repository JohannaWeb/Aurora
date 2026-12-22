use crate::identity::Identity;
use std::io::Read;
use std::sync::Arc;

use super::capability::{AuthorizedTarget, authorize_url};
use super::{FetchError, Initiator};

/// Fetch a document to navigate to: like [`fetch_string`], but an HTTP
/// request is a navigation request, with its `Accept` header.
pub fn fetch_html(url: &str, identity: &Identity) -> Result<String, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Http(parsed) => {
            super::http::fetch_document_with_capabilities(parsed.as_str(), &identity.capabilities)
        }
        _ => fetch_string(url, &Initiator::user(), identity),
    }
}

pub fn fetch_string(
    url: &str,
    initiator: &Initiator,
    identity: &Identity,
) -> Result<String, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => {
            let bytes = super::data_url::decode(url)?;
            String::from_utf8(bytes)
                .map_err(|_| FetchError::InvalidResponse("invalid UTF-8 data URL".to_string()))
        }
        AuthorizedTarget::File(path) => std::fs::read_to_string(path).map_err(FetchError::Io),
        AuthorizedTarget::Http(parsed) => super::http::fetch_string_with_capabilities(
            parsed.as_str(),
            initiator,
            &identity.capabilities,
        ),
    }
}

/// Fetch a resource as UTF-8 text while enforcing a hard `max_bytes` read limit
/// before buffering the entire response in memory.
pub fn fetch_string_capped(
    url: &str,
    initiator: &Initiator,
    identity: &Identity,
    max_bytes: usize,
) -> Result<String, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => {
            let bytes = super::data_url::decode(url)?;
            if bytes.len() > max_bytes {
                return Err(FetchError::InvalidResponse(format!(
                    "data URL ({} bytes) exceeds {max_bytes}-byte limit",
                    bytes.len()
                )));
            }
            String::from_utf8(bytes)
                .map_err(|_| FetchError::InvalidResponse("invalid UTF-8 data URL".to_string()))
        }
        AuthorizedTarget::File(path) => {
            let file = std::fs::File::open(path).map_err(FetchError::Io)?;
            let limit = u64::try_from(max_bytes)
                .unwrap_or(u64::MAX)
                .saturating_add(1);
            let mut buf = Vec::new();
            file.take(limit)
                .read_to_end(&mut buf)
                .map_err(FetchError::Io)?;
            if buf.len() > max_bytes {
                return Err(FetchError::InvalidResponse(format!(
                    "file exceeds {max_bytes}-byte limit"
                )));
            }
            String::from_utf8(buf)
                .map_err(|_| FetchError::InvalidResponse("invalid UTF-8 file".to_string()))
        }
        AuthorizedTarget::Http(parsed) => {
            let bytes = super::http::fetch_bytes_capped_with_capabilities(
                parsed.as_str(),
                initiator,
                &identity.capabilities,
                max_bytes,
            )?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

pub fn fetch_bytes(
    url: &str,
    initiator: &Initiator,
    identity: &Identity,
) -> Result<Vec<u8>, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => super::data_url::decode(url),
        AuthorizedTarget::File(path) => std::fs::read(path).map_err(FetchError::Io),
        AuthorizedTarget::Http(parsed) => super::http::fetch_bytes_with_capabilities(
            parsed.as_str(),
            initiator,
            &identity.capabilities,
        ),
    }
}

/// Fetch a resource as immutable shared bytes so HTTP cache hits do not copy
/// the cached response body.
pub fn fetch_shared_bytes(
    url: &str,
    initiator: &Initiator,
    identity: &Identity,
) -> Result<Arc<[u8]>, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => super::data_url::decode(url).map(Arc::from),
        AuthorizedTarget::File(path) => std::fs::read(path).map(Arc::from).map_err(FetchError::Io),
        AuthorizedTarget::Http(parsed) => super::http::fetch_shared_bytes_with_capabilities(
            parsed.as_str(),
            initiator,
            &identity.capabilities,
        ),
    }
}
