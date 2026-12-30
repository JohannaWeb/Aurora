//! The icon of the site in a tab,
//! <https://html.spec.whatwg.org/multipage/links.html#rel-icon>.

use std::io::Cursor;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::dom::NodePtr;
use crate::fetch::{FetchDestination, Initiator};
use crate::identity::Identity;

/// Side of the icon in pixels, enough to be sharp at the size it is shown.
const SIDE: u32 = 40;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_SOURCE_SIDE: u32 = 2048;

#[derive(Default)]
pub(super) struct SiteIcon {
    /// Where the icon, or the one that is loading, is from.
    url: Option<url::Url>,
    loading: Option<Receiver<Option<String>>>,
    /// A `data:` URL.
    image: Option<String>,
}

impl SiteIcon {
    pub(super) fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    pub(super) fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Finds the icon of the page at `page_url` and loads it if it is another
    /// one than before.
    pub(super) fn update(&mut self, page_url: &str, dom: &NodePtr, identity: &Identity) {
        let url = icon_url(page_url, dom);
        if url == self.url {
            return;
        }
        *self = Self {
            url: url.clone(),
            ..Self::default()
        };
        let Some(url) = url else { return };
        let (page_url, identity) = (page_url.to_string(), identity.clone());
        let (sender, receiver) = channel();
        let load = move || {
            let page = Initiator::resource(Some(&page_url), FetchDestination::Image);
            let bytes = crate::fetch::fetch_shared_bytes(url.as_str(), &page, &identity);
            let bytes = bytes.ok().filter(|bytes| bytes.len() <= MAX_BYTES);
            let _ = sender.send(bytes.and_then(|bytes| small_image(&bytes)));
        };
        let thread = std::thread::Builder::new().name("aurora-site-icon".to_string());
        if thread.spawn(load).is_ok() {
            self.loading = Some(receiver);
        }
    }

    /// Takes in the icon if it has arrived. Returns whether it has.
    pub(super) fn poll(&mut self) -> bool {
        let Some(loading) = &self.loading else {
            return false;
        };
        match loading.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(image) => self.image = image,
            Err(TryRecvError::Disconnected) => {}
        }
        self.loading = None;
        self.image.is_some()
    }
}

/// The icon that the page links to and that is closest to the size it is
/// shown at, else the one that a site has at `/favicon.ico`.
fn icon_url(page_url: &str, dom: &NodePtr) -> Option<url::Url> {
    let page = url::Url::parse(page_url).ok()?;
    if !matches!(page.scheme(), "http" | "https") {
        return None;
    }
    let attribute = |node: &NodePtr, name: &str| node.attribute(name).unwrap_or_default();
    let best = dom
        .subtree()
        .filter(|node| node.is_tag("link"))
        .filter(|node| {
            let rel = attribute(node, "rel").to_ascii_lowercase();
            rel.split_ascii_whitespace().any(|token| token == "icon")
                && !attribute(node, "media").contains("dark")
        })
        .filter_map(|node| {
            let url = page.join(attribute(&node, "href").trim()).ok()?;
            matches!(url.scheme(), "http" | "https" | "data")
                .then(|| (misfit(&attribute(&node, "sizes"), &url), url))
        })
        .min_by_key(|(misfit, _)| *misfit);
    best.map(|(_, url)| url)
        .or_else(|| page.join("/favicon.ico").ok())
}

/// How badly an icon of those `sizes` fits: too large is better than too
/// small, and one that doesn't say is in between.
fn misfit(sizes: &str, url: &url::Url) -> u32 {
    if sizes.eq_ignore_ascii_case("any") || url.path().ends_with(".svg") {
        return 1;
    }
    let sides = sizes.split_ascii_whitespace().filter_map(|size| {
        let (width, _) = size.split_once(['x', 'X'])?;
        width.parse::<u32>().ok()
    });
    let misfits = sides.map(|side| match side.checked_sub(SIDE) {
        Some(excess) => excess.min(1000),
        None => 2000 - side,
    });
    misfits.min().unwrap_or(1500)
}

/// The image as a small PNG in a `data:` URL, or as it is if it is an SVG.
fn small_image(bytes: &[u8]) -> Option<String> {
    use crate::fetch::encode_data_url as encode;

    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    if start.contains("<svg") && !start.contains("<html") {
        return Some(encode("image/svg+xml", bytes));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    reader.limits(limits);
    let small = reader.decode().ok()?.thumbnail(SIDE, SIDE);
    let mut png = Cursor::new(Vec::new());
    small.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(encode("image/png", png.get_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon_of(head: &str) -> Option<String> {
        let dom = crate::html::Parser::new(head).parse_document();
        icon_url("https://a.com/b/c", &dom).map(Into::into)
    }

    #[test]
    fn the_icon_that_fits_best_is_chosen() {
        let sizes = "<link rel='icon' sizes='16x16' href='16.png'>
            <link rel='icon' sizes='48x48' href='48.png'>
            <link rel='icon' sizes='192x192' href='192.png'>
            <link rel='SHORTCUT Icon' href='/old.ico'>";
        assert_eq!(icon_of(sizes).as_deref(), Some("https://a.com/b/48.png"));
        let others = "<link rel='mask-icon' href='mask.svg'>
            <link rel='icon' media='(prefers-color-scheme: dark)' href='dark.svg'>
            <link rel='icon' href='light.svg'>";
        assert_eq!(
            icon_of(others).as_deref(),
            Some("https://a.com/b/light.svg")
        );
        assert_eq!(icon_of("").as_deref(), Some("https://a.com/favicon.ico"));
    }

    #[test]
    fn images_become_small_and_other_files_are_left_out() {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(200, 100)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let url = small_image(png.get_ref()).unwrap();
        let small = crate::fetch::decode_data_url(&url).unwrap();
        let small = image::load_from_memory(&small).unwrap();
        assert_eq!((small.width(), small.height()), (SIDE, SIDE / 2));
        assert_eq!(
            small_image(b"<!DOCTYPE html><html><svg></svg></html>"),
            None
        );
        assert!(small_image(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_some());
    }
}
