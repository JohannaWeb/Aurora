use super::{blank_dom, spawn_body_echo_server};
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

#[test]
fn v8_supports_storage_and_fetch() {
    let mut runtime = V8Runtime::new(blank_dom());

    // localStorage
    runtime
        .execute("localStorage.setItem('test', 'value');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("localStorage.getItem('test')"),
        Ok("value".to_string())
    );
    runtime.execute("localStorage.removeItem('test');").unwrap();
    assert_eq!(
        runtime.eval_to_string("localStorage.getItem('test')"),
        Ok("null".to_string())
    );

    // fetch polyfill (basic check)
    assert_eq!(
        runtime.eval_to_string("typeof fetch"),
        Ok("function".to_string())
    );
    // Keep this deterministic: the bridge itself has a transport-level test,
    // while this checks the browser-facing Promise surface.
    runtime
        .eval_with_internals(
            r#"
            __aurora.__aurora_fetch_start__ = function() { return 1; };
            __aurora.__aurora_fetch_poll__ = function() {
                return { ok: true, status: 200, statusText: 'OK', body: '', headers: '' };
            };
            "#,
        )
        .unwrap();
    runtime
        .execute("globalThis.p = fetch('https://google.com')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.p instanceof Promise"),
        Ok("true".to_string())
    );

    // atob / btoa
    assert_eq!(
        runtime.eval_to_string("btoa('hello')"),
        Ok("aGVsbG8=".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("atob('aGVsbG8=')"),
        Ok("hello".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_forward_headers_and_preserve_http_status() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://www.youtube.com/");

    runtime
        .eval_with_internals(
            r#"
            globalThis.__networkCalls = [];
            globalThis.__networkResult = {
                ok: true,
                status: 418,
                statusText: "I'm a teapot",
                body: '{"error":"teapot"}',
                headers: 'content-type=application%2Fjson&x-test=present'
            };
            globalThis.__recordNetworkCall = function(url, method, body, headers) {
                __networkCalls.push([url, method, body, headers].join('|'));
                return __networkResult;
            };
            __aurora.__aurora_fetch_sync__ = __recordNetworkCall;
            __aurora.__aurora_fetch_start__ = function(url, method, body, headers) {
                __recordNetworkCall(url, method, body, headers);
                return 7;
            };
            __aurora.__aurora_fetch_poll__ = function() { return __networkResult; };

            var request = new Request('/youtubei/v1/browse', {
                method: 'POST',
                body: '{"browseId":"FEwhat_to_watch"}',
                headers: { 'X-Youtube-Client-Name': '1' }
            });
            globalThis.__fetchPromise = fetch(request, {
                headers: new Headers([['X-Youtube-Client-Version', '2.20260619']])
            });

            var xhr = new XMLHttpRequest();
            xhr.open('POST', '/youtubei/v1/next', false);
            xhr.setRequestHeader('Content-Type', 'application/json+protobuf');
            xhr.setRequestHeader('X-Goog-Visitor-Id', 'visitor token');
            xhr.send('{}');
            globalThis.__xhrSummary = [
                xhr.status,
                xhr.responseText,
                xhr.getResponseHeader('content-type'),
                xhr.getResponseHeader('x-test'),
                xhr.getAllResponseHeaders().indexOf('x-test: present') >= 0
            ].join('|');
            __fetchPromise.then(function(response) {
                globalThis.__fetchSummary = [
                    response.status,
                    response.statusText,
                    response.ok,
                    response.headers.get('content-type')
                ].join('|');
            });
            "#,
        )
        .unwrap();
    runtime.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));

    assert_eq!(
        runtime.eval_to_string("__networkCalls[0]"),
        Ok("https://www.youtube.com/youtubei/v1/browse|POST|{\"browseId\":\"FEwhat_to_watch\"}|x-youtube-client-name=1&x-youtube-client-version=2.20260619".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__networkCalls[1]"),
        Ok("https://www.youtube.com/youtubei/v1/next|POST|{}|content-type=application%2Fjson%2Bprotobuf&x-goog-visitor-id=visitor%20token".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrSummary"),
        Ok("418|{\"error\":\"teapot\"}|application/json|present|true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchSummary"),
        Ok("418|I'm a teapot|false|application/json".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_send_binary_bodies_as_bytes() {
    // YouTube posts its continuation requests as gzip-compressed Uint8Arrays;
    // stringifying them sent "31,139,8,..." and got a 400 back.
    let port = spawn_body_echo_server(3);
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            var url = 'http://127.0.0.1:{port}/';
            var xhr = new XMLHttpRequest();
            xhr.open('POST', url, false);
            xhr.send(new Uint8Array([31, 139, 8, 0, 255]));
            globalThis.__xhr = xhr.responseText;
            var bytes = new Uint8Array([0, 1, 2, 3, 4, 5]);
            fetch(new Request(url, {{ method: 'POST', body: bytes.subarray(2, 5) }}))
                .then(function(r) {{ return r.text(); }})
                .then(function(t) {{ globalThis.__fetchView = t; }});
            fetch(url, {{ method: 'POST', body: 'é' }})
                .then(function(r) {{ return r.text(); }})
                .then(function(t) {{ globalThis.__fetchText = t; }});
            "#
        ))
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("__xhr"),
        Ok("1f8b0800ff".to_string())
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __fetchView + typeof __fetchText")
        != Ok("stringstring".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__fetchView"),
        Ok("020304".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchText"),
        Ok("c3a9".to_string())
    );
}
