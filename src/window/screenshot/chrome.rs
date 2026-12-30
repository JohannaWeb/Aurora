//! Screenshot chrome rendering.
//!
//! The chrome is authored once as a Dioxus component (see
//! `window::chrome::dioxus_chrome`) and drawn by Blitz here as in the window.

use super::{ScreenshotImage, blit_rgba};
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::window::chrome::{CHROME_HEIGHT, ChromeProps, chrome_html};
use anyrender::ImageRenderer;
use anyrender_vello::VelloImageRenderer;

pub(super) fn render_browser_chrome(
    img: &mut ScreenshotImage,
    width: u32,
    url: &str,
    dom: &crate::dom::NodePtr,
    identity: &Identity,
) {
    let html = chrome_html(ChromeProps::from_render_state(url, dom, identity), width);
    let Some(mut doc) = BlitzDocument::try_from_html(&html, None, identity, width, CHROME_HEIGHT)
    else {
        return;
    };
    let mut pixels = Vec::new();
    VelloImageRenderer::new(width, CHROME_HEIGHT).render_to_vec(
        |painter| {
            let _paint_result = doc.paint_with(painter, width, CHROME_HEIGHT);
        },
        &mut pixels,
    );
    blit_rgba(&pixels, width, CHROME_HEIGHT, img, 0, 0);
}
