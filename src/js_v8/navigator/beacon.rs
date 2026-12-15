//! `navigator.sendBeacon(url, data)`
//! <https://w3c.github.io/beacon/#sendbeacon-method>: queue a POST that
//! outlives the caller, nobody reading its response.

use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use super::this_navigator;

/// The most body bytes in flight for keepalive requests
/// <https://fetch.spec.whatwg.org/#http-network-or-cache-fetch> (step 8.10.5);
/// one beacon at a time is checked against it.
const KEEPALIVE_QUOTA: usize = 64 * 1024;

pub(super) fn send_beacon(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if this_navigator(scope, &args).is_none() {
        return;
    }
    if args.length() < 1 {
        throw_type_error(scope, "1 argument required, but only 0 present.");
        return;
    }
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(url) = args.get(0).to_string(scope) else {
        return;
    };
    let url = url.to_rust_string_lossy(scope);
    let document_url = registry.url.borrow().clone();
    let Ok(url) = document_url.join(&url) else {
        throw_type_error(scope, "Invalid URL");
        return;
    };
    if !matches!(url.scheme(), "http" | "https") {
        throw_type_error(scope, "Beacons are only supported over HTTP(S).");
        return;
    }
    let Some((body, content_type)) = extract_body(scope, args.get(1)) else {
        return;
    };
    if body.as_ref().map_or(0, Vec::len) > KEEPALIVE_QUOTA {
        rv.set_bool(false);
        return;
    }
    let headers = content_type
        .map(|value| vec![("Content-Type".to_string(), value)])
        .unwrap_or_default();
    let initiator = matches!(document_url.scheme(), "http" | "https")
        .then(|| document_url.as_str().to_string());
    let capabilities = registry.capabilities.borrow().clone();
    crate::fetch::http::start_streaming_request_with_capabilities(
        url.into(),
        "POST".to_string(),
        body,
        headers,
        initiator,
        // The Beacon spec fetches with credentials mode "include".
        crate::fetch::http::CredentialsMode::Include,
        capabilities,
    )
    .detach();
    rv.set_bool(true);
}

/// <https://fetch.spec.whatwg.org/#concept-bodyinit-extract> for the
/// `BodyInit` kinds Aurora has: the bytes and their content type. None
/// with an exception pending if converting `data` threw.
fn extract_body(
    scope: &mut v8::PinScope<'_, '_>,
    data: v8::Local<v8::Value>,
) -> Option<(Option<Vec<u8>>, Option<String>)> {
    if data.is_null_or_undefined() {
        return Some((None, None));
    }
    if let Some(bytes) = super::super::text_encoding::buffer_source_bytes(data) {
        return Some((Some(bytes), None));
    }
    if let Ok(object) = v8::Local::<v8::Object>::try_from(data) {
        if let Some(blob) = blob_body(scope, object) {
            return Some(blob);
        }
        if object.get_constructor_name().to_rust_string_lossy(scope) == "URLSearchParams" {
            let text = data.to_string(scope)?.to_rust_string_lossy(scope);
            let content_type = "application/x-www-form-urlencoded;charset=UTF-8";
            return Some((Some(text.into_bytes()), Some(content_type.to_string())));
        }
    }
    let text = data.to_string(scope)?.to_rust_string_lossy(scope);
    let content_type = "text/plain;charset=UTF-8".to_string();
    Some((Some(text.into_bytes()), Some(content_type)))
}

/// A `Blob`'s bytes and, if it has one, its type. `Blob` is still built
/// in script, which keeps the bytes in `_bytes`.
fn blob_body(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
) -> Option<(Option<Vec<u8>>, Option<String>)> {
    let global = scope.get_current_context().global(scope);
    let key = v8_str(scope, "Blob");
    let blob = global.get(scope, key.into())?;
    let blob = v8::Local::<v8::Object>::try_from(blob).ok()?;
    if !object.instance_of(scope, blob)? {
        return None;
    }
    let key = v8_str(scope, "_bytes");
    let bytes = object.get(scope, key.into())?;
    let bytes = super::super::text_encoding::buffer_source_bytes(bytes)?;
    let key = v8_str(scope, "type");
    let kind = object.get(scope, key.into())?.to_rust_string_lossy(scope);
    let kind = (!kind.is_empty()).then_some(kind);
    Some((Some(bytes), kind))
}

fn throw_type_error(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    let message = format!("Failed to execute 'sendBeacon' on 'Navigator': {message}");
    let message = v8_str(scope, &message);
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}
