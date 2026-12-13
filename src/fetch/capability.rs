use std::path::{Path, PathBuf};

use url::Url;

use crate::identity::{Capabilities, FileAccess};

use super::FetchError;

/// A parsed, policy-authorized fetch target.
#[derive(Debug, Clone)]
pub(crate) enum AuthorizedTarget {
    Data,
    File(PathBuf),
    Http(Url),
}

/// Parse `raw_url` and authorize it against `capabilities` before any replay,
/// cache lookup, request coalescing, or transport I/O takes place.
pub(crate) fn authorize_url(
    raw_url: &str,
    capabilities: &Capabilities,
) -> Result<AuthorizedTarget, FetchError> {
    if raw_url.starts_with("data:") {
        return Ok(AuthorizedTarget::Data);
    }

    let parsed = Url::parse(raw_url).map_err(|_| FetchError::InvalidUrl(raw_url.to_string()))?;
    match parsed.scheme() {
        "file" => {
            let path = parsed
                .to_file_path()
                .map_err(|_| FetchError::InvalidUrl(raw_url.to_string()))?;
            let authorized = authorize_file_path(&path, capabilities.file_access())?;
            Ok(AuthorizedTarget::File(authorized))
        }
        "http" | "https" => {
            authorize_http_url(&parsed, capabilities)?;
            Ok(AuthorizedTarget::Http(parsed))
        }
        other => Err(FetchError::UnsupportedScheme(other.to_string())),
    }
}

/// Authorize a parsed HTTP(S) URL (including redirect targets) against `capabilities`.
pub(crate) fn authorize_http_url(
    parsed: &Url,
    capabilities: &Capabilities,
) -> Result<(), FetchError> {
    match parsed.scheme() {
        "http" | "https" => {
            if capabilities.has_network() {
                Ok(())
            } else {
                Err(FetchError::CapabilityDenied("network"))
            }
        }
        "file" => Err(FetchError::CapabilityDenied("workspace")),
        other => Err(FetchError::UnsupportedScheme(other.to_string())),
    }
}

fn authorize_file_path(path: &Path, access: &FileAccess) -> Result<PathBuf, FetchError> {
    match access {
        FileAccess::Denied => Err(FetchError::CapabilityDenied("workspace")),
        FileAccess::Unrestricted => Ok(path.to_path_buf()),
        FileAccess::Workspace(root) => {
            let canonical_root = std::fs::canonicalize(root)
                .map_err(|_| FetchError::CapabilityDenied("workspace"))?;
            let resolved = canonicalize_within_root(path, &canonical_root)?;
            if resolved.starts_with(&canonical_root) {
                Ok(resolved)
            } else {
                Err(FetchError::CapabilityDenied("workspace"))
            }
        }
    }
}

/// Canonicalize `path` (including symlinks) to verify workspace containment.
/// If the final leaf does not exist, canonicalize the deepest existing ancestor
/// and re-attach remaining normal segments so callers cannot probe paths outside
/// `canonical_root` via `NotFound` vs `CapabilityDenied` differences.
fn canonicalize_within_root(path: &Path, canonical_root: &Path) -> Result<PathBuf, FetchError> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Ok(canonical);
    }
    let normalized = normalize_lexical(path);
    let mut existing = normalized.clone();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Err(FetchError::CapabilityDenied("workspace"));
        };
        tail.push(name.to_os_string());
        if !existing.pop() {
            return Err(FetchError::CapabilityDenied("workspace"));
        }
    }
    let mut resolved =
        std::fs::canonicalize(&existing).map_err(|_| FetchError::CapabilityDenied("workspace"))?;
    for segment in tail.into_iter().rev() {
        resolved.push(segment);
    }
    if resolved.starts_with(canonical_root) {
        Ok(resolved)
    } else {
        Err(FetchError::CapabilityDenied("workspace"))
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
