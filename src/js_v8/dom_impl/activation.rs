use super::controls::{input_type, is_input_checked, set_input_checked};
use super::focus::fire_simple_event;
use super::focus::{is_focusable, set_focus};
use super::forms::{form_owner, is_reset_button, is_submit_button, reset_form, submit_form};
use super::hyperlink::document_base_url;
use super::{Scope, descendant_elements};
use super::{attribute, document, html_name};
use crate::dom::NodePtr;
use crate::js_v8::form_associated::is_actually_disabled;
use crate::js_v8::node_create::parent_of;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{location, selectors};
use std::rc::Rc;

/// Asks the window to navigate to `url`, resolved against the document's URL.
/// Returns whether it was a valid URL.
pub(in crate::js_v8) fn request_navigation(
    scope: Scope,
    registry: &NodeRegistry,
    url: &str,
) -> bool {
    let resolved = match document_base_url(scope) {
        Some(base) => base.join(url).ok(),
        None => url::Url::parse(url).ok(),
    };
    match resolved {
        Some(resolved) => {
            *registry.pending_navigation.borrow_mut() = Some(resolved.into());
            true
        }
        None => false,
    }
}

fn activation_parent(node: &NodePtr) -> Option<NodePtr> {
    parent_of(node).or_else(|| node.shadow_host())
}

pub(super) fn find_labeled_control(doc: &NodePtr, label: &NodePtr) -> Option<NodePtr> {
    if let Some(for_id) = attribute(label, "for").filter(|id| !id.is_empty()) {
        return selectors::query::find_by_id(doc, &for_id);
    }
    let mut descendants = Vec::new();
    descendant_elements(label, &mut descendants);
    descendants.into_iter().find(|el| match &*html_name(el) {
        "button" | "select" | "textarea" => true,
        "input" => input_type(el) != "hidden",
        _ => false,
    })
}

/// Scroll to the element `fragment` indicates, or the top.
pub(in crate::js_v8) fn scroll_to_document_fragment(registry: &NodeRegistry, fragment: &str) {
    let Some(doc) = registry.document.borrow().clone() else {
        return;
    };
    scroll_to_fragment(registry, &doc, fragment);
}

fn scroll_to_fragment(registry: &NodeRegistry, doc: &NodePtr, fragment: &str) {
    if fragment.is_empty() || fragment.eq_ignore_ascii_case("top") {
        registry.scroll_viewport_to(0.0, 0.0);
        return;
    }
    let target = selectors::query::find_by_id(doc, fragment).or_else(|| {
        let mut descendants = Vec::new();
        descendant_elements(doc, &mut descendants);
        descendants
            .into_iter()
            .find(|el| el.is_tag("a") && attribute(el, "name").as_deref() == Some(fragment))
    });
    let y = target
        .and_then(|node| registry.layout_metrics(&node))
        .map_or(0.0, |m| f64::from(m.y));
    registry.scroll_viewport_to(0.0, y);
}

fn same_document_except_fragment(base: &url::Url, target: &url::Url) -> bool {
    let mut a = base.clone();
    let mut b = target.clone();
    a.set_fragment(None);
    b.set_fragment(None);
    a == b
}

fn activate_anchor(scope: Scope, registry: &NodeRegistry, doc: &NodePtr, raw_href: &str) {
    let href = raw_href.trim();
    if href.len() >= 11 && href[..11].eq_ignore_ascii_case("javascript:") {
        return;
    }
    let base = document_base_url(scope);
    let resolved = match &base {
        Some(base) => base.join(href).ok(),
        None => url::Url::parse(href).ok(),
    };
    let Some(resolved) = resolved else {
        if let Some(fragment) = href.strip_prefix('#') {
            scroll_to_fragment(registry, doc, fragment);
        }
        return;
    };
    if base
        .as_ref()
        .is_some_and(|b| same_document_except_fragment(b, &resolved))
        && resolved.fragment().is_some()
    {
        location::navigate_to_fragment(scope, registry, resolved, false);
        return;
    }
    *registry.pending_navigation.borrow_mut() = Some(resolved.into());
}

fn is_form_control(node: &NodePtr) -> bool {
    matches!(
        &*html_name(node),
        "button" | "input" | "select" | "textarea"
    )
}

/// Whether `target` is in a disabled form control, which the user can't click.
/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#enabling-and-disabling-form-controls:-the-disabled-attribute>
pub(in crate::js_v8) fn is_in_disabled_control(target: &NodePtr) -> bool {
    let mut current = Some(target.clone());
    while let Some(node) = current {
        if is_form_control(&node) {
            return is_actually_disabled(&node);
        }
        current = activation_parent(&node);
    }
    false
}

/// What a click does to `node` itself, a control or a link. Returns whether it
/// has any such behaviour.
fn activate_element(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr) -> bool {
    // A listener of the click may have disabled the control since. That stops
    // all but checkboxes and radio buttons.
    let kind = node.is_tag("input").then(|| input_type(node));
    match kind.as_deref() {
        Some("checkbox") => {
            let next = !is_input_checked(registry, node);
            set_input_checked(registry, node, next);
            fire_simple_event(scope, registry, node, "input", true);
            fire_simple_event(scope, registry, node, "change", true);
            return true;
        }
        Some("radio") => {
            if !is_input_checked(registry, node) {
                set_input_checked(registry, node, true);
                fire_simple_event(scope, registry, node, "input", true);
                fire_simple_event(scope, registry, node, "change", true);
            }
            return true;
        }
        _ if is_form_control(node) && is_actually_disabled(node) => return true,
        _ => {}
    }
    let submits = is_submit_button(node);
    if submits || is_reset_button(node) {
        match form_owner(node) {
            Some(form) if submits => submit_form(scope, registry, &form, Some(node)),
            Some(form) => reset_form(scope, registry, &form),
            None => {}
        }
        return true;
    }
    match attribute(node, "href").filter(|_| node.is_link()) {
        Some(href) => {
            let doc = document(registry, node);
            activate_anchor(scope, registry, &doc, &href);
            true
        }
        None => false,
    }
}

fn activate_label(scope: Scope, registry: &Rc<NodeRegistry>, label: &NodePtr) {
    let control = find_labeled_control(&document(registry, label), label);
    let Some(control) = control.filter(|control| !is_actually_disabled(control)) else {
        return;
    };
    if is_focusable(&control) {
        set_focus(scope, registry, Some(control.clone()));
    }
    activate_element(scope, registry, &control);
}

/// Default click activation behaviour after `click` was not cancelled:
/// walks inclusive ancestors for a submit button, checkbox/radio, label, or link.
pub(in crate::js_v8) fn activate(scope: Scope, registry: &Rc<NodeRegistry>, target: &NodePtr) {
    let mut in_control = false;
    let mut current = Some(target.clone());
    while let Some(node) = current {
        if node.is_tag("label") {
            // A control in a label is clicked for itself.
            if !in_control {
                activate_label(scope, registry, &node);
            }
            return;
        }
        if activate_element(scope, registry, &node) {
            return;
        }
        in_control |= is_form_control(&node);
        current = activation_parent(&node);
    }
}
