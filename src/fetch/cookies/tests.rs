use std::fs;

use url::Url;

use super::storage::profile_cookie_file;
use super::{CookieJar, JAR, store_response_headers};

fn url(s: &str) -> Url {
    Url::parse(s).expect("test URL")
}

#[test]
fn stores_and_sends_cookies_by_domain_and_path() {
    let jar = CookieJar::new();
    jar.store(
        &url("https://www.youtube.com/results"),
        [
            "YSC=abc; Domain=.youtube.com; Path=/; Secure; HttpOnly",
            "PREF=f6=40; Path=/results",
            "EVIL=1; Domain=google.com",
        ],
    );

    assert_eq!(
        jar.header_for(&url("https://m.youtube.com/watch"))
            .as_deref(),
        Some("YSC=abc")
    );
    let results = jar
        .header_for(&url("https://www.youtube.com/results?q=1"))
        .unwrap_or_default();
    assert!(results.contains("YSC=abc") && results.contains("PREF=f6=40"));
    // Secure cookies stay off plain HTTP; foreign domains were rejected.
    assert_eq!(jar.header_for(&url("http://www.youtube.com/")), None);
    assert_eq!(jar.header_for(&url("https://www.google.com/")), None);
}

#[test]
fn later_cookies_replace_and_expired_ones_delete() {
    let jar = CookieJar::new();
    let page = url("https://example.com/");
    jar.store(&page, ["a=1", "b=2"]);
    jar.store(&page, ["a=3", "b=; Max-Age=0"]);
    assert_eq!(jar.header_for(&page).as_deref(), Some("a=3"));
}

#[test]
fn fresh_cookie_jar_starts_without_fixture_cookies() {
    let jar = CookieJar::new();
    for host in [
        "https://www.youtube.com/",
        "https://i.ytimg.com/vi/x.jpg",
        "https://accounts.google.com/",
        "https://example.com/",
    ] {
        assert_eq!(jar.header_for(&url(host)), None, "{host}");
    }
}

#[test]
fn consent_cookies_are_seeded_only_when_explicitly_requested() {
    let jar = CookieJar::with_consent_cookies();
    for host in [
        "https://www.youtube.com/",
        "https://i.ytimg.com/vi/x.jpg",
        "https://accounts.google.com/",
    ] {
        let header = jar.header_for(&url(host)).unwrap_or_default();
        assert!(
            header.contains("CONSENT=YES+1") && header.contains("SOCS=CAI"),
            "{host}: {header}"
        );
    }
    assert_eq!(jar.header_for(&url("https://example.com/")), None);
}

#[test]
fn script_cookies_hide_and_cannot_touch_http_only_ones() {
    let jar = CookieJar::new();
    let page = url("https://www.youtube.com/watch?v=1");
    jar.store(&page, ["YSC=server; HttpOnly", "PREF=a"]);

    jar.set_script_cookie(&page, "PREF=b; Path=/");
    jar.set_script_cookie(&page, "js=1; Max-Age=600");
    jar.set_script_cookie(&page, "YSC=script");
    jar.set_script_cookie(&page, "sneaky=1; HttpOnly");
    jar.set_script_cookie(&page, "=");

    let visible = jar.script_cookies(&page);
    let mut names: Vec<&str> = visible.split("; ").collect();
    names.sort_unstable();
    assert_eq!(names, ["PREF=b", "js=1"]);
    let sent = jar.header_for(&page).unwrap_or_default();
    assert!(
        sent.contains("YSC=server") && !sent.contains("sneaky"),
        "{sent}"
    );

    jar.set_script_cookie(&page, "js=; Max-Age=0");
    assert_eq!(jar.script_cookies(&page), "PREF=b");
    assert_eq!(jar.script_cookies(&url("about:blank")), "");
}

#[test]
fn persistent_cookies_survive_a_restart_and_session_ones_do_not() {
    let dir = std::env::temp_dir().join(format!("aurora-cookies-{}", std::process::id()));
    let path = dir.join("profile/cookies.json");
    let _ = fs::remove_dir_all(&dir);
    let page = url("https://www.youtube.com/");

    let first = CookieJar::new();
    first.persist_to(path.clone());
    first.store(
        &page,
        [
            "VISITOR=v1; Max-Age=3600; HttpOnly",
            "YSC=session",
            "PREF=f1; Max-Age=3600",
        ],
    );
    first.set_script_cookie(&page, "PREF=f2; Max-Age=3600");

    let second = CookieJar::new();
    second.persist_to(path.clone());
    let sent = second.header_for(&page).unwrap_or_default();
    for expected in ["VISITOR=v1", "PREF=f2"] {
        assert!(sent.contains(expected), "{expected} missing from {sent}");
    }
    assert!(!sent.contains("YSC"), "{sent}");
    assert!(!sent.contains("CONSENT"), "{sent}");
    assert!(!dir.join("profile/cookies.json.tmp").exists());

    fs::write(&path, "not json").expect("write");
    let third = CookieJar::new();
    third.persist_to(path);
    assert_eq!(third.header_for(&page), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn profile_file_uses_a_sanitized_did() {
    let path = profile_cookie_file("did:human:jo/../x").expect("HOME is set in tests");
    assert!(
        path.ends_with("aurora/profiles/did_human_jo____x/cookies.json"),
        "{}",
        path.display()
    );
}

#[test]
fn replayed_set_cookie_headers_reach_the_shared_jar() {
    store_response_headers(
        "https://replay.cookies.test/page",
        &[
            ("content-type".into(), "text/html".into()),
            ("Set-Cookie".into(), "VISITOR=v1; Path=/".into()),
        ],
    );
    assert_eq!(
        JAR.header_for(&url("https://replay.cookies.test/next"))
            .as_deref(),
        Some("VISITOR=v1")
    );
}

#[test]
fn a_site_cannot_set_cookies_for_a_whole_public_suffix() {
    let jar = CookieJar::new();
    let site = url("https://shop.example.co.uk/");
    jar.store(
        &site,
        [
            "all=1; Domain=co.uk",
            "dot=1; Domain=.CO.UK",
            "own=1; Domain=example.co.uk",
        ],
    );
    jar.set_script_cookie(&site, "script=1; Domain=co.uk");
    jar.store(&url("https://a.github.io/"), ["pages=1; Domain=github.io"]);

    assert_eq!(jar.header_for(&url("https://other.co.uk/")), None);
    assert_eq!(jar.header_for(&url("https://b.github.io/")), None);
    assert_eq!(jar.header_for(&site).as_deref(), Some("own=1"));

    // A host that is itself a public suffix may, but only for itself.
    jar.store(&url("https://github.io/"), ["self=1; Domain=github.io"]);
    assert_eq!(
        jar.header_for(&url("https://github.io/")).as_deref(),
        Some("self=1")
    );
    assert_eq!(jar.header_for(&url("https://b.github.io/")), None);
}
