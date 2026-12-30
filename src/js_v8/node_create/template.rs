//! Node members that are implemented by hand rather than generated from
//! the IDL. Like generated members, they live on the interface prototypes,
//! so wrappers carry no own properties.

use super::accessors::{
    get_classlist, get_hidden, get_outer_html, get_sandbox, get_shadow_host, get_text_content,
    set_hidden, set_sandbox, set_text_content,
};
use super::adjacent::{insert_adjacent_element, insert_adjacent_html, insert_adjacent_text};
use super::attributes::{get_attribute_names, get_attributes};
use super::dataset::get_dataset;
use super::document_transfer::{adopt_node, import_node};
use super::geometry::{get_bounding_client_rect, get_client_rects};
use super::identity::v8_str;
use super::internals::{attach_internals, form_reset};
use super::shadow::{attach_shadow, get_root_mode, get_shadow_root};
use super::slots::{assigned_elements, assigned_nodes, get_assigned_slot};
use crate::js_v8::dom_implementation::get_implementation;
use crate::js_v8::image_decode::decode;
use crate::js_v8::media_element;
use crate::js_v8::receiver::{Callback, in_own_window};
use crate::js_v8::runtime::frames::{get_content_document, get_content_window};
use crate::js_v8::runtime::scoped_elements::get_registry;

type Accessor = (
    &'static str,
    v8::FunctionCallback,
    Option<v8::FunctionCallback>,
);
type Operation = (&'static str, v8::FunctionCallback, i32);

/// Installs the hand-written members of `interface` on its prototype.
pub(in crate::js_v8) fn install_prototype_members(
    scope: &mut v8::PinScope<'_, '_>,
    interface: &str,
    prototype: v8::Local<v8::ObjectTemplate>,
) {
    let (accessors, operations): (Vec<Accessor>, Vec<Operation>) = match interface {
        "Element" => (
            vec![
                ("assignedSlot", in_own_window(get_assigned_slot), None),
                ("customElementRegistry", in_own_window(get_registry), None),
                ("shadowRoot", in_own_window(get_shadow_root), None),
                ("outerHTML", in_own_window(get_outer_html), None),
                ("classList", in_own_window(get_classlist), None),
                ("attributes", in_own_window(get_attributes), None),
            ],
            vec![
                (
                    "getBoundingClientRect",
                    in_own_window(get_bounding_client_rect),
                    0,
                ),
                ("getClientRects", in_own_window(get_client_rects), 0),
                ("getAttributeNames", in_own_window(get_attribute_names), 0),
                ("insertAdjacentHTML", in_own_window(insert_adjacent_html), 2),
                (
                    "insertAdjacentElement",
                    in_own_window(insert_adjacent_element),
                    2,
                ),
                ("insertAdjacentText", in_own_window(insert_adjacent_text), 2),
                ("attachShadow", in_own_window(attach_shadow), 1),
            ],
        ),
        "HTMLElement" => (
            vec![
                (
                    "innerText",
                    in_own_window(get_text_content),
                    Some(in_own_window(set_text_content)),
                ),
                (
                    "hidden",
                    in_own_window(get_hidden),
                    Some(in_own_window(set_hidden)),
                ),
                ("dataset", in_own_window(get_dataset), None),
            ],
            vec![("attachInternals", in_own_window(attach_internals), 0)],
        ),
        "SVGElement" => (vec![("dataset", in_own_window(get_dataset), None)], vec![]),
        "HTMLMediaElement" => (
            vec![
                ("error", in_own_window(media_element::error_get), None),
                (
                    "srcObject",
                    in_own_window(media_element::src_object_get),
                    Some(in_own_window(media_element::src_object_set)),
                ),
                ("buffered", in_own_window(media_element::buffered_get), None),
                ("played", in_own_window(media_element::played_get), None),
                ("seekable", in_own_window(media_element::seekable_get), None),
            ],
            vec![("play", in_own_window(media_element::play), 0)],
        ),
        "HTMLVideoElement" => {
            use crate::js_v8::media_source::frame_callbacks;
            (
                vec![],
                vec![
                    (
                        "requestVideoFrameCallback",
                        in_own_window(frame_callbacks::request),
                        1,
                    ),
                    (
                        "cancelVideoFrameCallback",
                        in_own_window(frame_callbacks::cancel),
                        1,
                    ),
                    (
                        "getVideoPlaybackQuality",
                        in_own_window(media_element::video_playback_quality),
                        0,
                    ),
                ],
            )
        }
        "HTMLImageElement" => (vec![], vec![("decode", in_own_window(decode), 0)]),
        "HTMLFormElement" => (vec![], vec![("reset", in_own_window(form_reset), 0)]),
        "HTMLIFrameElement" => (
            vec![
                ("contentWindow", in_own_window(get_content_window), None),
                ("contentDocument", in_own_window(get_content_document), None),
                (
                    "sandbox",
                    in_own_window(get_sandbox),
                    Some(in_own_window(set_sandbox)),
                ),
            ],
            vec![],
        ),
        "HTMLSlotElement" => (
            vec![],
            vec![
                ("assignedNodes", in_own_window(assigned_nodes), 0),
                ("assignedElements", in_own_window(assigned_elements), 0),
            ],
        ),
        "Text" => (
            vec![("assignedSlot", in_own_window(get_assigned_slot), None)],
            vec![],
        ),
        "ShadowRoot" => (
            vec![
                ("host", in_own_window(get_shadow_host), None),
                ("mode", in_own_window(get_root_mode), None),
                ("customElementRegistry", in_own_window(get_registry), None),
            ],
            vec![],
        ),
        "Document" => (
            vec![
                ("defaultView", in_own_window(get_default_view), None),
                ("customElementRegistry", in_own_window(get_registry), None),
                ("implementation", in_own_window(get_implementation), None),
            ],
            vec![
                ("importNode", in_own_window(import_node), 1),
                ("adoptNode", in_own_window(adopt_node), 1),
            ],
        ),
        _ => return,
    };
    for (name, getter, setter) in accessors {
        let getter = crate::js_v8::bindings::function(scope, getter, &format!("get {name}"), 0);
        let setter = setter.map(|setter| {
            crate::js_v8::bindings::function(scope, setter, &format!("set {name}"), 1)
        });
        prototype.set_accessor_property(
            v8_str(scope, name).into(),
            Some(getter),
            setter,
            v8::PropertyAttribute::NONE,
        );
    }
    for (name, callback, length) in operations {
        let function = crate::js_v8::bindings::function(scope, callback, name, length);
        prototype.set(v8_str(scope, name).into(), function.into());
    }
}

pub(super) fn install_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    callback: impl Callback,
) {
    let t = v8::FunctionTemplate::builder_raw(in_own_window(callback)).build(scope);
    template.set(v8_str(scope, name).into(), t.into());
}

pub(super) fn install_readonly_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::AccessorNameGetterCallback>,
) {
    template.set_accessor_with_configuration(
        v8_str(scope, name).into(),
        v8::AccessorConfiguration::new(getter),
    );
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-document-defaultview>:
/// the one window of the realm, null for a document that script made.
fn get_default_view(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(data) = crate::js_v8::templates::node_handle(scope, args.this())
        && !data.registry.is_page(&data.node)
    {
        return retval.set_null();
    }
    let global = scope.get_current_context().global(scope);
    retval.set(global.into());
}
