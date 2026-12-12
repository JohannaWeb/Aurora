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
