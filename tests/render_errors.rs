use aurora::{Browser, Capabilities, Error};
use std::error::Error as _;

#[test]
fn try_render_rgba_rejects_zero_and_oversized_dimensions() {
    let page = Browser::new().load_html("<p>hello</p>");

    assert!(matches!(
        page.try_render_rgba(0, 100),
        Err(Error::InvalidDimensions {
            width: 0,
            height: 100
        })
    ));
    assert!(matches!(
        page.try_render_rgba(100, 0),
        Err(Error::InvalidDimensions {
            width: 100,
            height: 0
        })
    ));
    assert!(matches!(
        page.try_render_rgba(20_000, 20_000),
        Err(Error::AllocationBudgetExceeded { .. })
    ));
}

#[test]
fn try_render_rgba_surfaces_missing_file_load_error_with_source() {
    let dir = std::env::temp_dir();
    let missing = dir.join("aurora-nonexistent-page-987654321.html");
    let _ = std::fs::remove_file(&missing);
    let url = url::Url::from_file_path(&missing).unwrap();

    let browser = Browser::builder()
        .capabilities(Capabilities::sandboxed().workspace_root(dir))
        .build();
    let page = browser.load_url(url.as_str()).expect("path is inside root");

    let err = page
        .try_render_rgba(200, 100)
        .expect_err("missing file must fail instead of returning a blank image");
    assert!(
        matches!(err, Error::Load { .. }),
        "unexpected error: {err:?}"
    );
    assert!(
        err.source().is_some(),
        "Load error must preserve Error::source"
    );
}

#[test]
fn render_to_file_propagates_unwritable_output_error_with_source() {
    let page = Browser::new().load_html("<h1>ok</h1>");
    let unwritable = std::path::Path::new("/nonexistent-aurora-dir-xyz/out.png");

    let err = page
        .render_to_file(100, 80, unwritable)
        .expect_err("saving to unwritable path must fail");
    assert!(matches!(err, Error::Io { .. }), "unexpected error: {err:?}");
    assert!(
        err.source().is_some(),
        "Io error must preserve Error::source"
    );
}

#[test]
fn try_render_rgba_and_render_png_succeed_on_valid_html() {
    let page = Browser::new().load_html("<!doctype html><body><p>visible</p></body>");
    let img = page
        .try_render_rgba(160, 90)
        .expect("valid HTML should render");
    assert_eq!(img.dimensions(), (160, 90));

    let png = page.render_png(160, 90).expect("PNG encode should succeed");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
}
