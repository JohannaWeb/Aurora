use reqwest::Method;
use url::Url;

use super::initiator::{Mode, RedirectMode};
use super::origin_policy::FetchDestination;
use super::{FetchDestination as Destination, Initiator};

const WATCH: &str = "https://www.youtube.com/watch?v=1#frag";

/// `fetch()` on `page`.
fn script(page: &str) -> Initiator {
    Initiator::script(Some(page), Mode::Cors, RedirectMode::Follow)
}

/// The headers `initiator` sends to `target`, as `name: value` lines.
fn sent(initiator: &Initiator, target: &str, method: Method) -> String {
    let target = Url::parse(target).expect("target");
    let site = initiator.site(&target);
    let headers = initiator.headers(&target, &method, site);
    let lines: Vec<_> = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    lines.join("\n")
}

#[test]
fn script_requests_name_their_page_and_origin() {
    let page = script(WATCH);
    assert_eq!(
        sent(&page, "https://www.youtube.com/api", Method::GET),
        "referer: https://www.youtube.com/watch?v=1\nsec-fetch-dest: empty\n\
         sec-fetch-mode: cors\nsec-fetch-site: same-origin"
    );
    assert_eq!(
        sent(&page, "https://www.youtube.com/api", Method::POST),
        "origin: https://www.youtube.com\nreferer: https://www.youtube.com/watch?v=1\n\
         sec-fetch-dest: empty\nsec-fetch-mode: cors\nsec-fetch-site: same-origin"
    );
    assert_eq!(
        sent(
            &page,
            "https://rr1.googlevideo.com/videoplayback",
            Method::GET
        ),
        "origin: https://www.youtube.com\nreferer: https://www.youtube.com/\n\
         sec-fetch-dest: empty\nsec-fetch-mode: cors\nsec-fetch-site: cross-site"
    );
    // A downgrade drops Referer, and an insecure URL gets no metadata.
    assert_eq!(
        sent(&page, "http://example.com/ingest", Method::POST),
        "origin: https://www.youtube.com"
    );
    // A page without an origin says so, and nothing about its address.
    for page in ["about:blank", "data:text/html,x", "file:///home/me/a.html"] {
        for method in [Method::GET, Method::POST] {
            assert_eq!(
                sent(&script(page), "https://a.com/", method),
                "origin: null\nsec-fetch-dest: empty\nsec-fetch-mode: cors\n\
                 sec-fetch-site: cross-site"
            );
        }
    }
    let login = script("https://me:secret@a.com/page");
    assert!(
        sent(&login, "https://a.com/", Method::GET).starts_with("referer: https://a.com/page\n")
    );
}

#[test]
fn resources_navigations_and_frames_say_what_they_are_for() {
    // Images, styles and scripts are not CORS requests: no Origin.
    for (destination, name) in [
        (Destination::Image, "image"),
        (Destination::Style, "style"),
        (Destination::Script, "script"),
        (Destination::Video, "video"),
    ] {
        assert_eq!(
            sent(
                &Initiator::resource(Some(WATCH), destination),
                "https://i.ytimg.com/vi/1.jpg",
                Method::GET
            ),
            format!(
                "referer: https://www.youtube.com/\nsec-fetch-dest: {name}\n\
                 sec-fetch-mode: no-cors\nsec-fetch-site: cross-site"
            )
        );
    }
    assert_eq!(
        sent(
            &Initiator::resource(Some(WATCH), Destination::Font),
            "https://fonts.gstatic.com/a.woff2",
            Method::GET
        ),
        "origin: https://www.youtube.com\nreferer: https://www.youtube.com/\n\
         sec-fetch-dest: font\nsec-fetch-mode: cors\nsec-fetch-site: cross-site"
    );
    assert_eq!(
        sent(&Initiator::user(), "https://www.youtube.com/", Method::GET),
        "sec-fetch-dest: document\nsec-fetch-mode: navigate\nsec-fetch-site: none\n\
         sec-fetch-user: ?1"
    );
    assert_eq!(
        sent(
            &Initiator::frame(WATCH),
            "https://accounts.youtube.com/",
            Method::GET
        ),
        "referer: https://www.youtube.com/\nsec-fetch-dest: iframe\n\
         sec-fetch-mode: navigate\nsec-fetch-site: same-site"
    );
}

#[test]
fn sites_are_told_apart_by_the_public_suffix_list() {
    use super::initiator::Relation;
    let site = |page: &str, target: &str| {
        Initiator::resource(Some(page), FetchDestination::Image)
            .site(&Url::parse(target).expect("target"))
    };
    assert_eq!(
        site("https://a.com/", "https://a.com/x"),
        Relation::SameOrigin
    );
    assert_eq!(
        site("https://a.com/", "https://a.com:8443/"),
        Relation::SameSite
    );
    assert_eq!(
        site("https://x.a.com/", "https://y.a.com/"),
        Relation::SameSite
    );
    assert_eq!(
        site("https://a.co.uk/", "https://b.co.uk/"),
        Relation::CrossSite
    );
    assert_eq!(
        site("https://a.github.io/", "https://b.github.io/"),
        Relation::CrossSite
    );
    assert_eq!(site("http://a.com/", "https://a.com/"), Relation::CrossSite);
    assert_eq!(
        site("http://127.0.0.1:1/", "http://127.0.0.1:2/"),
        Relation::SameSite
    );
    assert_eq!(
        site("http://127.0.0.1/", "http://127.0.0.2/"),
        Relation::CrossSite
    );
}
