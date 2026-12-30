//! The pseudo-classes that depend on the state of the page:
//! <https://html.spec.whatwg.org/multipage/semantics-other.html#pseudo-classes>.

use style::selector_parser::NonTSPseudoClass;

use crate::dom::NodePtr;
use crate::js_v8::dom_impl::is_input_checked;
use crate::js_v8::editing::{self, is_text_control};
use crate::js_v8::form_associated::is_actually_disabled;
use crate::js_v8::registry::NodeRegistry;

pub(super) fn matches(
    registry: &NodeRegistry,
    node: &NodePtr,
    pseudo_class: &NonTSPseudoClass,
) -> bool {
    match pseudo_class {
        NonTSPseudoClass::Checked => is_checked(registry, node),
        NonTSPseudoClass::Disabled => is_disabled(node) == Some(true),
        NonTSPseudoClass::Enabled => is_disabled(node) == Some(false),
        NonTSPseudoClass::Required => is_required(node) == Some(true),
        NonTSPseudoClass::Optional => is_required(node) == Some(false),
        NonTSPseudoClass::ReadWrite => is_editable(node),
        NonTSPseudoClass::ReadOnly => !is_editable(node),
        NonTSPseudoClass::PlaceholderShown => {
            is_text_control(node)
                && node.has_attribute("placeholder")
                && editing::value(registry, node).is_empty()
        }
        NonTSPseudoClass::Open => {
            (node.is_tag("details") || node.is_tag("dialog")) && node.has_attribute("open")
        }
        // How the element got the focus is not known.
        NonTSPseudoClass::Focus | NonTSPseudoClass::FocusVisible => {
            let focused = registry.focused.borrow();
            focused.as_ref().is_some_and(|it| it == node)
        }
        NonTSPseudoClass::FocusWithin => {
            // Through shadow roots, whose parent is their host
            let mut current = registry.focused.borrow().clone();
            while let Some(inner) = current {
                if inner == *node {
                    return true;
                }
                current = inner.parent();
            }
            false
        }
        NonTSPseudoClass::Hover => pointer(registry, node).0,
        NonTSPseudoClass::Active => pointer(registry, node).1,
        _ => false,
    }
}

/// Whether the pointer is over the element, and whether it is pressed there.
fn pointer(registry: &NodeRegistry, node: &NodePtr) -> (bool, bool) {
    registry
        .render_document()
        .map_or((false, false), |document| document.borrow().pointer(node))
}

fn is_checked(registry: &NodeRegistry, node: &NodePtr) -> bool {
    if node.is_tag("option") {
        return node.has_attribute("selected");
    }
    let kind = node.attribute("type").unwrap_or_default();
    let is_box = kind.eq_ignore_ascii_case("checkbox") || kind.eq_ignore_ascii_case("radio");
    node.is_tag("input") && is_box && is_input_checked(registry, node)
}

/// `None` for elements that cannot be disabled.
fn is_disabled(node: &NodePtr) -> Option<bool> {
    let disabled = node.has_attribute("disabled");
    match &*node.html_name()? {
        "button" | "input" | "select" | "textarea" | "fieldset" => Some(is_actually_disabled(node)),
        "optgroup" => Some(disabled),
        "option" => {
            let group = node.parent().filter(|_| !disabled);
            let in_disabled_group =
                group.is_some_and(|it| it.is_tag("optgroup") && it.has_attribute("disabled"));
            Some(disabled || in_disabled_group)
        }
        _ => None,
    }
}

/// `None` for elements that cannot be required.
fn is_required(node: &NodePtr) -> Option<bool> {
    ["input", "select", "textarea"]
        .iter()
        .any(|name| node.is_tag(name))
        .then(|| node.has_attribute("required"))
}

/// Whether the user can change the element's text.
fn is_editable(node: &NodePtr) -> bool {
    if is_text_control(node) {
        return !is_actually_disabled(node) && !node.has_attribute("readonly");
    }
    let mut current = Some(node.clone());
    while let Some(element) = current {
        let editable = element.attribute("contenteditable");
        match editable.map(|value| value.to_ascii_lowercase()).as_deref() {
            Some("" | "true" | "plaintext-only") => return true,
            Some("false") => return false,
            _ => current = element.parent(),
        }
    }
    false
}
