use crate::identity::Identity;

use super::FetchError;
use super::capability::{AuthorizedTarget, authorize_url};

pub fn fetch_html(url: &str, identity: &Identity) -> Result<String, FetchError> {
    fetch_string(url, identity)
}

pub fn fetch_string(url: &str, identity: &Identity) -> Result<String, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => {
            let bytes = super::data_url::decode(url)?;
            String::from_utf8(bytes)
                .map_err(|_| FetchError::InvalidResponse("invalid UTF-8 data URL".to_string()))
        }
        AuthorizedTarget::File(path) => std::fs::read_to_string(path).map_err(FetchError::Io),
        AuthorizedTarget::Http(parsed) => {
            super::http::fetch_string_with_capabilities(parsed.as_str(), &identity.capabilities)
        }
    }
}

pub fn fetch_bytes(url: &str, identity: &Identity) -> Result<Vec<u8>, FetchError> {
    match authorize_url(url, &identity.capabilities)? {
        AuthorizedTarget::Data => super::data_url::decode(url),
        AuthorizedTarget::File(path) => std::fs::read(path).map_err(FetchError::Io),
        AuthorizedTarget::Http(parsed) => {
            super::http::fetch_bytes_with_capabilities(parsed.as_str(), &identity.capabilities)
        }
    }
}
