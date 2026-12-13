use super::{blank_dom, spawn_binary_response_server};
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_readable_stream_and_response_body_streaming() {
    let raw = vec![0x01, 0x80, 0xfe, 0xff, 0x41];
    let port = spawn_binary_response_server(2, "application/octet-stream", raw);
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(&format!(
            r#"
            function hex(u8) {{
                return Array.from(u8, function(b) {{ return (b < 16 ? '0' : '') + b.toString(16); }}).join('');
            }}

            // 1. Pull-based ReadableStream + locking + releaseLock + closed + async iteration.
            (async function() {{
                var pulled = 0;
                var s = new ReadableStream({{
                    pull: function(c) {{
                        pulled++;
                        if (pulled === 1) c.enqueue('a');
                        else if (pulled === 2) c.enqueue('b');
                        else c.close();
                    }}
                }});
                var tag = Object.prototype.toString.call(s);
                var r = s.getReader();
                var lockedWhileHeld = s.locked;
                var lockDoubleThrew = false;
                try {{ s.getReader(); }} catch (e) {{ lockDoubleThrew = e instanceof TypeError; }}
                var first = await r.read();
                r.releaseLock();
                var lockedAfterRelease = s.locked;
                var rest = [];
                for await (var chunk of s) {{ rest.push(chunk); }}
                globalThis.__streamBasic = [
                    tag,
                    lockedWhileHeld,
                    lockDoubleThrew,
                    first.value,
                    lockedAfterRelease,
                    rest.join(','),
                    s.locked
                ].join('|');
            }})();

            // 2. cancel() and error() propagation.
            (async function() {{
                var cancelReason = '';
                var cs = new ReadableStream({{
                    start: function(c) {{ c.enqueue(1); }},
                    cancel: function(reason) {{ cancelReason = String(reason); }}
                }});
                await cs.cancel('done-early');

                var es = new ReadableStream({{
                    start: function(c) {{ c.error(new Error('boom')); }}
                }});
                var er = es.getReader();
                var errMsg = '';
                try {{ await er.read(); }} catch (e) {{ errMsg = e.message; }}
                var closedErr = '';
                try {{ await er.closed; }} catch (e) {{ closedErr = e.message; }}
                globalThis.__streamControl = [cancelReason, errMsg, closedErr].join('|');
            }})();

            // 3. tee() and streaming new Response(stream).clone().
            (async function() {{
                var chunks = [new Uint8Array([0x68, 0x69]), new Uint8Array([0x21])];
                var idx = 0;
                var src = new ReadableStream({{
                    pull: function(c) {{
                        if (idx < chunks.length) c.enqueue(chunks[idx++]);
                        else c.close();
                    }}
                }});
                var resp = new Response(src);
                var cloned = resp.clone();
                var results = await Promise.all([resp.text(), cloned.bytes()]);
                globalThis.__streamResp = [
                    new Response(null).body === null,
                    results[0],
                    hex(results[1])
                ].join('|');
            }})();

            // 4. fetch().body as ReadableStream (reader + for-await) and Blob.stream().
            (async function() {{
                var url = 'http://127.0.0.1:{port}/stream';
                var r1 = await fetch(url);
                var isStream = r1.body instanceof ReadableStream;
                var usedBefore = r1.bodyUsed;
                var reader = r1.body.getReader();
                var out1 = [];
                while (true) {{
                    var step = await reader.read();
                    if (step.done) break;
                    out1.push(hex(step.value));
                }}
                var usedAfter = r1.bodyUsed;

                var r2 = await fetch(url);
                var out2 = [];
                for await (var c of r2.body) {{ out2.push(hex(c)); }}

                var blob = new Blob([new Uint8Array([0xde, 0xad, 0xbe, 0xef])]);
                var outBlob = [];
                for await (var bc of blob.stream()) {{ outBlob.push(hex(bc)); }}

                globalThis.__fetchStream = [
                    isStream,
                    usedBefore,
                    usedAfter,
                    out1.join(''),
                    out2.join(''),
                    outBlob.join('')
                ].join('|');
            }})();
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[typeof __streamBasic, typeof __streamControl, typeof __streamResp, typeof __fetchStream].join(',')",
    ) != Ok("string,string,string,string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }

    assert_eq!(
        runtime.eval_to_string("__streamBasic"),
        Ok("[object ReadableStream]|true|true|a|false|b|false".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__streamControl"),
        Ok("done-early|boom|boom".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__streamResp"),
        Ok("true|hi!|686921".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchStream"),
        Ok("true|false|true|0180feff41|0180feff41|deadbeef".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_stream_incremental_wire_chunks_and_abort_mid_stream() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    // 1. Gated chunked server: flushes chunk 1 and waits on `gate` before
    // sending chunk 2 + EOF. A buffered client would deadlock here.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (gate1_tx, gate1_rx) = mpsc::channel::<()>();
    let (gate2_tx, gate2_rx) = mpsc::channel::<()>();
    let (gate3_tx, gate3_rx) = mpsc::channel::<()>();

    std::thread::spawn(move || {
        let mut gates = [Some(gate1_rx), Some(gate2_rx), Some(gate3_rx)];
        for (idx, stream) in listener.incoming().take(3).enumerate() {
            let mut stream = stream.expect("accept");
            let gate = gates[idx].take().expect("gate");
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\n5\r\nhello\r\n"
                )
                .expect("write chunk 1");
                stream.flush().expect("flush chunk 1");
                // Wait until the client has observed chunk 1 (or aborted).
                let _ = gate.recv_timeout(std::time::Duration::from_secs(5));
                let _ = write!(stream, "6\r\n world\r\n0\r\n\r\n");
                let _ = stream.flush();
            });
        }
    });

    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            var dec = new TextDecoder();
            // Request 1: fetch().body streams chunk 1 before chunk 2 is sent.
            (async function() {{
                var res = await fetch('http://127.0.0.1:{port}/s1');
                var reader = res.body.getReader();
                var c1 = await reader.read();
                globalThis.__fetchChunk1 = dec.decode(c1.value);
                var c2 = await reader.read();
                var c3 = await reader.read();
                globalThis.__fetchRest = dec.decode(c2.value) + '|' + c3.done;
            }})();

            // Request 2: XHR fires progress with chunk 1 before chunk 2 is sent.
            var xhr = new XMLHttpRequest();
            var xhrProgress = [];
            xhr.onprogress = function(e) {{ xhrProgress.push(e.loaded + ':' + xhr.responseText); }};
            xhr.onload = function() {{ globalThis.__xhrDone = xhr.responseText + '|' + xhrProgress.join(','); }};
            xhr.open('GET', 'http://127.0.0.1:{port}/s2', true);
            xhr.send();
            globalThis.__xhrRef = xhr;

            // Request 3: AbortSignal cancels mid-stream after chunk 1.
            (async function() {{
                var ctrl = new AbortController();
                var res = await fetch('http://127.0.0.1:{port}/s3', {{ signal: ctrl.signal }});
                var reader = res.body.getReader();
                var c1 = await reader.read();
                globalThis.__abortChunk1 = dec.decode(c1.value);
                ctrl.abort();
                try {{
                    await reader.read();
                    globalThis.__abortErr = 'unexpected-ok';
                }} catch (e) {{
                    globalThis.__abortErr = e.name;
                }}
            }})();
            "#
        ))
        .unwrap();

    // Pump until chunk 1 arrives on all three streams BEFORE releasing any gate!
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[globalThis.__fetchChunk1 || '', __xhrRef.responseText || '', globalThis.__abortChunk1 || '', globalThis.__abortErr || ''].join('|')",
    ) != Ok("hello|hello|hello|AbortError".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__fetchChunk1"),
        Ok("hello".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrRef.responseText"),
        Ok("hello".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__abortChunk1"),
        Ok("hello".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__abortErr"),
        Ok("AbortError".to_string())
    );

    // Now release the server gates so chunk 2 + EOF arrive on requests 1 & 2.
    let _ = gate1_tx.send(());
    let _ = gate2_tx.send(());
    let _ = gate3_tx.send(());

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __fetchRest + '|' + typeof __xhrDone")
        != Ok("string|string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__fetchRest"),
        Ok(" world|true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrDone"),
        Ok("hello world|5:hello,11:hello world".to_string())
    );
}
