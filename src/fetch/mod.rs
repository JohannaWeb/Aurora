//! Fetch local files and HTTP(S) resources.
//!
//! Public API: string/byte fetching and relative URL resolution.

mod api;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod broker;
mod cache;
mod capability;
pub(crate) mod cookies;
mod data_url;
mod errors;
pub mod http;
mod initiator;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod origin_policy;
#[cfg(test)]
mod origin_policy_tests;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod profile;
mod recording;
pub mod replay;
mod requester;
mod resolve;
#[cfg(feature = "v8")]
pub(crate) mod response_type;

#[cfg(test)]
mod initiator_tests;
#[cfg(all(test, feature = "v8"))]
mod opaque_origin_tests;
#[cfg(test)]
mod policy_tests;
#[cfg(all(test, feature = "v8"))]
mod runtime_origin_tests;
#[cfg(test)]
mod tests;

pub use api::{
    FetchedDocument, fetch_document, fetch_shared_bytes, fetch_string, fetch_string_capped,
};
pub(crate) use capability::{AuthorizedTarget, authorize_http_url, authorize_url};
pub(crate) use data_url::{base64, decode as decode_data_url, encode as encode_data_url};
pub use errors::FetchError;
pub(crate) use initiator::Initiator;
#[cfg(feature = "v8")]
pub(crate) use initiator::{Mode, RedirectMode};
pub(crate) use origin_policy::FetchDestination;
pub(crate) use recording::is_active as is_recording;
pub use resolve::resolve_relative_url;
