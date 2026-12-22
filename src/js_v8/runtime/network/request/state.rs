//! What a request is made of: <https://fetch.spec.whatwg.org/#dom-request>.

use super::{Object, Scope, Value, constructor, create, field, set_field, state_of};
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::network::members::object_member;
use crate::js_v8::runtime::type_error;
use crate::js_v8::text_encoding::buffer_source_bytes;

/// The attributes that are strings: name, default, and the values an
/// enumeration allows (any string if none are listed).
const STRINGS: [(&str, &str, &str, &[&str]); 7] = [
    (
        "mode",
        "cors",
        "RequestMode",
        &["same-origin", "no-cors", "cors"],
    ),
    (
        "credentials",
        "same-origin",
        "RequestCredentials",
        &["omit", "same-origin", "include"],
    ),
    (
        "cache",
        "default",
        "RequestCache",
        &[
            "default",
            "no-store",
            "reload",
            "no-cache",
            "force-cache",
            "only-if-cached",
        ],
    ),
    (
        "redirect",
        "follow",
        "RequestRedirect",
        &["follow", "error", "manual"],
    ),
    ("referrer", "about:client", "", &[]),
    ("referrerPolicy", "", "", &[]),
    ("integrity", "", "", &[]),
];

/// <https://fetch.spec.whatwg.org/#dom-request>. None if it threw.
pub(super) fn build<'s>(
    scope: Scope<'_, 's, '_>,
    input: Value<'s>,
    init: Value<'s>,
) -> Option<Object<'s>> {
    let source = state_of(scope, input);
    if !init.is_null_or_undefined() && !init.is_object() {
        type_error(scope, "The provided value is not of type 'RequestInit'.");
        return None;
    }
    let init = v8::Local::<v8::Object>::try_from(init).ok();
    // The outer None means a getter of the page threw.
    let option = |scope: Scope<'_, 's, '_>, name: &str| -> Option<Option<Value<'s>>> {
        let Some(init) = init else { return Some(None) };
        let key = v8_str(scope, name);
        let value = init.get(scope, key.into())?;
        Some((!value.is_undefined()).then_some(value))
    };
    let null = v8::null(scope).into();
    let state = v8::Object::with_prototype_and_properties(scope, null, &[], &[]);

    let url: Value = match source {
        Some(source) => field(scope, source, "url")?,
        None => parse_url(scope, input)?.into(),
    };
    set_field(scope, state, "url", url);

    let given = option(scope, "method")?;
    let method = match (given, source) {
        (Some(method), _) => {
            let method = method.to_string(scope)?.to_rust_string_lossy(scope);
            normalize_method(scope, &method)?
        }
        (None, Some(source)) => field(scope, source, "method")?.to_rust_string_lossy(scope),
        (None, None) => "GET".to_string(),
    };
    let value = v8_str(scope, &method);
    set_field(scope, state, "method", value.into());

    for (name, default, enumeration, allowed) in STRINGS {
        let value = match (option(scope, name)?, source) {
            (Some(value), _) => {
                let value = value.to_string(scope)?;
                let text = value.to_rust_string_lossy(scope);
                if !allowed.is_empty() && !allowed.contains(&text.as_str()) {
                    let message = format!(
                        "The provided value '{text}' is not a valid enum value of type \
                         {enumeration}."
                    );
                    type_error(scope, &message);
                    return None;
                }
                value.into()
            }
            (None, Some(source)) => field(scope, source, name)?,
            (None, None) => v8_str(scope, default).into(),
        };
        set_field(scope, state, name, value);
    }
    let keepalive = option(scope, "keepalive")?
        .or_else(|| source.and_then(|source| field(scope, source, "keepalive")))
        .is_some_and(|value| value.boolean_value(scope));
    let keepalive = v8::Boolean::new(scope, keepalive);
    set_field(scope, state, "keepalive", keepalive.into());

    let signal = option(scope, "signal")?
        .or_else(|| source.and_then(|source| field(scope, source, "signal")))
        .unwrap_or(null);
    if !signal.is_null() && !is_a(scope, signal, "AbortSignal") {
        type_error(scope, "member signal is not of type AbortSignal.");
        return None;
    }
    set_field(scope, state, "signal", signal);

    let headers = option(scope, "headers")?
        .or_else(|| source.and_then(|source| field(scope, source, "headers")));
    let headers = create(scope, "Headers", &[headers.unwrap_or(null)])?;
    set_field(scope, state, "headers", headers.into());

    let given = option(scope, "body")?.filter(|body| !body.is_null());
    let streams = given.is_some_and(|body| is_stream(scope, body));
    if streams && option(scope, "duplex")?.is_none() {
        type_error(
            scope,
            "The `duplex` member must be specified for a request with a streaming body",
        );
        return None;
    }
    let own_body = match given {
        Some(body) => {
            let (body, content_type) = extract_body(scope, body)?;
            if let Some(content_type) = content_type {
                default_content_type(scope, headers, content_type)?;
            }
            Some(body)
        }
        None => None,
    };
    let body = match (own_body, source) {
        (Some(body), _) => body,
        (None, Some(source)) => {
            if is_used(scope, source) {
                type_error(
                    scope,
                    "Cannot construct a Request with a Request object that has already been used.",
                );
                return None;
            }
            field(scope, source, "body").unwrap_or(null)
        }
        (None, None) => null,
    };
    if !body.is_null() && matches!(method.as_str(), "GET" | "HEAD") {
        type_error(scope, "Request with GET/HEAD method cannot have body.");
        return None;
    }
    if own_body.is_none()
        && !body.is_null()
        && let Some(source) = source
    {
        let used = v8::Boolean::new(scope, true);
        set_field(scope, source, "used", used.into());
    }
    set_field(scope, state, "body", body);
    Some(state)
}

/// The body as it is now, and the type it is sent as if the page names none.
/// <https://fetch.spec.whatwg.org/#concept-bodyinit-extract>
fn extract_body<'s>(
    scope: Scope<'_, 's, '_>,
    body: Value<'s>,
) -> Option<(Value<'s>, Option<Value<'s>>)> {
    if is_stream(scope, body) {
        return Some((body, None));
    }
    if let Some(bytes) = buffer_source_bytes(body) {
        let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
        let copy = v8::ArrayBuffer::with_backing_store(scope, &store);
        return Some((copy.into(), None));
    }
    if is_a(scope, body, "Blob") {
        let blob = v8::Local::<v8::Object>::try_from(body).ok()?;
        let content_type = field(scope, blob, "type");
        let content_type = content_type.filter(|value| value.boolean_value(scope));
        return Some((body, content_type));
    }
    let content_type = match is_a(scope, body, "URLSearchParams") {
        true => "application/x-www-form-urlencoded;charset=UTF-8",
        false => "text/plain;charset=UTF-8",
    };
    let content_type = v8_str(scope, content_type);
    Some((body.to_string(scope)?.into(), Some(content_type.into())))
}

/// Adds a `Content-Type` to `headers` unless they have one.
fn default_content_type<'s>(
    scope: Scope<'_, 's, '_>,
    headers: Object<'s>,
    content_type: Value<'s>,
) -> Option<()> {
    let name = v8_str(scope, "content-type").into();
    let mut call = |method: &str, args: &[Value<'s>]| {
        let method = object_member(scope, headers, method)?;
        let method = v8::Local::<v8::Function>::try_from(method).ok()?;
        method.call(scope, headers.into(), args)
    };
    if !call("has", &[name])?.is_true() {
        call("append", &[name, content_type])?;
    }
    Some(())
}

fn parse_url<'s>(scope: Scope<'_, 's, '_>, input: Value<'s>) -> Option<v8::Local<'s, v8::String>> {
    let text = input.to_string(scope)?.to_rust_string_lossy(scope);
    let base = scope
        .get_current_context()
        .get_slot::<NodeRegistry>()
        .map(|registry| registry.base_url());
    let Ok(url) = url::Url::options().base_url(base.as_ref()).parse(&text) else {
        type_error(scope, &format!("Failed to parse URL from {text}"));
        return None;
    };
    if !url.username().is_empty() || url.password().is_some() {
        let message =
            format!("Request cannot be constructed from a URL that includes credentials: {text}");
        type_error(scope, &message);
        return None;
    }
    Some(v8_str(scope, url.as_str()))
}

/// <https://fetch.spec.whatwg.org/#concept-method>
fn normalize_method(scope: Scope, method: &str) -> Option<String> {
    let upper = method.to_ascii_uppercase();
    if reqwest::Method::from_bytes(method.as_bytes()).is_err() {
        type_error(scope, &format!("'{method}' is not a valid HTTP method."));
        return None;
    }
    if matches!(upper.as_str(), "CONNECT" | "TRACE" | "TRACK") {
        type_error(scope, &format!("'{method}' HTTP method is unsupported."));
        return None;
    }
    let known = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"].contains(&upper.as_str());
    Some(if known { upper } else { method.to_string() })
}

pub(super) fn is_stream(scope: Scope, value: v8::Local<v8::Value>) -> bool {
    is_a(scope, value, "ReadableStream")
}

fn is_a(scope: Scope, value: v8::Local<v8::Value>, interface: &str) -> bool {
    constructor(scope, interface)
        .is_some_and(|constructor| value.instance_of(scope, constructor.into()) == Some(true))
}

pub(super) fn is_used<'s>(scope: Scope<'_, 's, '_>, state: Object<'s>) -> bool {
    let holder = field(scope, state, "holder").and_then(|h| v8::Local::try_from(h).ok());
    field(scope, state, "used").is_some()
        || (field(scope, state, "body").is_some_and(|body| !body.is_null())
            && holder
                .and_then(|holder| field(scope, holder, "bodyUsed"))
                .is_some_and(|used| used.is_true()))
}
