use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use crate::fetch::profile::ProfileContext;
use crate::html::Parser;
use crate::identity::Capabilities;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

fn runtime_with_profile(profile: ProfileContext, url: &str) -> V8Runtime {
    let dom = Parser::new("<html><body></body></html>").parse_document();
    let mut rt = V8Runtime::with_profile(dom, None, Capabilities::all(), profile);
    rt.set_document_url(url);
    rt
}

#[test]
fn v8_runtimes_isolate_cookies_and_local_storage_by_profile_and_share_within_profile() {
    let alice = ProfileContext::new("did:aurora:alice");
    let bob = ProfileContext::new("did:aurora:bob");

    let mut alice_tab_1 = runtime_with_profile(alice.clone(), "https://app.example/page1");
    let mut alice_tab_2 = runtime_with_profile(alice, "https://app.example/page2");
    let mut bob_tab = runtime_with_profile(bob, "https://app.example/page1");

    alice_tab_1
        .execute(
            r#"
            document.cookie = 'sid=alice-secret';
            localStorage.setItem('theme', 'solarized');
            "#,
        )
        .unwrap();

    // Second tab in Alice's profile shares Alice's cookies and localStorage.
    assert_eq!(
        alice_tab_2
            .eval_to_string("document.cookie + '|' + localStorage.getItem('theme')")
            .unwrap(),
        "sid=alice-secret|solarized"
    );

    // Bob's profile sees neither Alice's cookie nor her localStorage.
    assert_eq!(
        bob_tab
            .eval_to_string("document.cookie + '|' + String(localStorage.getItem('theme'))")
            .unwrap(),
        "|null"
    );
}

#[test]
fn js_fetch_enforces_cors_and_filters_cross_origin_response_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let response = if first_line.contains("/allowed") {
                "HTTP/1.1 200 OK\r\n\
                     Access-Control-Allow-Origin: http://127.0.0.1:9999\r\n\
                     Access-Control-Expose-Headers: X-Public\r\n\
                     X-Public: visible\r\n\
                     X-Secret: hidden\r\n\
                     Set-Cookie: leaked=1\r\n\
                     Content-Length: 2\r\n\
                     Connection: close\r\n\r\nok"
                    .to_owned()
            } else {
                "HTTP/1.1 200 OK\r\n\
                 Content-Length: 6\r\n\
                 Connection: close\r\n\r\nsecret"
                    .to_string()
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let mut rt = runtime_with_profile(ProfileContext::ephemeral(), "http://127.0.0.1:9999/");
    rt.execute(&format!(
        r#"
        window.__blocked = '';
        window.__allowed = '';
        fetch('http://127.0.0.1:{port}/denied')
            .then(function() {{ window.__blocked = 'unexpected-ok'; }})
            .catch(function(e) {{ window.__blocked = 'err:' + String(e); }});
        fetch('http://127.0.0.1:{port}/allowed')
            .then(function(res) {{
                var pub = res.headers.get('x-public');
                var sec = res.headers.get('x-secret');
                var sc = res.headers.get('set-cookie');
                return res.text().then(function(body) {{
                    window.__allowed = body + '|' + pub + '|' + String(sec) + '|' + String(sc);
                }});
            }})
            .catch(function(e) {{ window.__allowed = 'err:' + String(e); }});
        "#
    ))
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        rt.tick(Instant::now() + Duration::from_millis(20));
        let done = rt
            .eval_to_string("window.__blocked && window.__allowed ? 'yes' : ''")
            .unwrap();
        if done == "yes" {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = server.join();

    let blocked = rt.eval_to_string("window.__blocked").unwrap();
    assert!(
        blocked.starts_with("err:") && blocked.contains("CORS"),
        "expected cross-origin fetch without ACAO to be blocked by CORS, got: {blocked}"
    );
    assert_eq!(
        rt.eval_to_string("window.__allowed").unwrap(),
        "ok|visible|null|null"
    );
}
