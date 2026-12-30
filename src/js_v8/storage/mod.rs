//! Native Web Storage (`Storage`, `window.localStorage`, `window.sessionStorage`).
//!
//! `localStorage` is partitioned by the document's tuple origin (`http(s)`) in
//! a process-wide store, so navigating between pages on the same origin keeps
//! keys while other origins stay isolated. An interactive session persists that
//! store in the identity's profile (`local_storage.json`), matching the cookie
//! jar's atomic 0600 save and automated-run isolation. Opaque origins (such as
//! `about:blank`) and `sessionStorage` stay in memory per runtime.

mod backing;
mod bindings;
mod store;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use url::Url;

pub(super) use bindings::install;
pub(crate) use store::StorageStore;

use store::OriginMap;

pub(crate) static LOCAL_STORAGE: LazyLock<Arc<StorageStore>> =
    LazyLock::new(|| Arc::new(StorageStore::new()));

/// Persists `localStorage` in `did`'s profile across runs, except during
/// recorded, replayed, headless, or screenshot runs.
#[allow(dead_code)]
pub(crate) fn persist_for_identity(did: &str) {
    if crate::fetch::cookies::is_automated_run() {
        return;
    }
    if let Some(path) = crate::fetch::cookies::profile_file(did, "local_storage.json") {
        log::info!("Aurora: localStorage persists in {}", path.display());
        LOCAL_STORAGE.persist_to(path);
    }
}

/// Flush any pending coalesced `localStorage` writes before profile shutdown.
#[allow(dead_code)]
pub(crate) fn flush_local_storage() {
    LOCAL_STORAGE.flush();
}

fn origin_key(url: &Url) -> Option<String> {
    if matches!(url.scheme(), "http" | "https") && url.origin().is_tuple() {
        Some(url.origin().ascii_serialization())
    } else {
        None
    }
}

fn load_file(path: &Path) -> Result<Option<OriginMap>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}

fn save_file(origins: &OriginMap, path: &Path) -> Result<(), String> {
    let origins = serde_json::to_vec(origins).map_err(|error| error.to_string())?;
    crate::fetch::cookies::write_profile_file(path, &origins)
}
