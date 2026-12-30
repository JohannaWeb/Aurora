use std::fs;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

use cookie_store::CookieStore;

use super::JAR;

pub(super) fn load_file(path: &Path) -> Result<Option<CookieStore>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    cookie_store::serde::json::load(BufReader::new(file))
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Saves the persistent, unexpired cookies.
pub(super) fn save_file(store: &CookieStore, path: &Path) -> Result<(), String> {
    let mut cookies = Vec::new();
    cookie_store::serde::json::save(store, &mut cookies).map_err(|error| error.to_string())?;
    write_profile_file(path, &cookies)
}

/// Writes a file of a profile: to a sibling temp file (owner-only on Unix)
/// that is renamed over `path`, so a crash mid-write never truncates it.
pub(crate) fn write_profile_file(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp).map_err(|error| error.to_string())?;
    file.write_all(content).map_err(|error| error.to_string())?;
    file.flush().map_err(|error| error.to_string())?;
    fs::rename(&tmp, path).map_err(|error| error.to_string())
}

/// `<data dir>/aurora/profiles/<did>/<filename>`, where the data dir is
/// `$XDG_DATA_HOME` or `~/.local/share`. Characters other than ASCII
/// letters, digits, `-` and `_` in the DID become `_`.
#[allow(dead_code)]
pub(crate) fn profile_file(did: &str, filename: &str) -> Option<PathBuf> {
    let data_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    let profile: String = did
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(
        data_dir
            .join("aurora/profiles")
            .join(profile)
            .join(filename),
    )
}

#[cfg(test)]
pub(super) fn profile_cookie_file(did: &str) -> Option<PathBuf> {
    profile_file(did, "cookies.json")
}

/// Whether this run is automated (replay, recording, screenshot, or headless)
/// and must stay isolated from the user's on-disk profile state.
#[allow(dead_code)]
pub(crate) fn is_automated_run() -> bool {
    [
        "AURORA_REPLAY",
        "AURORA_RECORD",
        "AURORA_SCREENSHOT",
        "AURORA_HEADLESS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
}

/// Keeps the shared jar in `did`'s profile across runs. Does nothing for
/// recorded, replayed, headless or screenshot runs: those must start from the
/// same state every time and must not touch the user's cookies.
// Only the binary's main() calls this; the library build doesn't.
#[allow(dead_code)]
pub(crate) fn persist_for_identity(did: &str) {
    if is_automated_run() {
        return;
    }
    if let Some(path) = profile_file(did, "cookies.json") {
        log::info!("Aurora: cookies persist in {}", path.display());
        JAR.persist_to(path);
    }
}
