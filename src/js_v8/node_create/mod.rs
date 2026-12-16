mod accessors;
mod adjacent;
mod attributes;
mod geometry;
mod identity;
mod internals;
mod shadow;
mod slots;
mod template;

use std::rc::Rc;

use crate::dom::{Node, NodePtr, ShadowTreeBackend};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::style_class::style;
use crate::js_v8::templates::{self, TemplateKind};
use crate::js_v8::tree::mutation;

pub(super) use identity::{NODE_ID, private_key};
pub(super) use identity::{
    child_nodes_of, inner_html_target, interface_for, is_document_fragment, node_from_js,
    node_name, node_type, parent_of, parsed_html_nodes, sibling_of, this_node,
    track_fragment_children, v8_str,
};

pub(super) struct NodeData {
    pub node: NodePtr,
    pub registry: Rc<NodeRegistry>,
    pub document: NodePtr,
}

pub(super) fn create_js_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node: NodePtr,
    registry: &Rc<NodeRegistry>,
    _document: &NodePtr,
) -> v8::Local<'s, v8::Object> {
    let node_id = registry.register(node.clone());
    if let Some(existing) = registry.lookup_js_wrapper(scope, node_id) {
        return existing;
    }

    let blitz_node_id = registry.blitz_node_id(&node);
    let kind = if crate::dom::SyntheticShadowTreeBackend.is_shadow_root(&node) {
        TemplateKind::ShadowRoot
    } else if matches!(&*node.borrow(), Node::Element(el) if el.tag_name.eq_ignore_ascii_case("slot"))
    {
        TemplateKind::Slot
    } else {
        TemplateKind::Element
    };
    let tmpl = templates::cached(scope, registry, kind, |scope, tmpl| {
        template::build_wrapper_template(scope, tmpl, kind)
    });
    let obj = templates::instantiate_node(scope, tmpl, node_id);
    if let Some(blitz_id) = blitz_node_id {
        let key = identity::private_key(scope, identity::BLITZ_NODE_ID);
        let value = v8::BigInt::new_from_u64(scope, blitz_id.as_u64());
        obj.set_private(scope, key, value.into());
    }

    let key = identity::private_key(scope, identity::NODE_ID);
    let value = v8::Integer::new(scope, node_id as i32);
    obj.set_private(scope, key, value.into());
    if node_type(&node) == 1 {
        let style_obj = style::build_style_object(scope, registry, node_id);
        // Hidden slot, exposed as `style` by the HTMLElement/SVGElement
        // prototype accessor in v8_base.js. An own `style` data property would
        // shadow custom-element class accessors: YouTube's wrapped components
        // declare `style` as a prop on their prototype, and an own property
        // makes `setUpProps` capture the declaration object as a user-supplied
        // style prop, which later crashes their host render.
        let key = identity::private_key(scope, identity::STYLE);
        obj.set_private(scope, key, style_obj.into());
    }

    // Give the wrapper the DOM prototype chain so it inherits real `EventTarget`
    // methods (Node/Element/HTMLElement → EventTarget). Custom-element upgrade may
    // later swap this for the element's class prototype, which itself chains back
    // to HTMLElement.prototype, so EventTarget stays reachable either way.
    let proto_name = interface_for(&node);
    crate::js_v8::bindings::set_prototype(scope, registry, obj, proto_name);

    let mut is_custom_element = false;
    let mut is_canvas = false;
    let mut is_media = false;
    let mut is_iframe = false;
    let mut template_content: Option<NodePtr> = None;
    if let Node::Element(el) = &*node.borrow() {
        is_canvas = el.tag_name.eq_ignore_ascii_case("canvas");
        is_media =
            el.tag_name.eq_ignore_ascii_case("video") || el.tag_name.eq_ignore_ascii_case("audio");
        is_iframe = el.tag_name.eq_ignore_ascii_case("iframe");
        if el.tag_name != "#document-fragment" {
            // tagName, localName, namespaceURI and prefix are on Element.prototype.
            // Initial attribute snapshot for wrapper props. `<a>` and `<area>`
            // get `href` from HTMLHyperlinkElementUtils on their prototype.
            let hyperlink = matches!(el.tag_name.to_ascii_lowercase().as_str(), "a" | "area");
            // `<input>` and `<textarea>` get `value` from their interface prototypes.
            let input_or_textarea = el.tag_name.eq_ignore_ascii_case("input")
                || el.tag_name.eq_ignore_ascii_case("textarea");
            // `<img>` gets `src` from HTMLImageElement.prototype, `<script>`
            // `src` and `type` from HTMLScriptElement.prototype, and `<link>`
            // `href` and `type` from HTMLLinkElement.prototype.
            let image = el.tag_name.eq_ignore_ascii_case("img");
            let script = el.tag_name.eq_ignore_ascii_case("script");
            let link = el.tag_name.eq_ignore_ascii_case("link");
            for attr in ["href", "src", "type", "name", "value"] {
                if (hyperlink && attr == "href")
                    || (input_or_textarea && attr == "value")
                    || (image && attr == "src")
                    || (script && matches!(attr, "src" | "type"))
                    || (link && matches!(attr, "href" | "type"))
                {
                    continue;
                }
                let val = el.attributes.get(attr).cloned().unwrap_or_default();
                obj.set(
                    scope,
                    v8_str(scope, attr).into(),
                    v8_str(scope, &val).into(),
                );
            }
            let dataset = v8::Object::new(scope);
            for (name, value) in &el.attributes {
                if let Some(key) = data_attr_to_dataset_key(name) {
                    dataset.set(
                        scope,
                        v8_str(scope, &key).into(),
                        v8_str(scope, value).into(),
                    );
                }
            }
            obj.set(scope, v8_str(scope, "dataset").into(), dataset.into());
            obj.set(
                scope,
                v8_str(scope, "shadowRoot").into(),
                v8::null(scope).into(),
            );
            for key in [
                "offsetWidth",
                "offsetHeight",
                "offsetTop",
                "offsetLeft",
                "clientWidth",
                "clientHeight",
                "scrollWidth",
                "scrollHeight",
                "scrollTop",
                "scrollLeft",
            ] {
                obj.set(
                    scope,
                    v8_str(scope, key).into(),
                    v8::Number::new(scope, 0.0).into(),
                );
            }
            is_custom_element = el.tag_name.contains('-');
        }
        if el.tag_name.eq_ignore_ascii_case("template") {
            template_content = Some(
                el.template_contents
                    .clone()
                    .unwrap_or_else(|| Node::document_fragment(Vec::new())),
            );
        }
    }

    if is_iframe {
        let context = scope.get_current_context();
        let global = context.global(scope);
        if let Some(document_value) = global.get(scope, v8_str(scope, "document").into()) {
            obj.set(
                scope,
                v8_str(scope, "contentDocument").into(),
                document_value,
            );
        }
        obj.set(scope, v8_str(scope, "contentWindow").into(), global.into());
    }

    if let Some(content) = template_content {
        // Persist so later innerHTML writes land in the same fragment this
        // JS `content` object wraps (script-created templates start empty).
        if let Node::Element(el) = &mut *node.borrow_mut()
            && el.template_contents.is_none()
        {
            el.template_contents = Some(content.clone());
        }
        crate::dom::set_parent(&content, &node);
        let content_obj = create_js_node(scope, content, registry, _document);
        // Script-created/template-parsed content fragments bypass
        // document.createDocumentFragment and cloneNode, so explicitly pass
        // them through the lifecycle owner tracker as well.
        // A template's own content is the pristine stamping source, never a
        // render root: flag it so the owner tracker / shadow adoption skip it
        // (otherwise the first host to be upgraded adopts it as its shadow
        // root and every stamp then pollutes the template itself).
        let flag_key = v8_str(scope, "__aurora_template_content__");
        let flag_val = v8::Boolean::new(scope, true);
        content_obj.create_data_property(scope, flag_key.into(), flag_val.into());
        call_global_hook(scope, "__aurora_track_fragment__", content_obj);
        obj.set(scope, v8_str(scope, "content").into(), content_obj.into());
    }

    registry.store_js_wrapper(scope, node_id, obj);

    // JS-side decoration hooks, installed by the bootstrap polyfills. Called
    // after store_js_wrapper so re-entrant lookups resolve to this wrapper.
    if node_type(&node) == 1 {
        call_global_hook(scope, "__aurora_decorate_element__", obj);
    }
    if is_canvas {
        call_global_hook(scope, "__aurora_install_canvas__", obj);
    }
    if is_media {
        call_global_hook(scope, "__aurora_install_media_element__", obj);
    }
    // Let the custom-elements registry track/upgrade dash-named elements.
    // Inert `<template>` contents must never be upgraded before cloning.
    if is_custom_element && !mutation::is_in_template_contents(&node) {
        call_global_hook(scope, "__aurora_track_custom_element__", obj);
    }

    obj
}

pub(super) fn call_global_hook(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    arg: v8::Local<v8::Object>,
) {
    let context = scope.get_current_context();
    let global = context.global(scope);
    if let Some(hook) = super::internals::hook(scope, name) {
        let _ = hook.call(scope, global.into(), &[arg.into()]);
    }
}

fn data_attr_to_dataset_key(name: &str) -> Option<String> {
    let raw = name.strip_prefix("data-")?;
    if raw.is_empty() {
        return None;
    }
    let mut key = String::new();
    let mut uppercase_next = false;
    for ch in raw.chars() {
        if ch == '-' {
            uppercase_next = true;
        } else if uppercase_next {
            key.extend(ch.to_uppercase());
            uppercase_next = false;
        } else {
            key.push(ch);
        }
    }
    Some(key)
}

/// The engine-only bridges the polyfills use on node wrappers, on the
/// private `__aurora` object: called with the wrapper as `this`.
pub(super) fn install_internals(scope: &mut v8::PinScope<'_, '_>) {
    use crate::js_v8::internals::set_fn;
    set_fn(scope, "__aurora_metric__", geometry::get_layout_metric);
    set_fn(scope, "__aurora_box_sizes__", geometry::get_box_sizes);
    set_fn(scope, "__aurora_style_of__", style_of);
    #[cfg(test)]
    set_fn(scope, "__aurora_node_id__", node_id_of);
}

/// Tests: the registry id of the node `this` wraps.
#[cfg(test)]
fn node_id_of(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(id) = templates::node_id(scope, args.this()) {
        retval.set(v8::Integer::new_from_unsigned(scope, id).into());
    }
}

/// The element's native `CSSStyleDeclaration`, if it has one.
fn style_of(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let object = args.this();
    let key = identity::private_key(scope, identity::STYLE);
    if let Some(style) = object.get_private(scope, key)
        && style.is_object()
    {
        retval.set(style);
    }
}
