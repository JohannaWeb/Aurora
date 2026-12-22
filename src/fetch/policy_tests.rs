use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::fetch::http::{
    CredentialsMode, PollHead, fetch_response_with_capabilities,
    start_streaming_request_with_capabilities,
};
use crate::fetch::{FetchError, Initiator, fetch_bytes, fetch_string};
use crate::html::Parser;
use crate::identity::{Capabilities, Identity};
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

fn spawn_counting_server(
    response: &'static str,
) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 4096];
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}/asset"), hits, handle)
}

#[test]
fn denied_http_fetches_never_touch_transport_or_warm_cache() {
    let body = "HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\nContent-Length: 5\r\n\r\nhello";
    let (url, hits, handle) = spawn_counting_server(body);

    // Warm the HTTP cache with an allowed policy first.
    let allowed = Identity::from_capabilities(Capabilities::sandboxed().network(true));
    assert_eq!(
        fetch_string(&url, &Initiator::user(), &allowed).unwrap(),
        "hello"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Denied policies must fail with CapabilityDenied even when the HTTP cache is warm.
    for caps in [
        Capabilities::sandboxed(),
        Capabilities::sandboxed().workspace_root(std::env::temp_dir()),
    ] {
        let denied = Identity::from_capabilities(caps.clone());
        assert!(matches!(
            fetch_string(&url, &Initiator::user(), &denied),
            Err(FetchError::CapabilityDenied("network"))
        ));
        assert!(matches!(
            fetch_bytes(&url, &Initiator::user(), &denied),
            Err(FetchError::CapabilityDenied("network"))
        ));
        assert!(matches!(
            fetch_response_with_capabilities(
                &url,
                "GET",
                None,
                &[],
                None,
                CredentialsMode::Include,
                &caps
            ),
            Err(FetchError::CapabilityDenied("network"))
        ));
        let mut stream = start_streaming_request_with_capabilities(
            url.clone(),
            "GET".into(),
            None,
            vec![],
            None,
            CredentialsMode::Include,
            caps,
        );
        match stream.try_poll_head() {
            Some(PollHead::Complete(Err(msg))) => {
                assert!(msg.contains("capability denied"), "unexpected error: {msg}");
            }
            _ => panic!("expected immediate CapabilityDenied on streaming request"),
        }
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let _ = handle.join();
}

#[test]
fn workspace_root_jails_file_reads_and_blocks_symlink_escape() {
    let base = std::env::temp_dir().join(format!("aurora-cap-ws-{}", std::process::id()));
    let root = base.join("workspace");
    let outside = base.join("outside");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let inside_file = root.join("ok.txt");
    let secret_file = outside.join("secret.txt");
    std::fs::write(&inside_file, "inside").unwrap();
    std::fs::write(&secret_file, "secret").unwrap();

    #[cfg(unix)]
    let escape_link = {
        let link = root.join("escape.txt");
        std::os::unix::fs::symlink(&secret_file, &link).unwrap();
        link
    };

    let inside_url = url::Url::from_file_path(&inside_file).unwrap().to_string();
    let secret_url = url::Url::from_file_path(&secret_file).unwrap().to_string();
    let traversal_url = format!("file://{}/../outside/secret.txt", root.display());

    let sandboxed = Identity::from_capabilities(Capabilities::sandboxed());
    let net_only = Identity::from_capabilities(Capabilities::sandboxed().network(true));
    let ws_only = Identity::from_capabilities(Capabilities::sandboxed().workspace_root(&root));
    let unrestricted = Identity::from_capabilities(Capabilities::all());

    assert!(matches!(
        fetch_string(&inside_url, &Initiator::user(), &sandboxed),
        Err(FetchError::CapabilityDenied("workspace"))
    ));
    assert!(matches!(
        fetch_string(&inside_url, &Initiator::user(), &net_only),
        Err(FetchError::CapabilityDenied("workspace"))
    ));
    assert_eq!(
        fetch_string(&inside_url, &Initiator::user(), &ws_only).unwrap(),
        "inside"
    );
    assert!(matches!(
        fetch_string(&secret_url, &Initiator::user(), &ws_only),
        Err(FetchError::CapabilityDenied("workspace"))
    ));
    assert!(matches!(
        fetch_string(&traversal_url, &Initiator::user(), &ws_only),
        Err(FetchError::CapabilityDenied("workspace"))
    ));
    #[cfg(unix)]
    {
        let escape_url = url::Url::from_file_path(&escape_link).unwrap().to_string();
        assert!(matches!(
            fetch_string(&escape_url, &Initiator::user(), &ws_only),
            Err(FetchError::CapabilityDenied("workspace"))
        ));
    }
    assert_eq!(
        fetch_string(&secret_url, &Initiator::user(), &unrestricted).unwrap(),
        "secret"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn redirect_to_file_scheme_is_blocked_by_policy() {
    let body = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\n\r\n";
    let (url, _hits, handle) = spawn_counting_server(body);
    let caps = Capabilities::all();
    let err = fetch_response_with_capabilities(
        &url,
        "GET",
        None,
        &[],
        None,
        CredentialsMode::Include,
        &caps,
    )
    .err()
    .expect("redirect to file:// must fail");
    assert!(
        matches!(err, FetchError::CapabilityDenied("workspace")),
        "{err:?}"
    );
    let _ = handle.join();
}

#[test]
fn v8_sync_and_async_fetch_obey_runtime_capabilities_and_do_not_fabricate_youtube_base() {
    let body = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let (url, hits, handle) = spawn_counting_server(body);

    let dom = Parser::new("<html><body></body></html>").parse_document();
    let mut rt = V8Runtime::with_capabilities(dom, None, Capabilities::sandboxed());

    // Relative URL on about:blank must not fabricate https://www.youtube.com/.
    let resolved = rt.eval_to_string("new Request('/api/test').url").unwrap();
    assert!(
        !resolved.contains("youtube.com"),
        "hardcoded youtube origin leaked: {resolved}"
    );

    // Sync XHR must fail without touching the server.
    let sync_status = rt
        .eval_to_string(&format!(
            "(function(){{ var x = new XMLHttpRequest(); x.open('GET', {url:?}, false); x.send(); return x.status; }})()"
        ))
        .unwrap();
    assert_eq!(sync_status, "0");

    // Async fetch() must reject without touching the server.
    rt.execute(&format!(
        "globalThis.fetchErr = ''; fetch({url:?}).then(() => {{ globalThis.fetchErr = 'ok'; }}, e => {{ globalThis.fetchErr = String(e); }});"
    ))
    .unwrap();
    for _ in 0..20 {
        rt.tick(Instant::now() + Duration::from_secs(1));
        let err = rt.eval_to_string("globalThis.fetchErr").unwrap();
        if !err.is_empty() {
            assert!(
                err.contains("capability denied"),
                "expected capability denied, got: {err}"
            );
            break;
        }
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "sandboxed V8 runtime must never contact network"
    );
    let _ = handle.join();
}
