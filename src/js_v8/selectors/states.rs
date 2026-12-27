//! The pseudo-classes that depend on the state of the page:
//! <https://html.spec.whatwg.org/multipage/semantics-other.html#pseudo-classes>.

use std::rc::Rc;

use style::selector_parser::NonTSPseudoClass;

use crate::dom::{ElementNode, Node, NodePtr, parent_ptr};
use crate::js_v8::dom_impl::{input_value, is_input_checked, is_text_control};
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
                && read(node, |el| el.attributes.contains_key("placeholder"))
                && input_value(registry, node).is_empty()
        }
        NonTSPseudoClass::Open => read(node, |el| {
            matches!(el.tag_name.as_str(), "details" | "dialog")
                && el.attributes.contains_key("open")
        }),
        // How the element got the focus is not known.
        NonTSPseudoClass::Focus | NonTSPseudoClass::FocusVisible => {
            let focused = registry.focused.borrow();
            focused.as_ref().is_some_and(|it| Rc::ptr_eq(it, node))
        }
        NonTSPseudoClass::FocusWithin => {
            // Through shadow roots, whose parent is their host
            let mut current = registry.focused.borrow().clone();
            while let Some(inner) = current {
                if Rc::ptr_eq(&inner, node) {
                    return true;
                }
                current = parent_ptr(&inner);
            }
            false
        }
        NonTSPseudoClass::Hover => pointer(registry, node).0,
        NonTSPseudoClass::Active => pointer(registry, node).1,
        _ => false,
    }
}

fn read<R: Default>(node: &NodePtr, read: impl FnOnce(&ElementNode) -> R) -> R {
    match &*node.borrow() {
        Node::Element(el) => read(el),
        _ => R::default(),
    }
}

/// Whether the pointer is over the element, and whether it is pressed there.
fn pointer(registry: &NodeRegistry, node: &NodePtr) -> (bool, bool) {
    registry
        .render_document()
        .map_or((false, false), |document| document.borrow().pointer(node))
}

fn is_checked(registry: &NodeRegistry, node: &NodePtr) -> bool {
    let (is_box, is_selected_option) = read(node, |el| {
        let kind = el.attributes.get("type").map_or("", String::as_str);
        let is_box = kind.eq_ignore_ascii_case("checkbox") || kind.eq_ignore_ascii_case("radio");
        (
            el.tag_name == "input" && is_box,
            el.tag_name == "option" && el.attributes.contains_key("selected"),
        )
    });
    is_selected_option || (is_box && is_input_checked(registry, node))
}

/// `None` for elements that cannot be disabled.
fn is_disabled(node: &NodePtr) -> Option<bool> {
    let (tag, disabled) = read(node, |el| {
        (el.tag_name.clone(), el.attributes.contains_key("disabled"))
    });
    match tag.as_str() {
        "button" | "input" | "select" | "textarea" | "fieldset" => Some(is_actually_disabled(node)),
        "optgroup" => Some(disabled),
        "option" => {
            let group = parent_ptr(node).filter(|_| !disabled);
            let in_disabled_group = group.is_some_and(|parent| {
                read(&parent, |el| {
                    el.tag_name == "optgroup" && el.attributes.contains_key("disabled")
                })
            });
            Some(disabled || in_disabled_group)
        }
        _ => None,
    }
}

/// `None` for elements that cannot be required.
fn is_required(node: &NodePtr) -> Option<bool> {
    read(node, |el| {
        matches!(el.tag_name.as_str(), "input" | "select" | "textarea")
            .then(|| el.attributes.contains_key("required"))
    })
}

/// Whether the user can change the element's text.
fn is_editable(node: &NodePtr) -> bool {
    if is_text_control(node) {
        return !is_actually_disabled(node)
            && !read(node, |el| el.attributes.contains_key("readonly"));
    }
    let mut current = Some(node.clone());
    while let Some(element) = current {
        let editable = read(&element, |el| el.attributes.get("contenteditable").cloned());
        match editable.map(|value| value.to_ascii_lowercase()).as_deref() {
            Some("" | "true" | "plaintext-only") => return true,
            Some("false") => return false,
            _ => current = parent_ptr(&element),
        }
    }
    false
}
