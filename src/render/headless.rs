//! Headless rendering pipeline using Blitz.
//! Used by embedding callers and visual regression tests — no GPU or display required.

use crate::api::{Error, validate_render_dimensions};
use crate::blitz_document::{BlitzDocument, PaintResult};
use crate::html::Parser;
use crate::identity::{Capabilities, Identity};
use anyrender::ImageRenderer;
use anyrender_vello::VelloImageRenderer;
use image::RgbaImage;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

/// Fetch a URL and render it to an RGBA image under an explicit capability
/// policy, returning load, policy, dimension, or paint errors to the caller.
pub fn try_render_url_to_image_with_capabilities(
    url: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> Result<RgbaImage, Error> {
    let expected_bytes = validate_render_dimensions(width, height)?;
    let identity = Identity::from_capabilities(capabilities.clone());
    let page = crate::fetch::fetch_document(url, &identity).map_err(Error::from_fetch)?;
    let (html, url) = (&page.html, Some(page.url.as_str()));
    try_render_to_image_with_base(html, url, &identity, width, height, expected_bytes)
}

/// Fetch a URL and render it to an RGBA image under an explicit capability policy.
pub fn render_url_to_image_with_capabilities(
    url: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> RgbaImage {
    try_render_url_to_image_with_capabilities(url, capabilities, width, height).unwrap_or_else(
        |e| {
            eprintln!("render_url_to_image: {e}");
            RgbaImage::new(width.max(1), height.max(1))
        },
    )
}

/// Fetch a URL and render it to an RGBA image under a sandboxed policy (no
/// network or local file access).
pub fn render_url_to_image(url: &str, width: u32, height: u32) -> RgbaImage {
    render_url_to_image_with_capabilities(url, &Capabilities::sandboxed(), width, height)
}

/// Render an HTML string to an RGBA image at the given viewport size under an
/// explicit capability policy, returning explicit errors on failure.
pub fn try_render_to_image_with_capabilities(
    html: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> Result<RgbaImage, Error> {
    let expected_bytes = validate_render_dimensions(width, height)?;
    let identity = Identity::from_capabilities(capabilities.clone());
    try_render_to_image_with_base(html, None, &identity, width, height, expected_bytes)
}

/// Render an HTML string to an RGBA image at the given viewport size under an
/// explicit capability policy.
pub fn render_to_image_with_capabilities(
    html: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> RgbaImage {
    try_render_to_image_with_capabilities(html, capabilities, width, height).unwrap_or_else(|e| {
        eprintln!("render_to_image: {e}");
        RgbaImage::new(width.max(1), height.max(1))
    })
}

/// Render an HTML string to an RGBA image at the given viewport size under a
/// sandboxed policy (no network or local file access).
/// Used by visual regression tests.
pub fn render_to_image(html: &str, width: u32, height: u32) -> RgbaImage {
    render_to_image_with_capabilities(html, &Capabilities::sandboxed(), width, height)
}

/// Render an HTML fixture file to an RGBA image with workspace access scoped
/// strictly to the fixture's parent directory and no network access.
pub fn try_render_fixture_to_image(
    fixture_html_path: &str,
    width: u32,
    height: u32,
) -> Result<RgbaImage, Error> {
    let expected_bytes = validate_render_dimensions(width, height)?;
    let path = Path::new(fixture_html_path);
    let canonical = std::fs::canonicalize(path).map_err(|source| Error::Io {
        path: Some(path.to_path_buf()),
        source,
    })?;
    let fixture_dir = canonical
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf();
    let capabilities = Capabilities::sandboxed().workspace_root(fixture_dir);
    let identity = Identity::from_capabilities(capabilities);
    let fixture_url = url::Url::from_file_path(&canonical).map_err(|()| Error::Load {
        message: format!("invalid fixture path: {}", canonical.display()),
        source: None,
    })?;
    let page =
        crate::fetch::fetch_document(fixture_url.as_str(), &identity).map_err(Error::from_fetch)?;
    try_render_to_image_with_base(&page.html, None, &identity, width, height, expected_bytes)
}

/// Render an HTML fixture file to an RGBA image with workspace access scoped
/// strictly to the fixture's parent directory and no network access.
pub fn render_fixture_to_image(fixture_html_path: &str, width: u32, height: u32) -> RgbaImage {
    try_render_fixture_to_image(fixture_html_path, width, height)
        .unwrap_or_else(|e| panic!("Failed to render fixture {fixture_html_path}: {e}"))
}

fn try_render_to_image_with_base(
    html: &str,
    base_url: Option<&str>,
    identity: &Identity,
    width: u32,
    height: u32,
    expected_bytes: usize,
) -> Result<RgbaImage, Error> {
    let dom = Parser::new(html).parse_document();

    render_blitz_to_image(&dom, base_url, identity, width, height, expected_bytes)
        .map_err(Error::Paint)
}

fn render_blitz_to_image(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    width: u32,
    height: u32,
    expected_bytes: usize,
) -> Result<RgbaImage, String> {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut doc = BlitzDocument::try_from_dom(dom, base_url, identity, width, height)
            .ok_or_else(|| "Blitz document construction returned None".to_string())?;
        let mut renderer = VelloImageRenderer::new(width, height);
        let mut pixels = Vec::new();
        let mut paint_result = PaintResult::FailedRecoverable;
        renderer.render_to_vec(
            |painter| {
                paint_result = doc.paint_with(painter, width, height);
            },
            &mut pixels,
        );
        match paint_result {
            PaintResult::PaintedCurrentFrame => {}
            PaintResult::PreservedLastGoodFrame => {
                return Err("Blitz preserved an empty frame during one-shot capture".into());
            }
            PaintResult::FailedRecoverable => {
                return Err("Blitz paint failed (recoverable)".into());
            }
            PaintResult::FailedUnhealthy => {
                return Err("Blitz paint failed (unhealthy renderer)".into());
            }
        }
        if pixels.len() != expected_bytes {
            return Err(format!(
                "Blitz produced {} bytes, expected {expected_bytes}",
                pixels.len()
            ));
        }
        RgbaImage::from_vec(width, height, pixels)
            .ok_or_else(|| "failed to construct RgbaImage from Blitz pixels".to_string())
    }));
    match outcome {
        Ok(res) => res,
        Err(_) => Err("Blitz paint panicked".into()),
    }
}
