use std::rc::Rc;

use crate::dom::{Node, NodePtr};

use super::{NodeRegistry, frames::Source};

pub(super) fn frame_url(registry: &NodeRegistry, node: &NodePtr) -> Option<url::Url> {
    let borrowed = node.borrow();
    let Node::Element(el) = &*borrowed else {
        return None;
    };
    if el.attributes.contains_key("sandbox") || el.attributes.contains_key("srcdoc") {
        return None;
    }
    let parent = registry.origin_url();
    let target = parent.join(el.attributes.get("src")?.trim()).ok()?;
    (matches!(target.scheme(), "http" | "https") && target.origin() == parent.origin())
        .then_some(target)
}

pub(super) fn poll_requests(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) -> bool {
    let mut settled = Vec::new();
    registry.frame_requests.borrow_mut().retain(|id, request| {
        if let Some(result) = request.poll() {
            settled.push((*id, result));
            false
        } else {
            true
        }
    });
    let progressed = !settled.is_empty();
    for (id, result) in settled {
        if let (Ok((url, html)), Some(node)) = (result, registry.lookup(id)) {
            super::frames::install_frame(scope, registry, id, node, Source::Url(url, html));
        }
    }
    progressed
}

pub(super) fn frame_source(node: &NodePtr) -> Option<Source> {
    let borrowed = node.borrow();
    let Node::Element(el) = &*borrowed else {
        return None;
    };
    if let Some(html) = el.attributes.get("srcdoc") {
        return Some(Source::Srcdoc(html.clone()));
    }
    let blank = el
        .attributes
        .get("src")
        .is_none_or(|src| src.trim().is_empty() || src.trim().eq_ignore_ascii_case("about:blank"));
    blank.then_some(Source::Blank)
}
