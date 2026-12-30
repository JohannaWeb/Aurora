//! The browser's interface in screenshots, drawn by Blitz as in the window.

use super::ScreenshotImage;
use crate::window::chrome::{ChromeProps, ChromeRenderer, TabLabel};
use crate::window::input::WindowInput;
use crate::window::insets::Insets;
use anyrender::ImageRenderer;
use anyrender_vello::VelloImageRenderer;

pub(super) fn render_browser_chrome(
    img: &mut ScreenshotImage,
    size: (u32, u32),
    input: &WindowInput,
) {
    let url = input.display_url();
    let props = ChromeProps::new(
        &url,
        ChromeProps::diagnostics_for_dom(&input.dom),
        &input.identity,
        vec![TabLabel::new(&url, &input.dom)],
        0,
    );
    let mut chrome = ChromeRenderer::default();
    chrome.show(props, Insets::BROWSER, size, &input.identity);
    let Some(doc) = chrome.document_behind_page() else {
        return;
    };
    let mut pixels = Vec::new();
    VelloImageRenderer::new(size.0, size.1).render_to_vec(
        |painter| {
            let _paint_result = doc.paint_with(painter, size.0, size.1);
        },
        &mut pixels,
    );
    if let Some(painted) = ScreenshotImage::from_raw(size.0, size.1, pixels) {
        *img = painted;
    }
}
