use reqwest::Method;
use reqwest::header::HeaderName;

use super::headers::{browser_origin_and_referer, is_forbidden_request_header};

#[test]
fn browser_origin_and_referer_follows_strict_origin_when_cross_origin() {
    let (origin, referer) = browser_origin_and_referer(
        "https://www.youtube.com/api/stats/atr",
        &Method::POST,
        Some("https://www.youtube.com/watch?v=9Y8OA70vmeY#frag"),
    );
    assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
    assert_eq!(
        referer.unwrap().to_str().unwrap(),
        "https://www.youtube.com/watch?v=9Y8OA70vmeY"
    );

    let (origin, referer) = browser_origin_and_referer(
        "https://rr1.googlevideo.com/videoplayback",
        &Method::POST,
        Some("https://www.youtube.com/watch?v=9Y8OA70vmeY"),
    );
    assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
    assert_eq!(
        referer.unwrap().to_str().unwrap(),
        "https://www.youtube.com/"
    );

    // HTTPS -> HTTP downgrade strips Referer but keeps Origin on cross-origin POST.
    let (origin, referer) = browser_origin_and_referer(
        "http://example.com/ingest",
        &Method::POST,
        Some("https://www.youtube.com/watch?v=1"),
    );
    assert_eq!(origin.unwrap().to_str().unwrap(), "https://www.youtube.com");
    assert!(referer.is_none());

    // Same-origin GET sends Referer without Origin.
    let (origin, referer) = browser_origin_and_referer(
        "https://www.youtube.com/ptracking",
        &Method::GET,
        Some("https://www.youtube.com/watch?v=1"),
    );
    assert!(origin.is_none());
    assert_eq!(
        referer.unwrap().to_str().unwrap(),
        "https://www.youtube.com/watch?v=1"
    );

    // Non-HTTP documents emit neither.
    let (origin, referer) = browser_origin_and_referer(
        "https://www.youtube.com/api",
        &Method::POST,
        Some("about:blank"),
    );
    assert!(origin.is_none());
    assert!(referer.is_none());
}

#[test]
fn script_request_headers_respect_the_browser_security_boundary()
-> Result<(), reqwest::header::InvalidHeaderName> {
    for allowed in [
        "content-type",
        "x-youtube-client-name",
        "x-youtube-client-version",
        "x-goog-visitor-id",
        "authorization",
    ] {
        let name = HeaderName::from_bytes(allowed.as_bytes())?;
        assert!(!is_forbidden_request_header(&name), "{allowed}");
    }
    for forbidden in [
        "host",
        "content-length",
        "cookie",
        "origin",
        "referer",
        "sec-fetch-site",
        "user-agent",
    ] {
        let name = HeaderName::from_bytes(forbidden.as_bytes())?;
        assert!(is_forbidden_request_header(&name), "{forbidden}");
    }
    Ok(())
}

#[test]
fn streaming_backpressure_caps_queued_bytes_and_allows_concurrent_transfer() {
    use super::buffered::fetch_bytes_capped_with_capabilities;
    use super::stream::start_streaming_request_with_budget;
    use super::{PollHead, StreamChunk};
    use crate::identity::Capabilities;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("addr").port();
    let payload_len = 512 * 1024;

    let server = std::thread::spawn(move || {
        let mut workers = Vec::new();
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            workers.push(std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut req_line = String::new();
                let _ = reader.read_line(&mut req_line);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                if req_line.contains("/slow") {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {payload_len}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n"
                    );
                    if stream.write_all(header.as_bytes()).is_err() {
                        return;
                    }
                    let chunk = vec![b'x'; 16 * 1024];
                    for _ in 0..(payload_len / chunk.len()) {
                        if stream.write_all(&chunk).is_err() {
                            return;
                        }
                    }
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\ncache-control: no-store\r\nconnection: close\r\n\r\nfast",
                    );
                }
            }));
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let caps = Capabilities::all();
    let slow_url = format!("http://127.0.0.1:{port}/slow");
    let fast_url = format!("http://127.0.0.1:{port}/fast");
    let budget = 64 * 1024;
    let mut slow = start_streaming_request_with_budget(
        slow_url,
        "GET".to_string(),
        None,
        Vec::new(),
        None,
        super::CredentialsMode::Include,
        caps.clone(),
        budget,
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match slow.try_poll_head() {
            Some(PollHead::Streaming(head)) => {
                assert_eq!(head.status, 200);
                break;
            }
            Some(PollHead::Complete(other)) => {
                panic!("expected streaming head, got complete: {}", other.is_ok())
            }
            None => {
                assert!(Instant::now() < deadline, "timed out waiting for slow head");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    // Stall consumer on `/slow` while letting producer fill up to its byte budget.
    std::thread::sleep(Duration::from_millis(60));
    assert!(
        slow.buffered_bytes() <= budget,
        "queued bytes {} exceeded backpressure budget {budget}",
        slow.buffered_bytes()
    );

    // Concurrent transfer on the same single Tokio network thread must still finish immediately.
    let fast = fetch_bytes_capped_with_capabilities(&fast_url, &caps, 1024).expect("fast fetch");
    assert_eq!(fast, b"fast");

    // Draining a chunk releases permits so streaming progresses; then drop cancels cleanly.
    let mut read_any = false;
    let read_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < read_deadline {
        if let Some(StreamChunk::Bytes(chunk)) = slow.try_read_chunk() {
            assert!(!chunk.is_empty());
            read_any = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(read_any, "expected at least one chunk from stalled stream");
    drop(slow);
    server.join().expect("server exits cleanly after abort");
}

#[test]
fn buffered_fetch_aborts_when_response_exceeds_byte_cap() {
    use super::buffered::fetch_bytes_capped_with_capabilities;
    use crate::identity::Capabilities;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let body = vec![b'A'; 4096];
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncache-control: no-store\r\nconnection: close\r\n\r\n1000\r\n",
            );
            let _ = stream.write_all(&body);
            let _ = stream.write_all(b"\r\n0\r\n\r\n");
        }
    });

    let url = format!("http://127.0.0.1:{port}/too-big");
    let err = fetch_bytes_capped_with_capabilities(&url, &Capabilities::all(), 1024)
        .expect_err("oversized chunked body must fail");
    assert!(
        err.to_string().contains("exceeds 1024-byte limit"),
        "unexpected error: {err}"
    );
    let _ = server.join();
}

#[test]
fn requests_send_accept_language_matching_navigator_languages() {
    use super::headers::build_request;
    let header = |headers: &[(String, String)]| {
        let request = build_request("https://example.com/", "GET", None, headers, None, false)
            .build()
            .expect("request");
        request
            .headers()
            .get_all(reqwest::header::ACCEPT_LANGUAGE)
            .iter()
            .map(|value| value.to_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(super::LANGUAGES, ["en-US", "en"]);
    assert_eq!(header(&[]), ["en-US,en;q=0.9"]);
    let page = [("Accept-Language".to_string(), "fr".to_string())];
    assert_eq!(header(&page), ["fr"]);
}

#[test]
fn requests_accept_anything_unless_the_caller_says_otherwise() {
    use super::headers::build_request;
    let accept = |headers: &[(String, String)]| {
        let request = build_request("https://example.com/", "GET", None, headers, None, false)
            .build()
            .expect("request");
        request
            .headers()
            .get_all(reqwest::header::ACCEPT)
            .iter()
            .map(|value| value.to_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(accept(&[]), ["*/*"]);
    let navigation = [(
        "Accept".to_string(),
        super::buffered::DOCUMENT_ACCEPT.to_string(),
    )];
    assert_eq!(
        accept(&navigation),
        ["text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"]
    );
    let page = [("accept".to_string(), "application/json".to_string())];
    assert_eq!(accept(&page), ["application/json"]);
}
