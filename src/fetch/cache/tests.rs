use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> HttpResponse {
    HttpResponse {
        status,
        status_text: if status == 200 {
            "OK".to_string()
        } else if status == 304 {
            "Not Modified".to_string()
        } else {
            String::new()
        },
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        final_url: None,
        body: Arc::from(body),
    }
}

#[test]
fn max_age_age_no_store_and_invalidation() {
    let mut cache = HttpCache::default();
    let t0 = Instant::now();
    let url = "https://example.test/asset.js";

    // `no-store` is never cached.
    cache.store(
        "GET",
        url,
        &[],
        &response(200, &[("cache-control", "no-store, max-age=60")], b"secret"),
        t0,
    );
    assert!(matches!(
        cache.lookup("GET", url, &[], t0),
        CacheLookup::Miss
    ));

    // `max-age=60` with `age=20` stays fresh for 40s.
    cache.store(
        "GET",
        url,
        &[],
        &response(
            200,
            &[
                ("cache-control", "public, max-age=60"),
                ("age", "20"),
                ("etag", "\"v1\""),
            ],
            b"body-v1",
        ),
        t0,
    );
    match cache.lookup("GET", url, &[], t0 + Duration::from_secs(39)) {
        CacheLookup::Fresh(r) => assert_eq!(r.body.as_ref(), b"body-v1"),
        _ => panic!("expected fresh hit"),
    }
    match cache.lookup("GET", url, &[], t0 + Duration::from_secs(41)) {
        CacheLookup::Stale(reval) => {
            assert_eq!(reval.entry.body.as_ref(), b"body-v1");
            assert_eq!(
                reval.validators,
                vec![("if-none-match".to_string(), "\"v1\"".to_string())]
            );
        }
        _ => panic!("expected stale entry with ETag validator"),
    }

    // Unsafe POST invalidates the cached GET.
    assert!(matches!(
        cache.lookup("POST", url, &[], t0 + Duration::from_secs(10)),
        CacheLookup::Miss
    ));
    assert!(matches!(
        cache.lookup("GET", url, &[], t0 + Duration::from_secs(10)),
        CacheLookup::Miss
    ));
}

#[test]
fn vary_and_304_header_merge() {
    let mut cache = HttpCache::default();
    let t0 = Instant::now();
    let url = "https://example.test/api";
    let req_a = vec![("x-client".to_string(), "1".to_string())];
    let req_b = vec![("x-client".to_string(), "2".to_string())];

    cache.store(
        "GET",
        url,
        &req_a,
        &response(
            200,
            &[
                ("cache-control", "no-cache"),
                ("vary", "Accept-Encoding, X-Client"),
                ("etag", "\"abc\""),
                ("last-modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
                ("x-keep", "yes"),
            ],
            b"payload",
        ),
        t0,
    );

    // Mismatched Vary header misses; matching Vary forces revalidation (`no-cache`).
    assert!(matches!(
        cache.lookup("GET", url, &req_b, t0),
        CacheLookup::Miss
    ));
    let reval = match cache.lookup("GET", url, &req_a, t0) {
        CacheLookup::Stale(reval) => reval,
        _ => panic!("expected stale entry for no-cache"),
    };
    assert_eq!(reval.validators.len(), 2);

    // 304 updates Cache-Control to fresh max-age=120 while keeping cached body and x-keep.
    let refreshed = cache.apply_not_modified(
        url,
        &req_a,
        reval.entry,
        &response(
            304,
            &[("cache-control", "max-age=120"), ("etag", "\"abc\"")],
            b"",
        ),
        t0 + Duration::from_secs(5),
    );
    assert_eq!(refreshed.status, 200);
    assert_eq!(refreshed.body.as_ref(), b"payload");
    assert_eq!(first_header(&refreshed.headers, "x-keep"), Some("yes"));
    assert!(matches!(
        cache.lookup("GET", url, &req_a, t0 + Duration::from_secs(60)),
        CacheLookup::Fresh(_)
    ));

    // `Vary: *` is never stored.
    let star_url = "https://example.test/star";
    cache.store(
        "GET",
        star_url,
        &[],
        &response(200, &[("cache-control", "max-age=60"), ("vary", "*")], b"x"),
        t0,
    );
    assert!(matches!(
        cache.lookup("GET", star_url, &[], t0),
        CacheLookup::Miss
    ));
}

#[test]
fn fetch_revalidates_with_if_none_match_and_serves_fresh_hit() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let hits = Arc::new(AtomicUsize::new(0));
    let server_hits = hits.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut if_none_match = None;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, val)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("if-none-match")
                {
                    if_none_match = Some(val.trim().to_string());
                }
            }
            let n = server_hits.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                assert_eq!(if_none_match, None);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncache-control: max-age=0\r\netag: \"v1\"\r\ncontent-length: 10\r\nconnection: close\r\n\r\npayload-v1"
                )
                .expect("write 200");
            } else {
                assert_eq!(if_none_match.as_deref(), Some("\"v1\""));
                write!(
                    stream,
                    "HTTP/1.1 304 Not Modified\r\ncache-control: max-age=60\r\netag: \"v1\"\r\nconnection: close\r\n\r\n"
                )
                .expect("write 304");
            }
        }
    });

    let url = format!("http://127.0.0.1:{port}/reval");
    let r1 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
        .expect("first fetch");
    assert_eq!(r1.status, 200);
    assert_eq!(r1.body.as_ref(), b"payload-v1");

    // Second request revalidates with If-None-Match and receives 304 -> cached 200 body.
    let r2 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
        .expect("revalidated fetch");
    assert_eq!(r2.status, 200);
    assert_eq!(r2.body.as_ref(), b"payload-v1");

    // Third request is served directly from cache (no third network hit).
    let r3 = super::super::http::fetch_response_with_method(&url, "GET", None, &[])
        .expect("cached fetch");
    assert_eq!(r3.status, 200);
    assert_eq!(r3.body.as_ref(), b"payload-v1");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}
