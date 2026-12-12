//! Headless rendering pipeline using ImageBackend.
//! Used by visual regression tests — no GPU, no display required.

use crate::blitz_document::BlitzDocument;
use crate::css::Stylesheet;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity};
use crate::layout::{LayoutTree, ViewportSize};
use crate::render::ImageBackend;
use crate::style::StyleTree;
use anyrender::ImageRenderer;
use anyrender_vello::VelloImageRenderer;
use image::RgbaImage;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

/// Fetch a URL and render it to an RGBA image using the software backend under
/// an explicit capability policy.
pub fn render_url_to_image_with_capabilities(
    url: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> RgbaImage {
    let identity = Identity::from_capabilities(capabilities.clone());
    let html = match crate::fetch::fetch_html(url, &identity) {
        Ok(html) => html,
        Err(e) => {
            eprintln!("render_url_to_image: failed to fetch {url}: {e}");
            return RgbaImage::new(width, height);
        }
    };
    render_to_image_with_base(&html, Some(url), &identity, width, height)
}

/// Fetch a URL and render it to an RGBA image under a sandboxed policy (no
/// network or local file access).
pub fn render_url_to_image(url: &str, width: u32, height: u32) -> RgbaImage {
    render_url_to_image_with_capabilities(url, &Capabilities::sandboxed(), width, height)
}

/// Render an HTML string to an RGBA image at the given viewport size under an
/// explicit capability policy.
pub fn render_to_image_with_capabilities(
    html: &str,
    capabilities: &Capabilities,
    width: u32,
    height: u32,
) -> RgbaImage {
    let identity = Identity::from_capabilities(capabilities.clone());
    render_to_image_with_base(html, None, &identity, width, height)
}

/// Render an HTML string to an RGBA image at the given viewport size under a
/// sandboxed policy (no network or local file access).
/// Used by visual regression tests.
pub fn render_to_image(html: &str, width: u32, height: u32) -> RgbaImage {
    render_to_image_with_capabilities(html, &Capabilities::sandboxed(), width, height)
}

/// Render an HTML fixture file to an RGBA image with workspace access scoped
/// strictly to the fixture's parent directory and no network access.
pub fn render_fixture_to_image(fixture_html_path: &str, width: u32, height: u32) -> RgbaImage {
    let path = Path::new(fixture_html_path);
    let canonical = std::fs::canonicalize(path)
        .unwrap_or_else(|e| panic!("Failed to locate fixture {fixture_html_path}: {e}"));
    let fixture_dir = canonical
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf();
    let capabilities = Capabilities::sandboxed().workspace_root(fixture_dir);
    let identity = Identity::from_capabilities(capabilities);
    let fixture_url = url::Url::from_file_path(&canonical)
        .unwrap_or_else(|_| panic!("Invalid fixture path: {}", canonical.display()));
    let html = crate::fetch::fetch_html(fixture_url.as_str(), &identity)
        .unwrap_or_else(|e| panic!("Failed to read fixture {fixture_html_path}: {e}"));
    render_to_image_with_base(&html, None, &identity, width, height)
}

fn render_to_image_with_base(
    html: &str,
    base_url: Option<&str>,
    identity: &Identity,
    width: u32,
    height: u32,
) -> RgbaImage {
    let viewport = ViewportSize {
        width: width as f32,
        height: height as f32,
    };

    let dom = Parser::new(html).parse_document();

    if let Some(image) = render_blitz_to_image(&dom, base_url, identity, width, height) {
        return image;
    }

    let mut stylesheet = Stylesheet::from_dom(&dom, base_url, identity);
    stylesheet.merge(Stylesheet::user_agent_stylesheet());
    let style_tree = StyleTree::from_dom(&dom, &stylesheet);
    let layout = LayoutTree::from_style_tree_with_viewport(&style_tree, viewport);

    let images = crate::runner::load_images(layout.root(), base_url, identity);

    let mut backend = ImageBackend::new(width, height);
    paint_layout_box(layout.root(), &mut backend, &images, 1.0);

    backend.image
}

fn render_blitz_to_image(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    width: u32,
    height: u32,
) -> Option<RgbaImage> {
    catch_unwind(AssertUnwindSafe(|| {
        let mut doc = BlitzDocument::try_from_dom(dom, base_url, identity, width, height)?;
        let mut renderer = VelloImageRenderer::new(width, height);
        let mut pixels = Vec::new();
        renderer.render_to_vec(
            |painter| {
                let _paint_result = doc.paint_with(painter, width, height);
            },
            &mut pixels,
        );
        RgbaImage::from_vec(width, height, pixels)
    }))
    .ok()
    .flatten()
}

fn paint_layout_box(
    layout_box: &crate::layout::LayoutBox,
    backend: &mut ImageBackend,
    images: &crate::ImageCache,
    parent_opacity: f32,
) {
    use crate::render::commands::{BorderEdge, Bounds, Px, RenderBackend, Rgba};

    let styles = layout_box.styles();
    let opacity = parent_opacity * styles.opacity();
    if opacity < 0.01 || styles.visibility() == "hidden" {
        return;
    }

    let rect = layout_box.rect();
    let bounds = Bounds::new(Px(rect.x), Px(rect.y), Px(rect.width), Px(rect.height));

    // Paint background.
    if !layout_box.is_viewport() && !layout_box.text().is_some() {
        if let Some(bg) = styles.background_color()
            && let Some(color) = parse_color_str(bg) {
                backend.fill_rect(bounds, color, opacity);
            }

        // Paint border.
        let bw = styles.border_width();
        let border_edge = BorderEdge {
            top: Px(bw.top),
            right: Px(bw.right),
            bottom: Px(bw.bottom),
            left: Px(bw.left),
        };
        if let Some(bc) = styles.border_color()
            && let Some(color) = parse_color_str(bc) {
                backend.stroke_rect(bounds, border_edge, color, opacity);
            }
    }

    // Paint image.
    if layout_box.is_image() {
        if let Some(src) = layout_box.image_src() {
            if let Some(img_data) = images.get(src) {
                backend.draw_image(
                    bounds,
                    img_data.data.data(),
                    img_data.width,
                    img_data.height,
                    opacity,
                );
            } else {
                backend.draw_image_placeholder(bounds, opacity);
            }
        }
        for child in layout_box.children() {
            paint_layout_box(child, backend, images, opacity);
        }
        return;
    }

    // Paint text.
    if let Some(text) = layout_box.text() {
        let color_str = styles.get("color").unwrap_or("black");
        let color = parse_color_str(color_str).unwrap_or(Rgba::BLACK);
        let font_size = styles.font_size_px().unwrap_or(16.0);
        backend.draw_text(text, Px(rect.x), Px(rect.y), Px(font_size), color, opacity);
        return;
    }

    // Recurse into children.
    for child in layout_box.children() {
        paint_layout_box(child, backend, images, opacity);
    }
}

fn parse_color_str(s: &str) -> Option<crate::render::commands::Rgba> {
    use crate::render::commands::Rgba;
    let s = s.trim().to_lowercase();
    if s == "transparent" || s == "none" {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let n = u32::from_str_radix(hex, 16).ok()?;
            return Some(Rgba::new(
                ((n >> 16) & 0xFF) as u8,
                ((n >> 8) & 0xFF) as u8,
                (n & 0xFF) as u8,
                255,
            ));
        }
        if hex.len() == 3 {
            let n = u32::from_str_radix(hex, 16).ok()?;
            let r = ((n >> 8) & 0xF) as u8;
            let g = ((n >> 4) & 0xF) as u8;
            let b = (n & 0xF) as u8;
            return Some(Rgba::new(r * 17, g * 17, b * 17, 255));
        }
    }
    match s.as_str() {
        "black" => Some(Rgba::BLACK),
        "white" => Some(Rgba::WHITE),
        "red" => Some(Rgba::new(255, 0, 0, 255)),
        "green" => Some(Rgba::new(0, 128, 0, 255)),
        "blue" => Some(Rgba::new(0, 0, 255, 255)),
        "gray" | "grey" => Some(Rgba::new(128, 128, 128, 255)),
        "transparent" => None,
        _ => Some(Rgba::new(64, 64, 64, 255)),
    }
}
