//! Where a worker's scripts come from.

use url::Url;

use crate::fetch::http::fetch_bytes_capped_with_capabilities;
use crate::fetch::{Initiator, decode_data_url};
use crate::identity::Capabilities;
use crate::js_v8::internals;
use crate::js_v8::media_element::blob_bytes;
use crate::js_v8::node_create::v8_str;

const MAX_BYTES: usize = 16 * 1024 * 1024;

/// The text of the `Blob` behind an object URL that was made in the current
/// window or worker.
pub(super) fn object_url(scope: &mut v8::PinScope<'_, '_>, url: &str) -> Option<String> {
    let resolve = internals::hook(scope, "__aurora_resolve_object_url__")?;
    let receiver = v8::undefined(scope).into();
    let url = v8_str(scope, url).into();
    let object = resolve.call(scope, receiver, &[url])?;
    let blob = v8::Local::<v8::Object>::try_from(object).ok()?;
    Some(text(&blob_bytes(scope, blob)?))
}

/// Waits for the script at `url`.
pub(super) fn fetch(
    url: &Url,
    initiator: &Initiator,
    capabilities: &Capabilities,
) -> Result<String, String> {
    log::info!(target: "aurora::net", "[NET] GET {url} (worker script)");
    let bytes = match url.scheme() {
        "data" => decode_data_url(url.as_str()),
        "http" | "https" => {
            fetch_bytes_capped_with_capabilities(url.as_str(), initiator, capabilities, MAX_BYTES)
        }
        _ => return Err("not found".to_string()),
    };
    Ok(text(&bytes.map_err(|error| error.to_string())?))
}

/// A worker's scripts are always UTF-8.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
