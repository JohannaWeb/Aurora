//! Per-profile mutable state owner isolating cookies, HTTP cache, and Web
//! Storage between browser profiles and ephemeral/private sessions.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use super::cache::{CacheLookup, HttpCache};
use super::cookies::CookieJar;
use super::http::HttpResponse;

/// Owns a browser profile's mutable network and storage state so tabs within
/// one profile share it explicitly while separate profiles and ephemeral
/// sessions stay completely isolated.
#[derive(Clone)]
pub(crate) struct ProfileContext {
    did: String,
    cookies: Arc<CookieJar>,
    cache: Arc<Mutex<HttpCache>>,
    #[cfg(feature = "v8")]
    storage: Arc<crate::js_v8::storage::StorageStore>,
}

impl ProfileContext {
    /// Create a fresh in-memory profile context with an empty cookie jar,
    /// empty HTTP cache, and empty storage (zero fixture cookies).
    pub(crate) fn new(did: impl Into<String>) -> Self {
        Self {
            did: did.into(),
            cookies: Arc::new(CookieJar::new()),
            cache: Arc::new(Mutex::new(HttpCache::default())),
            #[cfg(feature = "v8")]
            storage: Arc::new(crate::js_v8::storage::StorageStore::new()),
        }
    }

    /// Create an independent private/ephemeral profile that never shares
    /// mutable state with any persistent profile or writes to disk.
    pub(crate) fn ephemeral() -> Self {
        Self::new("did:aurora:ephemeral")
    }

    /// Return a profile view backed by the process's default CLI cookie jar and
    /// storage store. Isolated callers should construct [`Self::new`] or
    /// [`Self::ephemeral`] instead.
    #[cfg(feature = "v8")]
    pub(crate) fn shared_default() -> Self {
        Self {
            did: "did:aurora:default".to_string(),
            cookies: super::cookies::JAR.clone(),
            cache: Arc::new(Mutex::new(HttpCache::default())),
            storage: crate::js_v8::storage::LOCAL_STORAGE.clone(),
        }
    }

    pub(crate) fn did(&self) -> &str {
        &self.did
    }

    pub(crate) fn cookies(&self) -> &Arc<CookieJar> {
        &self.cookies
    }

    pub(super) fn cache_lookup(
        &self,
        method: &str,
        url: &str,
        request_headers: &[(String, String)],
    ) -> CacheLookup {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lookup(method, url, request_headers, Instant::now())
    }

    pub(crate) fn cache_store(
        &self,
        method: &str,
        url: &str,
        request_headers: &[(String, String)],
        response: &HttpResponse,
    ) {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .store(method, url, request_headers, response, Instant::now());
    }

    #[cfg(feature = "v8")]
    pub(crate) fn storage(&self) -> &Arc<crate::js_v8::storage::StorageStore> {
        &self.storage
    }

    /// Flush pending persisted profile state before closing the profile.
    pub(crate) fn flush(&self) {
        #[cfg(feature = "v8")]
        self.storage.flush();
    }
}
