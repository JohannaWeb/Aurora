//! End-to-end capability enforcement acceptance tests through the public
//! `Browser` -> `Page` -> headless renderer embedding contract.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use aurora::{Browser, Capabilities, Error};

fn spawn_test_server(
    response: &'static str,
    max_accepts: usize,
) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && hits_clone.load(Ordering::SeqCst) < max_accepts {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits_clone.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 4096];
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (format!("http://{addr}/style.css"), hits, handle)
}

#[test]
fn browser_defaults_to_sandboxed_and_retains_grants_on_page() {
    let default_browser = Browser::new();
    assert_eq!(default_browser.capabilities(), &Capabilities::sandboxed());
    assert!(matches!(
        default_browser.load_url("http://127.0.0.1:9/"),
        Err(Error::CapabilityDenied("network"))
    ));
    assert!(matches!(
        default_browser.load_url("file:///etc/hosts"),
        Err(Error::CapabilityDenied("workspace"))
    ));

    let page = default_browser.load_html("<h1>ok</h1>");
    assert_eq!(page.capabilities(), &Capabilities::sandboxed());
}

#[test]
fn sandboxed_page_render_makes_zero_network_requests_even_on_warm_cache() {
    let css = "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\nCache-Control: max-age=3600\r\nContent-Length: 23\r\n\r\nbody { color: #112233; }";
    let (css_url, hits, handle) = spawn_test_server(css, 4);
    let html = format!(
        "<!doctype html><html><head><link rel=\"stylesheet\" href=\"{css_url}\"></head><body><h1>hi</h1></body></html>"
    );

    // 1. Sandboxed browser renders HTML without touching the server.
    let sandboxed = Browser::builder()
        .capabilities(Capabilities::sandboxed())
        .build();
    let _ = sandboxed.load_html(&html).try_render_rgba(120, 80).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "sandboxed Page::try_render_rgba must make zero network requests"
    );

    // 2. Network-enabled browser warms Blitz's NET_CACHE for that URL.
    let net_browser = Browser::builder()
        .capabilities(Capabilities::sandboxed().network(true))
        .build();
    let _ = net_browser
        .load_html(&html)
        .try_render_rgba(120, 80)
        .unwrap();
    thread::sleep(Duration::from_millis(150));
    let warm_hits = hits.load(Ordering::SeqCst);
    assert!(
        warm_hits >= 1,
        "network-enabled browser should fetch stylesheet"
    );

    // 3. Sandboxed browser still makes zero requests and must not read warm cache.
    let _ = sandboxed.load_html(&html).try_render_rgba(120, 80).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(hits.load(Ordering::SeqCst), warm_hits);

    let _ = handle.join();
}

#[test]
fn workspace_policy_allows_files_inside_root_and_denies_escapes() {
    let base = std::env::temp_dir().join(format!("aurora-api-ws-{}", std::process::id()));
    let root = base.join("ws");
    let outside = base.join("outside");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let inside = root.join("page.html");
    let external = outside.join("secret.html");
    std::fs::write(&inside, "<h1>allowed</h1>").unwrap();
    std::fs::write(&external, "<h1>secret</h1>").unwrap();

    let inside_url = format!("file://{}", inside.display());
    let external_url = format!("file://{}", external.display());

    let ws_browser = Browser::builder()
        .capabilities(Capabilities::sandboxed().workspace_root(&root))
        .build();

    let ok_page = ws_browser
        .load_url(&inside_url)
        .expect("inside root allowed");
    let png = ok_page.render_png(120, 80).expect("render png");
    assert!(!png.is_empty());

    assert!(matches!(
        ws_browser.load_url(&external_url),
        Err(Error::CapabilityDenied("workspace"))
    ));
    assert!(matches!(
        ws_browser.load_url("http://127.0.0.1:9/"),
        Err(Error::CapabilityDenied("network"))
    ));

    let _ = std::fs::remove_dir_all(&base);
}
