use std::io::{BufRead, BufReader, Read, Write};
use std::time::Duration;

use super::blank_dom;
use crate::js_engine::NavigationHost;
use crate::js_v8::V8Runtime;

/// Serve `count` requests on a local port; each arrives on the channel as
/// `METHOD path|content-type|body`.
fn record_requests(count: usize) -> (u16, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(count) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            let _ = reader.read_line(&mut request_line);
            let (mut content_type, mut length) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-type") {
                        content_type = value.trim().to_string();
                    } else if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);
            let mut parts = request_line.split_whitespace();
            let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let _ = sender.send(format!(
                "{method} {path}|{content_type}|{}",
                String::from_utf8_lossy(&body)
            ));
            let _ = write!(
                stream,
                "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n"
            );
        }
    });
    (port, receiver)
}

#[test]
fn send_beacon_posts_its_body_without_waiting_for_a_reader() {
    let (port, requests) = record_requests(2);
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/watch?v=1"));
    let sent = runtime.eval_to_string(
        r#"(() => {
        const errors = [];
        for (const call of [
            () => navigator.sendBeacon('ftp://example.com/'),
            () => navigator.sendBeacon(),
            () => Navigator.prototype.sendBeacon.call({}, '/x'),
        ]) {
            try { call(); errors.push('none'); } catch (e) { errors.push(e.name); }
        }
        return [
            navigator.sendBeacon('/text', 'hello'),
            navigator.sendBeacon('/blob', new Blob(['{"a":1}'], { type: 'application/json' })),
            navigator.sendBeacon('/big', 'x'.repeat(64 * 1024 + 1)),
            errors.join('|'),
        ].join(',');
    })()"#,
    );
    assert_eq!(
        sent,
        Ok("true,true,false,TypeError|TypeError|TypeError".to_string())
    );
    let mut received: Vec<String> = (0..2)
        .map(|_| {
            requests
                .recv_timeout(Duration::from_secs(5))
                .expect("beacon arrives")
        })
        .collect();
    received.sort();
    assert_eq!(
        received,
        [
            "POST /blob|application/json|{\"a\":1}",
            "POST /text|text/plain;charset=UTF-8|hello",
        ]
    );
}
