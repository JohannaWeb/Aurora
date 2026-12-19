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

pub(super) fn frame_source(scope: &mut v8::PinScope<'_, '_>, node: &NodePtr) -> Option<Source> {
    let src = {
        let borrowed = node.borrow();
        let el = borrowed.as_element()?;
        if let Some(html) = el.attributes.get("srcdoc") {
            return Some(Source::Srcdoc(html.clone()));
        }
        el.attributes.get("src").cloned().unwrap_or_default()
    };
    let src = src.trim();
    if src.is_empty() || src.eq_ignore_ascii_case("about:blank") {
        return Some(Source::Blank);
    }
    let url = url::Url::parse(src).ok()?;
    if url.scheme() != "blob" {
        return None;
    }
    let hook = crate::js_v8::internals::hook(scope, "__aurora_iframe_blob_html__")?;
    let global = scope.get_current_context().global(scope);
    let value = hook.call(scope, global.into(), &[super::v8_str(scope, src).into()])?;
    value
        .is_string()
        .then(|| Source::Blob(url, value.to_rust_string_lossy(scope)))
}

/// Removal (including removal of an ancestor) discards the association even
/// when no script reads the getters between removal and reinsertion.
pub(in crate::js_v8) fn disconnect(registry: &NodeRegistry, removed: &NodePtr) {
    let survives = |id| {
        registry
            .lookup(id)
            .is_some_and(|node| !crate::js_v8::tree::mutation::is_connected_to(removed, &node))
    };
    registry.frames.borrow_mut().retain(|id, frame| {
        if survives(*id) {
            true
        } else {
            frame.discard();
            false
        }
    });
    registry
        .frame_requests
        .borrow_mut()
        .retain(|id, _| survives(*id));
    registry
        .parsed_frames
        .borrow_mut()
        .retain(|id| survives(*id));
}
