//! Image loads that page script can observe: `load`/`error` events,
//! `complete` and the natural size.
//!
//! The renderer loads and paints `<img>` on its own. This tracks the images
//! whose `src` script set (or whose state it asked for), through the
//! renderer's resource cache, so the bytes are fetched once.
//! <https://html.spec.whatwg.org/multipage/images.html#update-the-image-data>,
//! without `srcset`, and only for `src` values set while script runs.

use super::registry::NodeRegistry;
use crate::blitz_document::ImageLoad;
use crate::dom::{Node, NodePtr};
use std::rc::Rc;

pub(super) struct ImageState {
    node: NodePtr,
    /// The load in flight, if any.
    pending: Option<ImageLoad>,
    natural_size: Option<(u32, u32)>,
    /// Which image request this is, so `decode()` can tell that a later
    /// `src` replaced the one it was called for.
    request: u32,
}

/// How far an image request got.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Progress {
    Loading,
    Loaded,
    Broken,
}

fn image_src(node: &NodePtr) -> Option<String> {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name.eq_ignore_ascii_case("img") => el
            .attributes
            .get("src")
            .filter(|src| !src.is_empty())
            .cloned(),
        _ => None,
    }
}

fn is_image(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name.eq_ignore_ascii_case("img"))
}

/// Call after `src` was set or removed: drops any load in flight and starts
/// one for the new value.
pub(super) fn src_changed(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    if !is_image(node) {
        return;
    }
    let pending = image_src(node).and_then(|src| registry.load_image(&src));
    let id = registry.register(node.clone());
    let mut images = registry.images.borrow_mut();
    let request = images.get(&id).map_or(0, |image| image.request + 1);
    images.insert(
        id,
        ImageState {
            node: node.clone(),
            pending,
            natural_size: None,
            request,
        },
    );
}

/// Starts tracking an image script asks about before it was tracked.
fn ensure_tracked(registry: &Rc<NodeRegistry>, node: &NodePtr) -> u32 {
    let id = registry.register(node.clone());
    if !registry.images.borrow().contains_key(&id) {
        src_changed(registry, node);
    }
    id
}

pub(super) fn complete(registry: &Rc<NodeRegistry>, node: &NodePtr) -> bool {
    let id = ensure_tracked(registry, node);
    registry
        .images
        .borrow()
        .get(&id)
        .is_none_or(|image| image.pending.is_none())
}

/// The image's id and its current request, for [`progress`].
pub(super) fn current_request(registry: &Rc<NodeRegistry>, node: &NodePtr) -> (u32, u32) {
    let id = ensure_tracked(registry, node);
    let images = registry.images.borrow();
    (id, images.get(&id).map_or(0, |image| image.request))
}

/// How far request `request` of image `id` got; `Broken` once another
/// request replaced it.
pub(super) fn progress(registry: &NodeRegistry, (id, request): (u32, u32)) -> Progress {
    match registry.images.borrow().get(&id) {
        Some(image) if image.request != request => Progress::Broken,
        Some(image) if image.pending.is_some() => Progress::Loading,
        Some(image) if image.natural_size.is_some() => Progress::Loaded,
        _ => Progress::Broken,
    }
}

pub(super) fn natural_size(registry: &Rc<NodeRegistry>, node: &NodePtr) -> (u32, u32) {
    let id = ensure_tracked(registry, node);
    registry
        .images
        .borrow()
        .get(&id)
        .and_then(|image| image.natural_size)
        .unwrap_or_default()
}

/// <https://html.spec.whatwg.org/multipage/embedded-content-other.html#dimension-attributes>
pub(super) fn dimensions(registry: &Rc<NodeRegistry>, node: &NodePtr) -> (u32, u32) {
    if crate::dom::parent_ptr(node).is_some()
        && registry.is_rendered(node)
        && let Some(sizes) = registry.box_sizes(node)
    {
        let (width, height) = sizes.content_box;
        return (width.round() as u32, height.round() as u32);
    }

    let (width, height) = natural_size(registry, node);
    let node = node.borrow();
    let Node::Element(el) = &*node else {
        return (width, height);
    };
    let dimension = |name| {
        let value = el.attributes.get(name)?.trim_ascii_start();
        let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
        let len = digits.bytes().take_while(u8::is_ascii_digit).count();
        let number = digits[..len].parse::<u32>().ok()?;
        (number == 0 || !value.starts_with('-')).then_some(number)
    };
    (
        dimension("width").unwrap_or(width),
        dimension("height").unwrap_or(height),
    )
}

pub(super) fn has_pending(registry: &NodeRegistry) -> bool {
    registry
        .images
        .borrow()
        .values()
        .any(|image| image.pending.is_some())
}

pub(super) fn has_finished(registry: &NodeRegistry) -> bool {
    super::image_decode::has_settled(registry)
        || registry
            .images
            .borrow()
            .values()
            .any(|image| image.pending.as_ref().is_some_and(ImageLoad::is_finished))
}

/// Takes the finished loads, as (element, whether it loaded), recording their
/// outcome; the caller fires `load` or `error` at each.
pub(super) fn take_finished(registry: &NodeRegistry) -> Vec<(NodePtr, bool)> {
    let mut finished = Vec::new();
    for image in registry.images.borrow_mut().values_mut() {
        let Some(outcome) = image.pending.as_ref().and_then(ImageLoad::outcome) else {
            continue;
        };
        image.pending = None;
        image.natural_size = outcome;
        finished.push((image.node.clone(), outcome.is_some()));
    }
    finished
}
