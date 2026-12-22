//! Resource selection for media elements that play a URL or a `Blob`:
//! <https://html.spec.whatwg.org/multipage/media.html#concept-media-load-algorithm>.

use super::mime::can_play_type;
use super::source_buffer_cb::{element_node_id, ranges_to_js};
use crate::dom::{Node, NodePtr};
use crate::js_v8::node_create::{create_js_node, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation::is_in_template_contents;
use crate::media::direct::{MediaAccess, MediaResource};
use std::rc::Rc;

/// `load(element, src, bytes, playing)`: start loading `bytes` (the contents
/// of the `Blob` that `src` names), or else `src`, or without either the first
/// usable `<source>` child. Returns the first candidate's URL, or null if
/// there is none.
pub(super) fn media_load_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    rv.set_null();
    let Some(node_id) = element_node_id(scope, args.get(0)) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let src = args.get(1);
    let (urls, candidates) = if let Ok(bytes) = v8::Local::<v8::Uint8Array>::try_from(args.get(2)) {
        let mut contents = vec![0; bytes.byte_length()];
        bytes.copy_contents(&mut contents);
        let url = src.to_rust_string_lossy(scope);
        (vec![url], vec![MediaResource::Bytes(contents.into())])
    } else {
        let sources = if src.is_string() {
            vec![src.to_rust_string_lossy(scope)]
        } else {
            let node = registry.nodes.borrow().get(&node_id).cloned();
            node.map(|node| source_children(&node)).unwrap_or_default()
        };
        let base = registry.base_url();
        let urls: Vec<String> = sources
            .into_iter()
            .map(|src| base.join(&src).map_or(src, String::from))
            .collect();
        let candidates = urls.iter().cloned().map(MediaResource::Url).collect();
        (urls, candidates)
    };
    let Some(url) = urls.first() else {
        return;
    };
    let access = MediaAccess {
        capabilities: registry.capabilities.borrow().clone(),
        document_url: registry.url.borrow().to_string(),
    };
    registry
        .media_players
        .borrow_mut()
        .entry(node_id)
        .or_default()
        .load(candidates, access, args.get(3).boolean_value(scope));
    rv.set(v8_str(scope, url).into());
}

/// The `src` of each `<source>` child whose `type` does not rule it out.
fn source_children(media: &NodePtr) -> Vec<String> {
    let media = media.borrow();
    let Some(media) = media.as_element() else {
        return Vec::new();
    };
    media
        .children
        .iter()
        .filter_map(|child| {
            let child = child.borrow();
            let source = child.as_element()?;
            let playable = source
                .attributes
                .get("type")
                .is_none_or(|mime| !can_play_type(mime).is_empty());
            (source.tag_name.eq_ignore_ascii_case("source") && playable)
                .then(|| source.attributes.get("src").cloned())?
                .filter(|src| !src.trim().is_empty())
        })
        .collect()
}

pub(super) fn media_buffered_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let ranges = element_node_id(scope, args.get(0))
        .and_then(|node_id| {
            let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
            let players = registry.media_players.borrow();
            players.get(&node_id).map(|p| p.direct_buffered())
        })
        .unwrap_or_default();
    rv.set(ranges_to_js(scope, &ranges).into());
}

pub(super) fn can_play_type_cb(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let mime = args.get(0).to_rust_string_lossy(scope);
    rv.set(v8_str(scope, can_play_type(&mime)).into());
}

/// Call after inserting `roots`: media elements in them load even if no
/// script ever touches them.
pub(in crate::js_v8) fn inserted(registry: &NodeRegistry, roots: &[NodePtr]) {
    let mut stack: Vec<NodePtr> = roots.to_vec();
    while let Some(node) = stack.pop() {
        match &*node.borrow() {
            Node::Document { children, .. } => stack.extend(children.iter().cloned()),
            Node::Element(el) => {
                if matches!(el.tag_name.as_str(), "video" | "audio") {
                    registry.new_media.borrow_mut().push(node.clone());
                }
                stack.extend(el.shadow_root.iter().cloned());
                stack.extend(el.children.iter().cloned());
            }
            _ => {}
        }
    }
}

/// Give the media elements found since the last call their script object, which
/// starts loading them.
pub(super) fn install_new(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>) {
    let nodes = std::mem::take(&mut *registry.new_media.borrow_mut());
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    for node in nodes {
        if !is_in_template_contents(&node) {
            create_js_node(scope, node, registry, &document);
        }
    }
}
