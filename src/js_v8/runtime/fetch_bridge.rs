use super::network::{NetworkTaskResult, apply_cors_to_headers, youtube_network_debug_enabled};
use super::{ctx_network, v8_str};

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
    let result = crate::fetch::http::fetch_response_with_capabilities(
        &url,
        &method,
        body_arg,
        &request_headers,
        doc_url.as_deref(),
        credentials,
        &capabilities,
    )
    .map_err(|error| error.to_string())
    .and_then(|mut response| {
        let include = url::Url::parse(&url)
            .is_ok_and(|target| credentials.allows(doc_url.as_deref(), &target));
        response.headers =
            apply_cors_to_headers(doc_url.as_deref(), &url, include, &response.headers)?;
        Ok(response)
    });
    if debug_net {
        match &result {
            Ok(response) => log::info!(
                target: "aurora::net",
                "[NET] JS {method} {url} -> {} {}B",
                response.status,
                response.body.len()
            ),
            Err(error) => {
                log::info!(target: "aurora::net", "[NET] JS {method} {url} -> error {error}")
            }
        }
    }
    set_fetch_result(scope, &mut retval, result);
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
    let headers = url::form_urlencoded::parse(headers.as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let credentials =
        crate::fetch::http::CredentialsMode::parse(&args.get(4).to_rust_string_lossy(scope));

    let Some(tasks) = ctx_network(scope) else {
        return;
    };
    let id = tasks
        .borrow_mut()
        .start(url, method, body, headers, credentials);
    retval.set(v8::Integer::new(scope, id as i32).into());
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
        Some(crate::fetch::http::PollHead::Complete(result)) => {
            set_fetch_result(scope, &mut retval, result)
        }
        Some(crate::fetch::http::PollHead::Streaming(head)) => {
            let obj = v8::Object::new(scope);
            let mut headers = url::form_urlencoded::Serializer::new(String::new());
            for (name, value) in &head.headers {
                headers.append_pair(name, value);
            }
            let headers = headers.finish();
            obj.set(
                scope,
                v8_str(scope, "ok").into(),
                v8::Boolean::new(scope, true).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "streaming").into(),
                v8::Boolean::new(scope, true).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "id").into(),
                v8::Integer::new_from_unsigned(scope, id).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "status").into(),
                v8::Integer::new(scope, head.status.into()).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "statusText").into(),
                v8_str(scope, &head.status_text).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "headers").into(),
                v8_str(scope, &headers).into(),
            );
            retval.set(obj.into());
        }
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

fn set_fetch_result(
    scope: &mut v8::PinScope<'_, '_>,
    retval: &mut v8::ReturnValue,
    result: NetworkTaskResult,
) {
    let obj = v8::Object::new(scope);
    match result {
        Ok(response) => {
            let store =
                v8::ArrayBuffer::new_backing_store_from_vec(response.body.to_vec()).make_shared();
            let body_bytes = v8::ArrayBuffer::with_backing_store(scope, &store);
            let mut headers = url::form_urlencoded::Serializer::new(String::new());
            for (name, value) in &response.headers {
                headers.append_pair(name, value);
            }
            let headers = headers.finish();
            obj.set(
                scope,
                v8_str(scope, "ok").into(),
                v8::Boolean::new(scope, true).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "status").into(),
                v8::Integer::new(scope, response.status.into()).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "statusText").into(),
                v8_str(scope, &response.status_text).into(),
            );
            obj.set(scope, v8_str(scope, "bodyBytes").into(), body_bytes.into());
            obj.set(
                scope,
                v8_str(scope, "headers").into(),
                v8_str(scope, &headers).into(),
            );
        }
        Err(error) => {
            obj.set(
                scope,
                v8_str(scope, "ok").into(),
                v8::Boolean::new(scope, false).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "status").into(),
                v8::Integer::new(scope, 0).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "body").into(),
                v8_str(scope, "").into(),
            );
            obj.set(
                scope,
                v8_str(scope, "error").into(),
                v8_str(scope, &error).into(),
            );
        }
    }
    retval.set(obj.into());
}
