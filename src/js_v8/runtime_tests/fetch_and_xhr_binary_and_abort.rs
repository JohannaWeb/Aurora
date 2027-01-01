use super::{blank_dom, page_on, spawn_binary_response_server, spawn_body_echo_server};
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_fetch_and_xhr_preserve_binary_response_bodies() {
    // Non-UTF-8 bytes (NUL, invalid continuation/lead bytes, gzip header) must
    // survive untouched instead of being replaced with U+FFFD or empty buffers.
    let raw = vec![0x00, 0x80, 0xff, 0xfe, 0x1f, 0x8b, 0x08];
    let port = spawn_binary_response_server(4, "application/octet-stream", raw);
    let empty_port = spawn_binary_response_server(2, "application/octet-stream", Vec::new());
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            function hex(buf) {{
                return Array.from(new Uint8Array(buf), function(b) {{
                    return (b < 16 ? '0' : '') + b.toString(16);
                }}).join('');
            }}
            var url = 'http://127.0.0.1:{port}/bin';
            var emptyUrl = 'http://127.0.0.1:{empty_port}/empty';

            // 1. Sync XHR arraybuffer + readyState/progress events
            var states = [];
            var progress = '';
            var xhr = new XMLHttpRequest();
            xhr.onreadystatechange = function() {{ states.push(xhr.readyState); }};
            xhr.onprogress = function(e) {{ progress = [e.lengthComputable, e.loaded, e.total].join(':'); }};
            xhr.open('GET', url, false);
            xhr.responseType = 'arraybuffer';
            xhr.send();
            globalThis.__xhrSync = [
                xhr.response instanceof ArrayBuffer,
                hex(xhr.response),
                xhr.status,
                xhr.statusText,
                xhr.responseURL === url,
                states.join(','),
                progress
            ].join('|');

            // 2. Async XHR arraybuffer
            var xhrAsync = new XMLHttpRequest();
            xhrAsync.open('GET', url, true);
            xhrAsync.responseType = 'arraybuffer';
            xhrAsync.onload = function() {{
                globalThis.__xhrAsync = (xhrAsync.response instanceof ArrayBuffer) + '|' + hex(xhrAsync.response);
            }};
            xhrAsync.send();

            // 3. Async XHR blob
            var xhrBlob = new XMLHttpRequest();
            xhrBlob.open('GET', url, true);
            xhrBlob.responseType = 'blob';
            xhrBlob.onload = function() {{
                var b = xhrBlob.response;
                b.slice(1, 4).arrayBuffer().then(function(buf) {{
                    globalThis.__xhrBlob = [b instanceof Blob, b.size, b.type, hex(buf)].join('|');
                }});
            }};
            xhrBlob.send();

            // 4. fetch().arrayBuffer(), .bytes(), .blob(), .clone() isolation
            fetch(url).then(function(r) {{
                var isResp = r instanceof Response;
                var c1 = r.clone();
                var c2 = r.clone();
                return Promise.all([r.arrayBuffer(), c1.bytes(), c2.blob().then(function(b) {{
                    return b.arrayBuffer().then(function(buf) {{ return [b instanceof Blob, b.size, b.type, hex(buf)].join(':'); }});
                }})]).then(function(parts) {{
                    new Uint8Array(parts[0])[0] = 0xaa; // mutating original must not touch clone
                    return [isResp, hex(parts[0]), hex(parts[1].buffer), parts[2]].join('|');
                }});
            }}).then(function(s) {{ globalThis.__fetchBin = s; }});

            // 5. Empty binary responses (fetch + sync XHR)
            var xhrEmpty = new XMLHttpRequest();
            xhrEmpty.open('GET', emptyUrl, false);
            xhrEmpty.responseType = 'arraybuffer';
            xhrEmpty.send();
            globalThis.__emptyXhr = (xhrEmpty.response instanceof ArrayBuffer) + '|' + xhrEmpty.response.byteLength;
            fetch(emptyUrl).then(function(r) {{ return r.arrayBuffer(); }}).then(function(buf) {{
                globalThis.__emptyFetch = (buf instanceof ArrayBuffer) + '|' + buf.byteLength;
            }});

            // 6. Direct Response and Blob construction + Blob POST body
            var src = new Uint8Array([1, 2, 3, 255]);
            var rLocal = new Response(src.buffer, {{ headers: {{ 'Content-Type': 'video/mp4' }} }});
            src[0] = 99;
            rLocal.bytes().then(function(b) {{ globalThis.__localResp = hex(b.buffer); }});

            var blob = new Blob([new Uint8Array([0xde, 0xad]).subarray(0, 2), 'hi'], {{ type: 'Application/Octet-Stream' }});
            blob.text().then(function(t) {{
                globalThis.__blobInfo = [blob.size, blob.type, t.slice(-2)].join('|');
            }});
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[typeof __xhrAsync, typeof __xhrBlob, typeof __fetchBin, typeof __emptyFetch, typeof __localResp, typeof __blobInfo].join(',')",
    ) != Ok("string,string,string,string,string,string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }

    assert_eq!(
        runtime.eval_to_string("__xhrSync"),
        Ok("true|0080fffe1f8b08|200|OK|true|2,3,4|true:7:7".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrAsync"),
        Ok("true|0080fffe1f8b08".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrBlob"),
        Ok("true|7|application/octet-stream|80fffe".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchBin"),
        Ok(
            "true|aa80fffe1f8b08|0080fffe1f8b08|true:7:application/octet-stream:0080fffe1f8b08"
                .to_string()
        )
    );
    assert_eq!(
        runtime.eval_to_string("__emptyXhr"),
        Ok("true|0".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__emptyFetch"),
        Ok("true|0".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__localResp"),
        Ok("010203ff".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__blobInfo"),
        Ok("4|application/octet-stream|hi".to_string())
    );

    // Also verify Blob POST request bodies reach the server as raw bytes.
    let echo_port = spawn_body_echo_server(1);
    let mut runtime = page_on(echo_port);
    runtime
        .execute(&format!(
            r#"
            fetch('http://127.0.0.1:{echo_port}/', {{
                method: 'POST',
                body: new Blob([new Uint8Array([0xde, 0xad]), 'hi'])
            }}).then(function(r) {{ return r.text(); }})
              .then(function(t) {{ globalThis.__blobPost = t; }});
            "#
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __blobPost") != Ok("string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__blobPost"),
        Ok("dead6869".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_abort_cancellation() {
    let mut runtime = V8Runtime::new(blank_dom());

    // 1. Pre-aborted signals must reject without ever starting a network call.
    runtime
        .eval_with_internals(
            r#"
            globalThis.__starts = [];
            globalThis.__aborts = [];
            var origStart = __aurora.__aurora_fetch_start__;
            var origPoll = __aurora.__aurora_fetch_poll__;
            var origAbort = __aurora.__aurora_fetch_abort__;
            __aurora.__aurora_fetch_start__ = function(url) {
                __starts.push(url);
                return __starts.length;
            };
            __aurora.__aurora_fetch_poll__ = function() { return null; };
            __aurora.__aurora_fetch_abort__ = function(id) { __aborts.push(id); };

            fetch('https://example.test/pre-default', { signal: AbortSignal.abort() }).then(
                function() { globalThis.__preDefault = 'resolved'; },
                function(e) { globalThis.__preDefault = e.name; }
            );
            fetch(new Request('https://example.test/pre-custom', { signal: AbortSignal.abort('stop-now') })).then(
                function() { globalThis.__preCustom = 'resolved'; },
                function(e) { globalThis.__preCustom = String(e); }
            );

            // 2. In-flight fetch abort rejects with AbortError and cancels the Rust task.
            var c1 = new AbortController();
            fetch('https://example.test/in-flight', { signal: c1.signal }).then(
                function() { globalThis.__inFlight = 'resolved'; },
                function(e) { globalThis.__inFlight = e.name; }
            );
            c1.abort();

            // 3. In-flight XHR abort fires readystatechange(4) -> abort -> loadend, resets to 0.
            globalThis.__xhr = new XMLHttpRequest();
            var xhr = globalThis.__xhr;
            var events = [];
            xhr.onreadystatechange = function() { events.push('rs:' + xhr.readyState); };
            xhr.onabort = function() { events.push('abort'); };
            xhr.onload = function() { events.push('load'); };
            xhr.onerror = function() { events.push('error'); };
            xhr.onloadend = function() { events.push('loadend'); };
            xhr.open('GET', 'https://example.test/xhr-slow', true);
            xhr.send();
            xhr.abort();
            var afterAbortState = xhr.readyState;
            // Calling abort() again when idle fires no extra events.
            xhr.abort();
            globalThis.__xhrAbort = events.join(',') + '|' + afterAbortState + '|' + xhr.readyState;

            // Restore real hooks for live reuse check below.
            __aurora.__aurora_fetch_start__ = origStart;
            __aurora.__aurora_fetch_poll__ = origPoll;
            __aurora.__aurora_fetch_abort__ = origAbort;
            "#,
        )
        .unwrap();
    runtime.tick(std::time::Instant::now() + std::time::Duration::from_millis(10));

    assert_eq!(
        runtime.eval_to_string("__preDefault"),
        Ok("AbortError".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__preCustom"),
        Ok("stop-now".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__inFlight"),
        Ok("AbortError".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__starts.length + '|' + __aborts.join(',')"),
        Ok("2|1,2".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrAbort"),
        Ok("rs:4,abort,loadend|0|0".to_string())
    );

    // 4. Reusing the aborted XHR instance against a real local server succeeds cleanly.
    let port = spawn_binary_response_server(1, "text/plain", b"recovered".to_vec());
    runtime
        .execute(&format!(
            r#"
            __xhr.open('GET', 'http://127.0.0.1:{port}/reuse', true);
            __xhr.onload = function() {{ globalThis.__reused = __xhr.status + ':' + __xhr.responseText; }};
            __xhr.send();
            "#
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __reused") != Ok("string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__reused"),
        Ok("200:recovered".to_string())
    );
}
