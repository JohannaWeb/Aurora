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
use crate::js_v8::image_decode::decode;
use crate::js_v8::media_element;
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
    use v8::MapFnTo;
    let (accessors, operations): (Vec<Accessor>, Vec<Operation>) = match interface {
        "Element" => (
            vec![
                ("assignedSlot", get_assigned_slot.map_fn_to(), None),
                ("customElementRegistry", get_registry.map_fn_to(), None),
                ("shadowRoot", get_shadow_root.map_fn_to(), None),
                ("outerHTML", get_outer_html.map_fn_to(), None),
                ("classList", get_classlist.map_fn_to(), None),
                ("attributes", get_attributes.map_fn_to(), None),
            ],
            vec![
                (
                    "getBoundingClientRect",
                    get_bounding_client_rect.map_fn_to(),
                    0,
                ),
                ("getClientRects", get_client_rects.map_fn_to(), 0),
                ("getAttributeNames", get_attribute_names.map_fn_to(), 0),
                ("insertAdjacentHTML", insert_adjacent_html.map_fn_to(), 2),
                (
                    "insertAdjacentElement",
                    insert_adjacent_element.map_fn_to(),
                    2,
                ),
                ("insertAdjacentText", insert_adjacent_text.map_fn_to(), 2),
                ("attachShadow", attach_shadow.map_fn_to(), 1),
            ],
        ),
        "HTMLElement" => (
            vec![
                (
                    "innerText",
                    get_text_content.map_fn_to(),
                    Some(set_text_content.map_fn_to()),
                ),
                (
                    "hidden",
                    get_hidden.map_fn_to(),
                    Some(set_hidden.map_fn_to()),
                ),
                ("dataset", get_dataset.map_fn_to(), None),
            ],
            vec![("attachInternals", attach_internals.map_fn_to(), 0)],
        ),
        "SVGElement" => (vec![("dataset", get_dataset.map_fn_to(), None)], vec![]),
        "HTMLMediaElement" => (
            vec![
                ("error", media_element::error_get.map_fn_to(), None),
                (
                    "srcObject",
                    media_element::src_object_get.map_fn_to(),
                    Some(media_element::src_object_set.map_fn_to()),
                ),
                ("buffered", media_element::buffered_get.map_fn_to(), None),
                ("played", media_element::played_get.map_fn_to(), None),
                ("seekable", media_element::seekable_get.map_fn_to(), None),
            ],
            vec![("play", media_element::play.map_fn_to(), 0)],
        ),
        "HTMLVideoElement" => {
            use crate::js_v8::media_source::frame_callbacks;
            (
                vec![],
                vec![
                    (
                        "requestVideoFrameCallback",
                        frame_callbacks::request.map_fn_to(),
                        1,
                    ),
                    (
                        "cancelVideoFrameCallback",
                        frame_callbacks::cancel.map_fn_to(),
                        1,
                    ),
                    (
                        "getVideoPlaybackQuality",
                        media_element::video_playback_quality.map_fn_to(),
                        0,
                    ),
                ],
            )
        }
        "HTMLImageElement" => (vec![], vec![("decode", decode.map_fn_to(), 0)]),
        "HTMLFormElement" => (vec![], vec![("reset", form_reset.map_fn_to(), 0)]),
        "HTMLIFrameElement" => (
            vec![
                ("contentWindow", get_content_window.map_fn_to(), None),
                ("contentDocument", get_content_document.map_fn_to(), None),
                (
                    "sandbox",
                    get_sandbox.map_fn_to(),
                    Some(set_sandbox.map_fn_to()),
                ),
            ],
            vec![],
        ),
        "HTMLSlotElement" => (
            vec![],
            vec![
                ("assignedNodes", assigned_nodes.map_fn_to(), 0),
                ("assignedElements", assigned_elements.map_fn_to(), 0),
            ],
        ),
        "Text" => (
            vec![("assignedSlot", get_assigned_slot.map_fn_to(), None)],
            vec![],
        ),
        "ShadowRoot" => (
            vec![
                ("host", get_shadow_host.map_fn_to(), None),
                ("mode", get_root_mode.map_fn_to(), None),
                ("customElementRegistry", get_registry.map_fn_to(), None),
            ],
            vec![],
        ),
        "Document" => (
            vec![
                ("defaultView", get_default_view.map_fn_to(), None),
                ("customElementRegistry", get_registry.map_fn_to(), None),
            ],
            vec![
                ("importNode", import_node.map_fn_to(), 1),
                ("adoptNode", adopt_node.map_fn_to(), 1),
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
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let t = v8::FunctionTemplate::builder(callback).build(scope);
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
/// the one window of the realm.
fn get_default_view(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let global = scope.get_current_context().global(scope);
    retval.set(global.into());
}
