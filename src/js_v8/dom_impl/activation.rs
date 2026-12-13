use super::controls::{
    input_type, input_value, is_input_checked, is_text_control, set_input_checked,
};
use super::focus::fire_simple_event;
use super::focus::{is_focusable, set_focus};
use super::hyperlink::document_base_url;
use super::{Scope, descendant_elements};
use super::{attribute, document, local_name};
use crate::dom::NodePtr;
use crate::js_v8::node_create::{create_js_node, parent_of, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{location, selectors, tree::mutation};
use std::rc::Rc;

// --- Navigation and form submission -----------------------------------------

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

pub(super) fn form_owner(registry: &NodeRegistry, node: &NodePtr) -> Option<NodePtr> {
    let document = document(registry, node);
    let mut current = parent_of(registry, &document, node);
    while let Some(candidate) = current {
        if local_name(&candidate) == "form" {
            return Some(candidate);
        }
        current = parent_of(registry, &document, &candidate);
    }
    None
}

fn is_submit_button(node: &NodePtr) -> bool {
    let kind = attribute(node, "type").map(|t| t.to_ascii_lowercase());
    match local_name(node).as_str() {
        "button" => matches!(kind.as_deref(), None | Some("submit") | Some("")),
        "input" => matches!(kind.as_deref(), Some("submit") | Some("image")),
        _ => false,
    }
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#constructing-the-form-data-set>,
/// for the controls Aurora has: named, enabled inputs (text-like, hidden,
/// checked checkboxes and radios), textareas, selects (the first selected
/// option, else the first option) and the submitter.
fn form_entries(
    registry: &NodeRegistry,
    form: &NodePtr,
    submitter: Option<&NodePtr>,
) -> Vec<(String, String)> {
    let mut controls = Vec::new();
    descendant_elements(form, &mut controls);
    let mut entries = Vec::new();
    for control in controls {
        let Some(name) = attribute(&control, "name").filter(|n| !n.is_empty()) else {
            continue;
        };
        if attribute(&control, "disabled").is_some() {
            continue;
        }
        let kind = attribute(&control, "type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let value = match local_name(&control).as_str() {
            "input" => match kind.as_str() {
                "submit" | "image" | "button" | "reset" | "file" => {
                    if submitter.is_some_and(|s| Rc::ptr_eq(s, &control)) {
                        Some(attribute(&control, "value").unwrap_or_default())
                    } else {
                        None
                    }
                }
                "checkbox" | "radio" => is_input_checked(registry, &control)
                    .then(|| attribute(&control, "value").unwrap_or_else(|| "on".into())),
                _ => Some(input_value(registry, &control)),
            },
            "textarea" => Some(input_value(registry, &control)),
            "select" => {
                let mut options = Vec::new();
                descendant_elements(&control, &mut options);
                options.retain(|o| local_name(o) == "option");
                options
                    .iter()
                    .find(|o| attribute(o, "selected").is_some())
                    .or(options.first())
                    .map(|o| attribute(o, "value").unwrap_or_else(|| mutation::collect_text(o)))
            }
            "button" if submitter.is_some_and(|s| Rc::ptr_eq(s, &control)) => {
                Some(attribute(&control, "value").unwrap_or_default())
            }
            _ => None,
        };
        if let Some(value) = value {
            entries.push((name, value));
        }
    }
    entries
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#concept-form-submit>,
/// simplified: fires a trusted `submit` at the form and, if it was not
/// cancelled, navigates a GET form to its action with the fields as the
/// query. POST forms are not supported yet.
fn submit_form(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    form: &NodePtr,
    submitter: Option<&NodePtr>,
) {
    let document = document(registry, form);
    let wrapper = create_js_node(scope, form.clone(), registry, &document);
    let global = scope.get_current_context().global(scope);
    let key = v8_str(scope, "SubmitEvent");
    let constructor = global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok());
    if let Some(constructor) = constructor {
        let init = v8::Object::new(scope);
        for (name, value) in [("bubbles", true), ("cancelable", true)] {
            let key = v8_str(scope, name);
            let value = v8::Boolean::new(scope, value);
            init.set(scope, key.into(), value.into());
        }
        let submitter_value: v8::Local<v8::Value> = match submitter {
            Some(node) => create_js_node(scope, node.clone(), registry, &document).into(),
            None => v8::null(scope).into(),
        };
        let event_type = v8_str(scope, "submit");
        if let Some(event) = constructor.new_instance(scope, &[event_type.into(), init.into()]) {
            for (name, value) in [
                ("isTrusted", v8::Boolean::new(scope, true).into()),
                ("submitter", submitter_value),
            ] {
                let key = v8_str(scope, name);
                event.set(scope, key.into(), value);
            }
            let key = v8_str(scope, "dispatchEvent");
            let dispatch = wrapper
                .get(scope, key.into())
                .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok());
            let allowed = dispatch
                .and_then(|dispatch| dispatch.call(scope, wrapper.into(), &[event.into()]))
                .is_some_and(|result| result.boolean_value(scope));
            if !allowed {
                return;
            }
        }
    }
    let method = attribute(form, "method")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if method == "post" || method == "dialog" {
        log::warn!(target: "aurora::forms", "{method} form submission is not supported yet");
        return;
    }
    let action = attribute(form, "action").filter(|a| !a.trim().is_empty());
    let base = document_base_url(scope);
    let target = match (&action, &base) {
        (Some(action), Some(base)) => base.join(action.trim()).ok(),
        (Some(action), None) => url::Url::parse(action.trim()).ok(),
        (None, base) => base.clone(),
    };
    let Some(mut target) = target else { return };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form_entries(registry, form, submitter))
        .finish();
    target.set_query(Some(&query));
    target.set_fragment(None);
    *registry.pending_navigation.borrow_mut() = Some(target.into());
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#implicit-submission>:
/// Enter in a text field submits its form.
pub(in crate::js_v8) fn implicit_submission(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    field: &NodePtr,
) {
    let Some(form) = form_owner(registry, field) else {
        return;
    };
    let mut controls = Vec::new();
    descendant_elements(&form, &mut controls);
    let default_button = controls.into_iter().find(is_submit_button);
    submit_form(scope, registry, &form, default_button.as_ref());
}

fn activation_parent(
    registry: &NodeRegistry,
    document: &NodePtr,
    node: &NodePtr,
) -> Option<NodePtr> {
    use crate::dom::ShadowTreeBackend;
    parent_of(registry, document, node)
        .or_else(|| crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(node))
}

fn find_labeled_control(doc: &NodePtr, label: &NodePtr) -> Option<NodePtr> {
    if let Some(for_id) = attribute(label, "for").filter(|id| !id.is_empty()) {
        return selectors::query::find_by_id(doc, &for_id);
    }
    let mut descendants = Vec::new();
    descendant_elements(label, &mut descendants);
    descendants.into_iter().find(|el| {
        let tag = local_name(el);
        match tag.as_str() {
            "button" | "select" | "textarea" => true,
            "input" => input_type(el) != "hidden",
            _ => false,
        }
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
            .find(|el| local_name(el) == "a" && attribute(el, "name").as_deref() == Some(fragment))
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

fn activate_inner(scope: Scope, registry: &Rc<NodeRegistry>, target: &NodePtr, allow_label: bool) {
    let doc = document(registry, target);
    let mut current = Some(target.clone());
    while let Some(candidate) = current {
        let tag = local_name(&candidate);
        if matches!(tag.as_str(), "button" | "input" | "select" | "textarea")
            && attribute(&candidate, "disabled").is_some()
        {
            return;
        }
        if is_submit_button(&candidate) {
            if let Some(form) = form_owner(registry, &candidate) {
                submit_form(scope, registry, &form, Some(&candidate));
            }
            return;
        }
        if tag == "input" {
            let kind = input_type(&candidate);
            if kind == "checkbox" {
                let next = !is_input_checked(registry, &candidate);
                set_input_checked(registry, &candidate, next);
                fire_simple_event(scope, registry, &candidate, "input", true);
                fire_simple_event(scope, registry, &candidate, "change", true);
                return;
            }
            if kind == "radio" {
                if !is_input_checked(registry, &candidate) {
                    set_input_checked(registry, &candidate, true);
                    fire_simple_event(scope, registry, &candidate, "input", true);
                    fire_simple_event(scope, registry, &candidate, "change", true);
                }
                return;
            }
        }
        if allow_label && tag == "label" {
            if let Some(control) = find_labeled_control(&doc, &candidate)
                && attribute(&control, "disabled").is_none()
            {
                if is_focusable(&control) {
                    set_focus(scope, registry, Some(control.clone()));
                }
                if !is_text_control(&control) {
                    activate_inner(scope, registry, &control, false);
                }
            }
            return;
        }
        if matches!(tag.as_str(), "a" | "area")
            && let Some(href) = attribute(&candidate, "href")
        {
            activate_anchor(scope, registry, &doc, &href);
            return;
        }
        current = activation_parent(registry, &doc, &candidate);
    }
}

/// Default click activation behaviour after `click` was not cancelled:
/// walks inclusive ancestors for a submit button, checkbox/radio, label, or link.
pub(in crate::js_v8) fn activate(scope: Scope, registry: &Rc<NodeRegistry>, target: &NodePtr) {
    activate_inner(scope, registry, target, true);
}
