use super::network::members::request_options;
use super::network::{RequestOptions, ScriptResponse, youtube_network_debug_enabled};
use super::{ctx_network, v8_str};
use crate::fetch::{Initiator, Mode};

pub(super) fn aurora_fetch_sync(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let method = args.get(1).to_rust_string_lossy(scope);
    let body = request_body(scope, args.get(2));
    let encoded_headers = args.get(3).to_rust_string_lossy(scope);
    let request_headers: Vec<(String, String)> =
        url::form_urlencoded::parse(encoded_headers.as_bytes())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
    let credentials =
        crate::fetch::http::CredentialsMode::parse(&args.get(4).to_rust_string_lossy(scope));
    let body_arg = body.as_deref();
    let debug_net = youtube_network_debug_enabled();

    if debug_net {
        log::info!(
            target: "aurora::net",
            "[NET] JS {method} {url} body={}B headers={}",
            body.as_ref().map_or(0, Vec::len),
            request_headers.len()
        );
    }
    let (doc_url, capabilities) = ctx_network(scope)
        .map(|tasks| {
            let tasks = tasks.borrow();
            (
                tasks.document_url(),
                tasks.registry.capabilities.borrow().clone(),
            )
        })
        .unwrap_or_else(|| (None, crate::identity::Capabilities::sandboxed()));
    let initiator = Initiator::from(doc_url.as_deref());
    let result = crate::fetch::http::fetch_response_with_capabilities(
        &url,
        &method,
        body_arg,
        &request_headers,
        initiator.clone(),
        credentials,
        &capabilities,
    )
    .map_err(|error| error.to_string())
    .and_then(|response| {
        let (head, body) = response.into_parts();
        ScriptResponse::new(&initiator, credentials, &url, head, Some(body))
    });
    if debug_net {
        match &result {
            Ok(response) => log::info!(
                target: "aurora::net",
                "[NET] JS {method} {url} -> {} {}B",
                response.head.status,
                response.body.as_ref().map_or(0, |body| body.len())
            ),
            Err(error) => {
                log::info!(target: "aurora::net", "[NET] JS {method} {url} -> error {error}")
            }
        }
    }
    set_fetch_result(scope, &mut retval, 0, result);
}

pub(super) fn aurora_fetch_start(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let method = args.get(1).to_rust_string_lossy(scope);
    let body = request_body(scope, args.get(2));
    let headers = args.get(3).to_rust_string_lossy(scope);
    let mut headers: Vec<(String, String)> = url::form_urlencoded::parse(headers.as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let credentials =
        crate::fetch::http::CredentialsMode::parse(&args.get(4).to_rust_string_lossy(scope));

    let mode = args.get(5).to_rust_string_lossy(scope);
    let redirect = args.get(6).to_rust_string_lossy(scope);
    let (mode, redirect) = request_options(&mode, &redirect);
    if mode == Mode::NoCors {
        if !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
            let message = format!("'{method}' is unsupported in no-cors mode.");
            super::type_error(scope, &message);
            return;
        }
        headers.retain(|(name, value)| is_no_cors_safelisted(name, value));
    }

    let Some(tasks) = ctx_network(scope) else {
        return;
    };
    let options = RequestOptions {
        credentials,
        mode,
        redirect,
    };
    let id = tasks
        .borrow_mut()
        .start(url, method, body, headers, options);
    retval.set(v8::Integer::new(scope, id as i32).into());
}

/// <https://fetch.spec.whatwg.org/#no-cors-safelisted-request-header>
fn is_no_cors_safelisted(name: &str, value: &str) -> bool {
    let essence = value.split(';').next().unwrap_or_default().trim();
    match name.to_ascii_lowercase().as_str() {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => [
            "application/x-www-form-urlencoded",
            "multipart/form-data",
            "text/plain",
        ]
        .iter()
        .any(|safe| essence.eq_ignore_ascii_case(safe)),
        _ => false,
    }
}

/// The bytes of a request body handed over by the fetch/XHR bindings: a
/// `BufferSource` is sent as is (YouTube posts gzip-compressed
/// `Uint8Array`s), anything else as the UTF-8 of its string. `null`,
/// `undefined` and `""` mean no body.
fn request_body(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if value.is_null_or_undefined() {
        return None;
    }
    let bytes = super::super::text_encoding::buffer_source_bytes(value)
        .unwrap_or_else(|| value.to_rust_string_lossy(scope).into_bytes());
    (!bytes.is_empty()).then_some(bytes)
}

pub(super) fn aurora_fetch_poll(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let Some(tasks) = ctx_network(scope) else {
        return;
    };
    let polled = tasks.borrow_mut().poll(id);
    match polled {
        Some(result) => set_fetch_result(scope, &mut retval, id, result),
        None => retval.set(v8::null(scope).into()),
    }
}

pub(super) fn aurora_fetch_read(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let Some(tasks) = ctx_network(scope) else {
        return;
    };
    let chunk = tasks.borrow_mut().read_chunk(id);
    match chunk {
        Some(crate::fetch::http::StreamChunk::Bytes(bytes)) => {
            let obj = v8::Object::new(scope);
            let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
            let ab = v8::ArrayBuffer::with_backing_store(scope, &store);
            obj.set(
                scope,
                v8_str(scope, "done").into(),
                v8::Boolean::new(scope, false).into(),
            );
            obj.set(scope, v8_str(scope, "bytes").into(), ab.into());
            retval.set(obj.into());
        }
        Some(crate::fetch::http::StreamChunk::Done) => {
            let obj = v8::Object::new(scope);
            obj.set(
                scope,
                v8_str(scope, "done").into(),
                v8::Boolean::new(scope, true).into(),
            );
            retval.set(obj.into());
        }
        Some(crate::fetch::http::StreamChunk::Error(err)) => {
            let obj = v8::Object::new(scope);
            obj.set(
                scope,
                v8_str(scope, "error").into(),
                v8_str(scope, &err).into(),
            );
            retval.set(obj.into());
        }
        None => retval.set(v8::null(scope).into()),
    }
}

pub(super) fn aurora_fetch_abort(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let Some(tasks) = ctx_network(scope) else {
        return;
    };
    tasks.borrow_mut().abort(id);
}

/// The object the fetch and XHR scripts read. A body that still streams in is
/// read with the request's `id`.
fn set_fetch_result(
    scope: &mut v8::PinScope<'_, '_>,
    retval: &mut v8::ReturnValue,
    id: u32,
    result: Result<ScriptResponse, String>,
) {
    let mut fields: Vec<(&str, v8::Local<v8::Value>)> = Vec::new();
    fields.push(("ok", v8::Boolean::new(scope, result.is_ok()).into()));
    match result {
        Ok(ScriptResponse {
            head,
            kind,
            redirected,
            body,
        }) => {
            let mut headers = url::form_urlencoded::Serializer::new(String::new());
            headers.extend_pairs(&head.headers);
            let headers = headers.finish();
            let url = head.final_url.unwrap_or_default();
            // `Response.url` leaves the fragment out.
            let url = url.split('#').next().unwrap_or_default();
            match body {
                Some(body) => {
                    let store =
                        v8::ArrayBuffer::new_backing_store_from_vec(body.to_vec()).make_shared();
                    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
                    fields.push(("bodyBytes", buffer.into()));
                }
                None => {
                    fields.push(("streaming", v8::Boolean::new(scope, true).into()));
                    fields.push(("id", v8::Integer::new_from_unsigned(scope, id).into()));
                }
            }
            fields.push(("status", v8::Integer::new(scope, head.status.into()).into()));
            fields.push(("statusText", v8_str(scope, &head.status_text).into()));
            fields.push(("headers", v8_str(scope, &headers).into()));
            fields.push(("type", v8_str(scope, kind.as_str()).into()));
            fields.push(("url", v8_str(scope, url).into()));
            fields.push(("redirected", v8::Boolean::new(scope, redirected).into()));
        }
        Err(error) => {
            fields.push(("status", v8::Integer::new(scope, 0).into()));
            fields.push(("body", v8_str(scope, "").into()));
            fields.push(("error", v8_str(scope, &error).into()));
        }
    }
    let object = v8::Object::new(scope);
    for (name, value) in fields {
        let key = v8_str(scope, name);
        object.set(scope, key.into(), value);
    }
    retval.set(object.into());
}
