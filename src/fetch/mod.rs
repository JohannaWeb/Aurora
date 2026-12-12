//! Fetch local files and HTTP(S) resources.
//!
//! Public API: string/byte fetching and relative URL resolution.

mod api;
mod cache;
mod capability;
pub(crate) mod cookies;
mod data_url;
mod errors;
pub mod http;
mod recording;
pub mod replay;
mod resolve;

#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;

pub use api::{fetch_bytes, fetch_html, fetch_shared_bytes, fetch_string, fetch_string_capped};
pub(crate) use capability::{authorize_http_url, authorize_url};
pub use errors::FetchError;
pub use resolve::resolve_relative_url;
