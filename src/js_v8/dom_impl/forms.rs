//! Forms: which controls are in one, submitting it and resetting it.
//! <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html>

use std::rc::Rc;

use super::controls::{input_type, is_input_checked, show_default_checked};
use super::focus::dispatch_trusted_event;
use super::hyperlink::document_base_url;
use super::{Dom, Scope, attribute, descendant_elements, document, html_name};
use crate::dom::{NodeKind, NodePtr};
use crate::js_v8::bindings::{Error, Fallible, HTMLFormElementMembers};
use crate::js_v8::collections::{Collection, View};
use crate::js_v8::form_associated::{self, is_actually_disabled};
use crate::js_v8::node_create::{create_js_node, parent_of, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{editing, selectors, tree::mutation};

fn ancestors(node: &NodePtr) -> impl Iterator<Item = NodePtr> {
    std::iter::successors(parent_of(node), parent_of)
}

fn root(node: &NodePtr) -> NodePtr {
    ancestors(node).last().unwrap_or_else(|| node.clone())
}

/// The form a control belongs to: the one its `form` attribute names in the
/// document, or else the nearest around it.
pub(in crate::js_v8) fn form_owner(node: &NodePtr) -> Option<NodePtr> {
    if let Some(id) = attribute(node, "form") {
        let root = root(node);
        if root.kind() == NodeKind::Document {
            return selectors::query::find_by_id(&root, &id).filter(|found| found.is_tag("form"));
        }
    }
    ancestors(node).find(|ancestor| ancestor.is_tag("form"))
}

/// The elements that belong to the form, in tree order.
fn controls(form: &NodePtr) -> Vec<NodePtr> {
    let mut all = Vec::new();
    descendant_elements(&root(form), &mut all);
    all.retain(|element| {
        matches!(
            &*html_name(element),
            "button" | "fieldset" | "input" | "object" | "output" | "select" | "textarea"
        ) && form_owner(element).as_ref() == Some(form)
    });
    all
}

/// <https://html.spec.whatwg.org/multipage/forms.html#dom-form-elements>:
/// for historical reasons without image buttons.
pub(in crate::js_v8) fn listed_elements(form: &NodePtr) -> Vec<NodePtr> {
    let mut controls = controls(form);
    controls.retain(|control| !(control.is_tag("input") && input_type(control) == "image"));
    controls
}

pub(super) fn is_submit_button(node: &NodePtr) -> bool {
    let kind = attribute(node, "type").map(|t| t.to_ascii_lowercase());
    match &*html_name(node) {
        "button" => !matches!(kind.as_deref(), Some("reset" | "button")),
        "input" => matches!(kind.as_deref(), Some("submit" | "image")),
        _ => false,
    }
}

pub(super) fn is_reset_button(node: &NodePtr) -> bool {
    matches!(&*html_name(node), "button" | "input") && input_type(node) == "reset"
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
    let mut entries = Vec::new();
    for control in controls(form) {
        let Some(name) = attribute(&control, "name").filter(|n| !n.is_empty()) else {
            continue;
        };
        if is_actually_disabled(&control) {
            continue;
        }
        let submitted = || {
            let is_submitter = submitter.is_some_and(|submitter| *submitter == control);
            is_submitter.then(|| attribute(&control, "value").unwrap_or_default())
        };
        let value = match &*html_name(&control) {
            "input" => match input_type(&control).as_str() {
                "submit" | "image" | "button" | "reset" | "file" => submitted(),
                "checkbox" | "radio" => is_input_checked(registry, &control)
                    .then(|| attribute(&control, "value").unwrap_or_else(|| "on".into())),
                _ => Some(editing::value(registry, &control)),
            },
            "textarea" => Some(editing::value(registry, &control)),
            "select" => {
                let mut options = Vec::new();
                descendant_elements(&control, &mut options);
                options.retain(|o| o.is_tag("option"));
                options
                    .iter()
                    .find(|o| attribute(o, "selected").is_some())
                    .or(options.first())
                    .map(|o| attribute(o, "value").unwrap_or_else(|| mutation::collect_text(o)))
            }
            "button" => submitted(),
            _ => None,
        };
        entries.extend(value.map(|value| (name, value)));
    }
    entries
}

/// Fires an event at the form that can be cancelled. Returns whether it
/// wasn't.
fn fire(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    form: &NodePtr,
    (interface, kind): (&str, &str),
    submitter: Option<&NodePtr>,
) -> bool {
    let init = v8::Object::new(scope);
    for name in ["bubbles", "cancelable"] {
        let name = v8_str(scope, name);
        let yes = v8::Boolean::new(scope, true);
        init.set(scope, name.into(), yes.into());
    }
    if let Some(submitter) = submitter {
        let document = document(registry, form);
        let name = v8_str(scope, "submitter");
        let submitter = create_js_node(scope, submitter.clone(), registry, &document);
        init.set(scope, name.into(), submitter.into());
    }
    dispatch_trusted_event(scope, registry, form, interface, kind, init)
}

/// The user submits the form, or script as if it were the user: the page can
/// cancel it.
pub(super) fn submit_form(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    form: &NodePtr,
    submitter: Option<&NodePtr>,
) {
    if fire(scope, registry, form, ("SubmitEvent", "submit"), submitter) {
        send(scope, registry, form, submitter);
    }
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#concept-form-submit>,
/// simplified: navigates a GET form to its action with the fields as the
/// query. POST forms are not supported yet.
fn send(scope: Scope, registry: &NodeRegistry, form: &NodePtr, submitter: Option<&NodePtr>) {
    if !mutation::is_connected_to(&document(registry, form), form) {
        return;
    }
    let method = method_of(form);
    if method != "get" {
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
/// Enter in a text field submits its form, as its first button would.
pub(in crate::js_v8) fn implicit_submission(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    field: &NodePtr,
) {
    let Some(form) = form_owner(field) else {
        return;
    };
    let default_button = controls(&form).into_iter().find(is_submit_button);
    if !default_button.as_ref().is_some_and(is_actually_disabled) {
        submit_form(scope, registry, &form, default_button.as_ref());
    }
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#concept-form-reset>
pub(super) fn reset_form(scope: Scope, registry: &Rc<NodeRegistry>, form: &NodePtr) {
    if !fire(scope, registry, form, ("Event", "reset"), None) {
        return;
    }
    for control in controls(form) {
        match &*html_name(&control) {
            "input" if matches!(input_type(&control).as_str(), "checkbox" | "radio") => {
                show_default_checked(registry, &control);
            }
            "input" | "textarea" => editing::reset(registry, &control),
            _ => {}
        }
    }
    form_associated::enqueue_reset_reactions(registry, form);
}

fn method_of(form: &NodePtr) -> String {
    super::reflect::enumerated(form, "method", &["get", "post", "dialog"], "get")
}

fn enctype_of(form: &NodePtr) -> String {
    const URLENCODED: &str = "application/x-www-form-urlencoded";
    let known = [URLENCODED, "multipart/form-data", "text/plain"];
    super::reflect::enumerated(form, "enctype", &known, URLENCODED)
}

impl HTMLFormElementMembers for Dom {
    reflect_string!(name, set_name, "name");
    reflect_string!(accept_charset, set_accept_charset, "accept-charset");
    reflect_string!(target, set_target, "target");
    reflect_bool!(no_validate, set_no_validate, "novalidate");
    reflect_enumerated!(method, set_method, "method", method_of);
    reflect_enumerated!(enctype, set_enctype, "enctype", enctype_of);
    reflect_enumerated!(encoding, set_encoding, "enctype", enctype_of);
    reflect_enumerated!(autocomplete, set_autocomplete, "autocomplete", |form| {
        super::reflect::enumerated(form, "autocomplete", &["on", "off"], "on")
    });

    /// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#dom-fs-action>:
    /// the document's URL without one.
    fn action(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        if attribute(this, "action").is_none_or(|action| action.is_empty()) {
            let url = document_base_url(scope);
            return Ok(url.map(String::from).unwrap_or_default());
        }
        Ok(super::resources::url_attribute(scope, this, "action"))
    }

    fn set_action(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        super::set_attribute(registry, this, "action", &value);
        Ok(())
    }

    fn elements(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::FormControls, this))
    }

    fn length(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(listed_elements(this).len() as u32)
    }

    /// Script submits the form itself, so that there is no event.
    fn submit(scope: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<()> {
        send(scope, registry, this, None);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/forms.html#dom-form-requestsubmit>
    fn request_submit(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        submitter: Option<NodePtr>,
    ) -> Fallible<()> {
        if let Some(submitter) = &submitter {
            if !is_submit_button(submitter) {
                let message = "The specified element is not a submit button.";
                return Err(Error::Type(message.into()));
            }
            if form_owner(submitter).as_ref() != Some(this) {
                return Err(Error::Dom {
                    name: "NotFoundError",
                    message: "The specified element is not owned by this form element.".into(),
                });
            }
        }
        submit_form(scope, registry, this, submitter.as_ref());
        Ok(())
    }

    fn reset(scope: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<()> {
        reset_form(scope, registry, this);
        Ok(())
    }
}
