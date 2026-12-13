use crate::js_v8::templates::TemplateKind;

use super::accessors::{
    get_classlist, get_hidden, get_outer_html, get_shadow_host, get_text_content, set_hidden,
    set_text_content,
};
use super::adjacent::{insert_adjacent_element, insert_adjacent_html, insert_adjacent_text};
use super::attributes::get_attributes;
use super::geometry::{
    get_bounding_client_rect, get_box_sizes, get_client_rects, get_layout_metric,
};
use super::identity::v8_str;
use super::internals::{attach_internals, form_reset};
use super::shadow::attach_shadow;
use super::slots::{assigned_elements, assigned_nodes};

/// Members every wrapper of `kind` gets as own properties. Built once per
/// runtime; the callbacks find their node through the receiver.
pub(super) fn build_wrapper_template<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<'s, v8::ObjectTemplate>,
    kind: TemplateKind,
) {
    // --- Methods ---

    // Selector queries are on the ParentNode/Element/Document prototypes.

    // Mutation methods. Node's own (appendChild, insertBefore, removeChild,
    // replaceChild, cloneNode, hasChildNodes) are on Node.prototype.

    // Attribute methods are on Element.prototype (generated).

    // --- Accessors ---

    // Only registered engine shadow roots get the native own `host` accessor.
    // Installing it on every DocumentFragment shadows ShadyDOM's prototype
    // getter/constructor assignment and erases the logical host relationship it
    // is trying to expose.
    if kind == TemplateKind::ShadowRoot {
        install_readonly_accessor(scope, template, "host", get_shadow_host);
    }

    install_accessor(
        scope,
        template,
        "innerText",
        get_text_content,
        set_text_content,
    );
    install_readonly_accessor(scope, template, "outerHTML", get_outer_html);
    install_accessor(scope, template, "hidden", get_hidden, set_hidden);

    // classList
    install_readonly_accessor(scope, template, "classList", get_classlist);
    install_readonly_accessor(scope, template, "attributes", get_attributes);

    // Events: addEventListener/removeEventListener/dispatchEvent come from the
    // JS `EventTarget` prototype (installed below via the prototype chain), so
    // node listeners share one model with `window`/`document` and bubbling works.

    // Geometry and misc
    install_method(
        scope,
        template,
        "getBoundingClientRect",
        get_bounding_client_rect,
    );
    install_method(scope, template, "getClientRects", get_client_rects);
    // Native bridge to Blitz/Stylo layout (Phase 8.2). v8_post.js's metric
    // getters call this so `offsetWidth`/`clientWidth`/etc. report the real
    // rendered box size, falling back to their heuristic only when unlaid out.
    install_method(scope, template, "__aurora_metric__", get_layout_metric);
    install_method(scope, template, "__aurora_box_sizes__", get_box_sizes);
    install_method(scope, template, "insertAdjacentHTML", insert_adjacent_html);
    install_method(
        scope,
        template,
        "insertAdjacentElement",
        insert_adjacent_element,
    );
    install_method(scope, template, "insertAdjacentText", insert_adjacent_text);

    // Shadow DOM — attachShadow creates a distinct ShadowRoot fragment. Blitz
    // currently paints it through a native shadow container while JS keeps the
    // root separate from the host's light children.
    install_method(scope, template, "attachShadow", attach_shadow);
    install_method(scope, template, "attachInternals", attach_internals);
    install_method(scope, template, "reset", form_reset);

    if kind == TemplateKind::Slot {
        install_method(scope, template, "assignedNodes", assigned_nodes);
        install_method(scope, template, "assignedElements", assigned_elements);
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

pub(super) fn install_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::AccessorNameGetterCallback>,
    setter: impl v8::MapFnTo<v8::AccessorNameSetterCallback>,
) {
    template.set_accessor_with_configuration(
        v8_str(scope, name).into(),
        v8::AccessorConfiguration::new(getter).setter(setter),
    );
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
