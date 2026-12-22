use super::blank_dom;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

#[test]
fn v8_text_encoder_and_text_decoder_match_whatwg_encoding() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const enc = new TextEncoder();
            const encUndef = Array.from(enc.encode());
            const encSurrogate = Array.from(enc.encode('a\uD800😀'));
            const buf = new Uint8Array(5);
            const r1 = enc.encodeInto('a😀b', buf);

            const dec = new TextDecoder();
            const bom = new Uint8Array([0xEF, 0xBB, 0xBF, 0x68, 0x69]);
            const keepBom = new TextDecoder('utf-8', { ignoreBOM: true }).decode(bom);
            const stripBom = dec.decode(bom);

            // Split BOM + 4-byte UTF-8 sequence across streamed chunks.
            const s1 = dec.decode(new Uint8Array([0xEF, 0xBB]), { stream: true });
            const s2 = dec.decode(new Uint8Array([0xBF, 0xF0, 0x9F]), { stream: true });
            const s3 = dec.decode(new Uint8Array([0x98, 0x80]), { stream: false });

            // Invalid UTF-8 handling: replacement vs fatal TypeError.
            const replaced = dec.decode(new Uint8Array([0x61, 0xFF, 0x62]));
            let fatalErr = '';
            try {
                new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xC2]));
            } catch (e) { fatalErr = e.name; }

            let badLabel = '';
            try { new TextDecoder('invalid-encoding'); } catch (e) { badLabel = e.name; }
            let noNew = '';
            try { TextDecoder(); } catch (e) { noNew = e.name; }

            const latin = new TextDecoder('latin1').decode(new Uint8Array([0x80, 0xE9]));
            const utf16 = new TextDecoder('utf-16le').decode(new Uint8Array([0xFF, 0xFE, 0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE]).buffer);
            const subview = new TextDecoder().decode(new DataView(new Uint8Array([99, 0x6F, 0x6B, 99]).buffer, 1, 2));

            return [
                enc.encoding,
                Object.prototype.toString.call(enc),
                encUndef.length,
                encSurrogate.join(','),
                r1.read + ':' + r1.written + ':' + Array.from(buf).join(','),
                dec.encoding + ':' + dec.fatal + ':' + dec.ignoreBOM,
                stripBom,
                keepBom.charCodeAt(0) === 0xFEFF,
                s1 + '|' + s2 + '|' + s3,
                replaced === 'a\uFFFD' + 'b',
                fatalErr,
                badLabel,
                noNew,
                latin,
                utf16,
                subview,
            ].join(' / ');
        })()"#
        ),
        Ok("utf-8 / [object TextEncoder] / 0 / 97,239,191,189,240,159,152,128 / 3:5:97,240,159,152,128 / utf-8:false:false / hi / true / ||😀 / true / TypeError / RangeError / TypeError / €é / A😀 / ok".into())
    );
}

#[test]
fn v8_atob_and_btoa_preserve_latin1_bytes_and_throw_on_invalid() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            // Full 0x00..=0xFF binary Latin-1 roundtrip (must NOT UTF-8 encode >= 0x80).
            let raw = '';
            for (let i = 0; i < 256; i++) raw += String.fromCharCode(i);
            const encoded = btoa(raw);
            const decoded = atob(encoded);
            let roundtripOk = decoded.length === 256;
            for (let i = 0; i < 256 && roundtripOk; i++) {
                if (decoded.charCodeAt(i) !== i) roundtripOk = false;
            }
            // High byte 0xA7 must encode as single byte 0xA7 ("pw=="), NOT UTF-8 [0xC2, 0xA7] ("wqc=").
            const highByte = btoa(String.fromCharCode(0xA7));
            // Forgiving-base64 decode: strips ASCII whitespace and accepts unpadded input.
            const unpadded = atob(' \t\n\f\r aGVsbG8 ');
            let btoaErr = '';
            try { btoa('\u0100'); } catch (e) { btoaErr = e.name; }
            let atobErr = '';
            try { atob('a'); } catch (e) { atobErr = e.name; }
            return [roundtripOk, highByte, unpadded, btoaErr, atobErr].join('|');
        })()"#
        ),
        Ok("true|pw==|hello|InvalidCharacterError|InvalidCharacterError".into())
    );
}

#[test]
fn v8_postmessage_empty_post_length_origin_referer_and_stream_body() {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_bg = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            let mut cl = String::new();
            let mut origin = String::new();
            let mut referer = String::new();
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let v = v.trim();
                    if k.eq_ignore_ascii_case("content-length") {
                        cl = v.to_string();
                        content_len = v.parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("origin") {
                        origin = v.to_string();
                    } else if k.eq_ignore_ascii_case("referer") {
                        referer = v.to_string();
                    }
                }
            }
            let mut body = vec![0u8; content_len];
            if content_len > 0 {
                let _ = reader.read_exact(&mut body);
            }
            let path = req_line.split_whitespace().nth(1).unwrap_or("").to_string();
            seen_bg.lock().unwrap().push(format!(
                "{path}|cl={cl}|origin={origin}|referer={referer}|body={}",
                String::from_utf8_lossy(&body)
            ));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
            );
        }
    });

    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/watch?v=1"));
    runtime
        .execute(&format!(
            r#"
            globalThis.__msgs = [];
            window.addEventListener('message', e => __msgs.push(e.data + '@' + e.origin + ':' + (e.source === window)));
            window.postMessage('hi', '*');
            window.postMessage('blocked', 'https://other.example');
            globalThis.__done = 0;
            fetch('http://127.0.0.1:{port}/empty', {{ method: 'POST' }}).then(() => __done++);
            const stream = new ReadableStream({{
                start(ctrl) {{
                    ctrl.enqueue(new TextEncoder().encode('{{"ok":true}}'));
                    ctrl.close();
                }}
            }});
            fetch('http://127.0.0.1:{port}/stream', {{ method: 'POST', body: stream, duplex: 'half' }}).then(() => __done++);
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        if runtime.eval_to_string("__done").ok().as_deref() == Some("2")
            && runtime.eval_to_string("__msgs.length").ok().as_deref() == Some("1")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert_eq!(
        runtime.eval_to_string("__msgs.join(',')"),
        Ok(format!("hi@http://127.0.0.1:{port}:true"))
    );
    assert!(
        runtime
            .eval_to_string("navigator.appVersion.indexOf('Chrome/') >= 0")
            .unwrap()
            == "true"
    );
    let mut records = seen.lock().unwrap().clone();
    records.sort();
    assert_eq!(
        records,
        vec![
            format!(
                "/empty|cl=0|origin=http://127.0.0.1:{port}|referer=http://127.0.0.1:{port}/watch?v=1|body="
            ),
            format!(
                "/stream|cl=11|origin=http://127.0.0.1:{port}|referer=http://127.0.0.1:{port}/watch?v=1|body={{\"ok\":true}}"
            ),
        ]
    );
}

#[test]
fn navigator_names_aurora_with_a_chrome_compatibility_token() {
    let mut runtime = V8Runtime::new(blank_dom());
    let expected = format!(
        "Mozilla/5.0 (Linux; x86_64) Aurora/{} Chrome/",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        runtime.eval_to_string(
            "[navigator.userAgent === __ua, 'userAgentData' in navigator, navigator.vendor].join(',')"
                .replace("__ua", &format!("'{}'", crate::fetch::http::USER_AGENT))
                .as_str()
        ),
        Ok("true,false,Google Inc.".to_string())
    );
    assert!(crate::fetch::http::USER_AGENT.starts_with(&expected));
}

#[test]
#[cfg(not(windows))]
fn window_messages_clone_between_realms_and_preserve_the_sender() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://messages.test/path");
    assert_eq!(
        runtime.eval_to_string(
            r#"
            const iframe = document.createElement('iframe');
            document.body.appendChild(iframe);
            const child = iframe.contentWindow;
            const replies = [];
            window.onmessage = event => replies.push([
                event.data, event.source === child, event.origin, event.isTrusted
            ]);
            child.eval(`
                window.onmessage = event => {
                    parent.postMessage([
                        event.source === parent, event.origin, event.data.count,
                        event.data instanceof Object, event.data.bytes[0]
                    ]);
                };
            `);
            const bytes = new Uint8Array([37]);
            const data = {count: 1, bytes};
            child.postMessage(data, { transfer: [bytes.buffer] });
            data.count = 2;
            child.postMessage('blocked', 'https://other.invalid');
            replies.length === 0 && bytes.byteLength === 0;
        "#
        ),
        Ok("true".into())
    );
    runtime.tick(crate::clock::now());
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("JSON.stringify(replies)"),
        Ok(
            r#"[[[true,"https://messages.test",1,true,37],true,"https://messages.test",true]]"#
                .into()
        )
    );
    assert_eq!(
        runtime.eval_to_string(
            r#"
            [() => child.postMessage(() => {}), () => child.postMessage(null, 'bad url')]
                .map(send => { try { send(); } catch (error) { return error.name; } }).join('|')
        "#
        ),
        Ok("DataCloneError|SyntaxError".into())
    );
}
