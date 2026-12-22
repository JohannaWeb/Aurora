use super::authorize_url;
use super::fetch_string;
use super::resolve_relative_url;
use super::{FetchError, Initiator};
use crate::identity::{Capabilities, Identity, IdentityKind};

#[test]
fn authorizes_http_and_https_urls_and_rejects_unsupported_schemes() {
    let all = Capabilities::all();
    assert!(authorize_url("http://example.com:8080/cats?name=loaf", &all).is_ok());
    assert!(authorize_url("https://example.com/cats", &all).is_ok());
    match authorize_url("ftp://example.com", &all) {
        Err(FetchError::UnsupportedScheme(scheme)) => assert_eq!(scheme, "ftp"),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn resolves_redirect_targets() {
    let base = "https://example.com/cats/start";

    assert_eq!(
        resolve_relative_url(base, "/photos").unwrap(),
        "https://example.com/photos"
    );
    assert_eq!(
        resolve_relative_url(base, "loaf").unwrap(),
        "https://example.com/cats/loaf"
    );
    assert_eq!(
        resolve_relative_url(base, "//cdn.example.com/cat.jpg").unwrap(),
        "https://cdn.example.com/cat.jpg"
    );
    assert_eq!(
        resolve_relative_url(base, "http://other.test/zoom").unwrap(),
        "http://other.test/zoom"
    );
    assert_eq!(
        resolve_relative_url(base, "data:text/plain;base64,Y2F0cw==").unwrap(),
        "data:text/plain;base64,Y2F0cw=="
    );
}

#[test]
fn resolves_relative_file_paths() {
    let base = "file:///tmp/aurora/fixtures/google-homepage/index.html";

    assert_eq!(
        resolve_relative_url(base, "styles.css").unwrap(),
        "file:///tmp/aurora/fixtures/google-homepage/styles.css"
    );
}

#[test]
fn fetches_data_url_strings_without_network() {
    let identity = Identity::new(
        "did:test:fetch",
        "Fetch Test",
        IdentityKind::Human,
        Capabilities::sandboxed(),
    );

    assert_eq!(
        fetch_string(
            "data:text/plain;base64,Y2F0cw==",
            &Initiator::user(),
            &identity
        )
        .unwrap(),
        "cats"
    );
    assert_eq!(
        fetch_string(
            "data:text/plain,hello%20aurora",
            &Initiator::user(),
            &identity
        )
        .unwrap(),
        "hello aurora"
    );
}
