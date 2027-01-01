use std::io::Cursor;
use std::sync::Arc;

use url::Url;

use super::broker::{
    BrokerRequest, BrokerResponse, BrokerService, MAX_IPC_FRAME_BYTES, read_request_frame,
    write_request_frame,
};
use super::cache::CacheLookup;
use super::http::HttpResponse;
use super::origin_policy::{
    ContentSecurityPolicy, FetchDestination, OriginPolicyError, check_cors_response,
    check_mixed_content, filter_cors_response_headers, redact_sensitive_header,
};
use super::profile::ProfileContext;
use super::requester::Requester;
use crate::identity::Capabilities;

#[test]
fn profiles_isolate_cookies_http_cache_and_storage_with_empty_defaults() {
    let profile_a = ProfileContext::new("did:aurora:alice");
    let profile_b = ProfileContext::new("did:aurora:bob");
    let private = ProfileContext::ephemeral();

    assert_eq!(profile_a.did(), "did:aurora:alice");
    assert_eq!(profile_b.did(), "did:aurora:bob");
    assert_eq!(private.did(), "did:aurora:ephemeral");

    let url = Url::parse("https://example.test/app").unwrap();

    // Fresh profiles have zero fixture/consent cookies.
    assert!(profile_a.cookies().header_for(&url).is_none());
    assert!(profile_b.cookies().header_for(&url).is_none());
    assert!(private.cookies().header_for(&url).is_none());

    // Cookies stored in profile A never leak to profile B or ephemeral sessions.
    profile_a.cookies().store_response_headers(
        url.as_str(),
        &[("set-cookie".to_string(), "sid=alice123; Path=/".to_string())],
    );
    assert_eq!(
        profile_a.cookies().header_for(&url).as_deref(),
        Some("sid=alice123")
    );
    assert!(profile_b.cookies().header_for(&url).is_none());
    assert!(private.cookies().header_for(&url).is_none());

    // HTTP cache entries stored in profile A never leak to profile B.
    let resp = HttpResponse {
        status: 200,
        status_text: "OK".to_string(),
        headers: vec![("cache-control".to_string(), "max-age=60".to_string())],
        final_url: None,
        body: Arc::from(b"alice-secret".as_slice()),
    };
    profile_a.cache_store("GET", url.as_str(), &[], &resp);
    assert!(matches!(
        profile_a.cache_lookup("GET", url.as_str(), &[]),
        CacheLookup::Fresh(_)
    ));
    assert!(matches!(
        profile_b.cache_lookup("GET", url.as_str(), &[]),
        CacheLookup::Miss
    ));

    #[cfg(feature = "v8")]
    {
        profile_a
            .storage()
            .set_item_pub("https://example.test", "k".into(), "alice".into())
            .unwrap();
        assert_eq!(
            profile_a
                .storage()
                .get_item_pub("https://example.test", "k")
                .as_deref(),
            Some("alice")
        );
        assert_eq!(
            profile_b
                .storage()
                .get_item_pub("https://example.test", "k"),
            None
        );
    }
}

#[test]
fn cors_check_and_header_filtering_enforce_origin_and_credentials_rules() {
    let initiator = Requester::page(Some("https://app.example/page"));
    let same = Url::parse("https://app.example/api").unwrap();
    let cross = Url::parse("https://api.other.example/data").unwrap();

    // Same-origin always passes without ACAO.
    assert!(check_cors_response(&initiator, &same, true, &[]).is_ok());

    // Cross-origin without ACAO is blocked.
    assert!(matches!(
        check_cors_response(&initiator, &cross, false, &[]),
        Err(OriginPolicyError::Cors(_))
    ));

    // Wildcard passes without credentials, fails with credentials.
    let wildcard = vec![("access-control-allow-origin".to_string(), "*".to_string())];
    assert!(check_cors_response(&initiator, &cross, false, &wildcard).is_ok());
    assert!(matches!(
        check_cors_response(&initiator, &cross, true, &wildcard),
        Err(OriginPolicyError::Cors(_))
    ));

    // Explicit origin + ACAC: true passes with credentials.
    let cred_headers = vec![
        (
            "access-control-allow-origin".to_string(),
            "https://app.example".to_string(),
        ),
        (
            "access-control-allow-credentials".to_string(),
            "true".to_string(),
        ),
        ("content-type".to_string(), "application/json".to_string()),
        ("x-secret".to_string(), "hidden".to_string()),
        ("x-public".to_string(), "visible".to_string()),
        (
            "access-control-expose-headers".to_string(),
            "X-Public".to_string(),
        ),
        ("set-cookie".to_string(), "a=1".to_string()),
    ];
    assert!(check_cors_response(&initiator, &cross, true, &cred_headers).is_ok());

    let filtered = filter_cors_response_headers(&initiator, &cross, true, &cred_headers);
    let names: Vec<&str> = filtered.iter().map(|(k, _)| k.as_str()).collect();
    assert!(names.contains(&"content-type"));
    assert!(names.contains(&"x-public"));
    assert!(!names.contains(&"x-secret"));
    assert!(!names.contains(&"set-cookie"));
}

#[test]
fn only_a_page_with_a_web_origin_has_a_site_of_its_own() {
    let url = |text: &str| Url::parse(text).unwrap();
    let addresses = [
        None,
        Some(""),
        Some("not a url"),
        Some("about:blank"),
        Some("about:srcdoc"),
        Some("data:text/html,<p>"),
        Some("DATA:text/html,<p>"),
        Some("file:///home/me/page.html"),
        Some("blob:https://a.example/1"),
        Some("javascript:1"),
        Some("ftp://a.example/"),
    ];
    let mut strangers: Vec<_> = addresses.into_iter().map(Requester::page).collect();
    // Nothing shows a script what the user asked for. If something did, it
    // wouldn't get more than a stranger.
    strangers.push(Requester::User);
    let secret = [("x-secret".to_string(), "1".to_string())];
    for page in strangers {
        for target in ["https://a.example/", "file:///home/me/page.html", "data:,x"] {
            let target = url(target);
            assert!(!page.is_same_origin(&target), "{page:?} {target}");
            assert!(check_cors_response(&page, &target, false, &[]).is_err());
            assert!(filter_cors_response_headers(&page, &target, false, &secret).is_empty());
        }
        assert_eq!(page.serialized_origin(), "null");
    }
    let page = Requester::page(Some("https://a.example/page"));
    assert!(page.is_same_origin(&url("https://a.example/")));
    for other in [
        "http://a.example/",
        "https://a.example:8443/",
        "https://b.a.example/",
    ] {
        assert!(!page.is_same_origin(&url(other)), "{other}");
    }
}

#[test]
fn mixed_content_csp_and_sensitive_header_redaction() {
    let https_page = Requester::page(Some("https://secure.example/"));
    let https_doc = Url::parse("https://secure.example/").unwrap();
    let http_remote = Url::parse("http://insecure.example/a.js").unwrap();
    let http_loopback = Url::parse("http://127.0.0.1:8080/a.js").unwrap();

    assert!(matches!(
        check_mixed_content(&https_page, &http_remote, FetchDestination::Script),
        Err(OriginPolicyError::MixedContent(_))
    ));
    assert!(check_mixed_content(&https_page, &http_loopback, FetchDestination::Script).is_ok());

    let csp = ContentSecurityPolicy::parse(
        "default-src 'self'; script-src https://cdn.example.com; connect-src 'none'",
    );
    let self_img = Url::parse("https://secure.example/logo.png").unwrap();
    let cdn_js = Url::parse("https://cdn.example.com/app.js").unwrap();
    let evil_js = Url::parse("https://evil.example/x.js").unwrap();

    assert!(
        csp.check(FetchDestination::Image, &self_img, &https_doc)
            .is_ok()
    );
    assert!(
        csp.check(FetchDestination::Style, &self_img, &https_doc)
            .is_ok()
    );
    assert!(
        csp.check(FetchDestination::Document, &self_img, &https_doc)
            .is_ok()
    );
    assert!(
        csp.check(FetchDestination::Script, &cdn_js, &https_doc)
            .is_ok()
    );
    assert!(matches!(
        csp.check(FetchDestination::Script, &evil_js, &https_doc),
        Err(OriginPolicyError::Csp(_))
    ));
    assert!(matches!(
        csp.check(FetchDestination::Connect, &self_img, &https_doc),
        Err(OriginPolicyError::Csp(_))
    ));

    assert_eq!(
        redact_sensitive_header("Authorization", "Bearer tok"),
        "<redacted>"
    );
    assert_eq!(redact_sensitive_header("Cookie", "sid=1"), "<redacted>");
    assert_eq!(
        redact_sensitive_header("Content-Type", "text/html"),
        "text/html"
    );
}

#[test]
fn broker_enforces_frame_limits_capabilities_profile_storage_and_child_recovery() {
    // 1. Frame round-trip and hard size ceiling before allocation.
    let mut wire = Vec::new();
    let ping = BrokerRequest::Ping;
    write_request_frame(&mut wire, &ping, MAX_IPC_FRAME_BYTES).unwrap();
    let decoded = read_request_frame(&mut Cursor::new(&wire), MAX_IPC_FRAME_BYTES).unwrap();
    assert_eq!(decoded, ping);

    let huge_len = ((MAX_IPC_FRAME_BYTES as u32) + 1).to_be_bytes();
    let err = read_request_frame(&mut Cursor::new(&huge_len), MAX_IPC_FRAME_BYTES)
        .expect_err("oversized IPC header must fail before allocation");
    assert!(err.to_string().contains("exceeds"));

    // 2. Sandboxed broker denies network fetches and isolates profile storage.
    let mut broker = BrokerService::new(ProfileContext::ephemeral(), Capabilities::sandboxed());
    let denied = broker.handle(BrokerRequest::Fetch {
        request_id: 7,
        url: "https://example.test/secret".to_string(),
        method: "GET".to_string(),
        headers: Vec::new(),
        body: Vec::new(),
        document_url: None,
    });
    assert!(matches!(
        denied,
        BrokerResponse::FetchDenied { request_id: 7, .. }
    ));

    #[cfg(feature = "v8")]
    {
        assert_eq!(
            broker.handle(BrokerRequest::StorageSet {
                origin: "https://a.test".to_string(),
                key: "k".to_string(),
                value: "v".to_string(),
            }),
            BrokerResponse::StorageValue { value: None }
        );
        assert_eq!(
            broker.handle(BrokerRequest::StorageGet {
                origin: "https://a.test".to_string(),
                key: "k".to_string(),
            }),
            BrokerResponse::StorageValue {
                value: Some("v".to_string())
            }
        );
    }

    // 3. Unexpected child exit marks child dead and supports clean respawn.
    assert!(broker.is_child_alive());
    assert_eq!(
        broker.handle_child_exit(Some(11)),
        BrokerResponse::ChildExited { code: Some(11) }
    );
    assert!(!broker.is_child_alive());
    broker.respawn_child();
    assert!(broker.is_child_alive());
    assert_eq!(broker.handle(BrokerRequest::Ping), BrokerResponse::Pong);
}
