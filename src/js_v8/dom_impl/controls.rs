use super::activation::form_owner;
use super::{Dom, Scope};
use super::{
    attribute, descendant_elements, document, local_name, set_attribute, set_boolean_attribute,
};
use crate::dom::Node;
use crate::dom::NodePtr;
use crate::js_v8::bindings::{Fallible, HTMLInputElementMembers, HTMLTextAreaElementMembers};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;
use std::rc::Rc;

// --- Text input --------------------------------------------------------------
// <https://html.spec.whatwg.org/multipage/input.html#concept-fe-value>: an
// input's value starts as its `value` attribute and becomes independent once
// set or edited (the dirty value flag). Values are not sanitized per type yet.

/// `<input>` types whose value is edited as text, plus `<textarea>`.
pub(in crate::js_v8) fn is_text_control(node: &NodePtr) -> bool {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name.eq_ignore_ascii_case("input") => {
            let kind = el
                .attributes
                .get("type")
                .map(|t| t.to_ascii_lowercase())
                .unwrap_or_default();
            matches!(
                kind.as_str(),
                "" | "text" | "search" | "email" | "url" | "tel" | "password" | "number"
            )
        }
        Node::Element(el) if el.tag_name.eq_ignore_ascii_case("textarea") => true,
        _ => false,
    }
}

pub(super) fn input_value(registry: &NodeRegistry, node: &NodePtr) -> String {
    let id = registry.register(node.clone());
    if let Some(value) = registry.input_values.borrow().get(&id) {
        return value.clone();
    }
    if local_name(node) == "textarea" {
        return mutation::collect_text(node);
    }
    attribute(node, "value").unwrap_or_default()
}

/// Sets the input's value (marking it dirty) and shows it in the rendering.
fn set_input_value(registry: &NodeRegistry, node: &NodePtr, value: String) {
    let id = registry.register(node.clone());
    if let Some(render) = registry.render_document() {
        render.borrow_mut().show_text_input_value(node, &value);
    }
    registry.input_values.borrow_mut().insert(id, value);
    registry.mark_layout_dirty(node);
}

/// One editing operation from the keyboard on a focused text control:
/// `insertText` appends `data`, `deleteContentBackward` drops the last
/// character. Returns whether the value changed. There is no caret yet, so
/// edits happen at the end.
pub(in crate::js_v8) fn edit_text_input(
    registry: &NodeRegistry,
    node: &NodePtr,
    operation: &str,
    data: &str,
) -> bool {
    if !is_text_control(node) {
        return false;
    }
    let mut value = input_value(registry, node);
    match operation {
        "insertText" if !data.is_empty() => value.push_str(data),
        "deleteContentBackward" if value.pop().is_some() => {}
        _ => return false,
    }
    set_input_value(registry, node, value);
    true
}

/// Current checked state of a checkbox/radio `<input>`, falling back to the
/// `checked` attribute while clean.
pub(super) fn is_input_checked(registry: &NodeRegistry, node: &NodePtr) -> bool {
    let id = registry.register(node.clone());
    if let Some(&checked) = registry.input_checked.borrow().get(&id) {
        return checked;
    }
    attribute(node, "checked").is_some()
}

/// The `type` keywords of `<input>`.
const INPUT_TYPES: &[&str] = &[
    "hidden",
    "text",
    "search",
    "tel",
    "url",
    "email",
    "password",
    "date",
    "month",
    "week",
    "time",
    "datetime-local",
    "number",
    "range",
    "color",
    "checkbox",
    "radio",
    "file",
    "submit",
    "image",
    "reset",
    "button",
];

pub(super) fn input_type(node: &NodePtr) -> String {
    attribute(node, "type")
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Sets the dirty checkedness of a checkbox/radio `<input>`, unchecking
/// same-named radios in the same form (or document) when checking a radio, and
/// mirrors the state into Blitz so `:checked` styles redraw.
pub(super) fn set_input_checked(registry: &Rc<NodeRegistry>, node: &NodePtr, checked: bool) {
    let id = registry.register(node.clone());
    registry.input_checked.borrow_mut().insert(id, checked);
    if checked
        && input_type(node) == "radio"
        && let Some(name) = attribute(node, "name").filter(|n| !n.is_empty())
    {
        let radio_form = form_owner(registry, node);
        let root = radio_form
            .clone()
            .unwrap_or_else(|| document(registry, node));
        let mut candidates = Vec::new();
        descendant_elements(&root, &mut candidates);
        for other in candidates {
            if Rc::ptr_eq(&other, node) {
                continue;
            }
            let same_group = match (&radio_form, form_owner(registry, &other)) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, &b),
                (None, None) => true,
                _ => false,
            };
            if local_name(&other) == "input"
                && input_type(&other) == "radio"
                && attribute(&other, "name").as_deref() == Some(name.as_str())
                && same_group
            {
                let other_id = registry.register(other.clone());
                registry.input_checked.borrow_mut().insert(other_id, false);
                if let Some(render) = registry.render_document() {
                    render.borrow_mut().show_checkbox_checked(&other, false);
                }
                registry.mark_layout_dirty(&other);
            }
        }
    }
    if let Some(render) = registry.render_document() {
        render.borrow_mut().show_checkbox_checked(node, checked);
    }
    registry.mark_layout_dirty(node);
}

impl HTMLInputElementMembers for Dom {
    reflect_string!(name, set_name, "name");

    /// <https://html.spec.whatwg.org/multipage/input.html#attr-input-type>
    fn r#type(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(super::reflect::enumerated(
            this,
            "type",
            INPUT_TYPES,
            "text",
        ))
    }

    fn set_type(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "type", &value);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/input.html#dom-input-defaultvalue>
    fn default_value(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "value").unwrap_or_default())
    }

    fn set_default_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "value", &value);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/input.html#dom-input-value>
    fn value(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(input_value(registry, this))
    }

    fn set_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_input_value(registry, this, value);
        Ok(())
    }

    fn default_checked(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(attribute(this, "checked").is_some())
    }

    fn set_default_checked(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_boolean_attribute(registry, this, "checked", value);
        Ok(())
    }

    fn checked(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(is_input_checked(registry, this))
    }

    fn set_checked(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_input_checked(registry, this, value);
        Ok(())
    }
}

impl HTMLTextAreaElementMembers for Dom {
    reflect_string!(name, set_name, "name");

    fn default_value(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(mutation::collect_text(this))
    }

    fn set_default_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        text: String,
    ) -> Fallible<()> {
        mutation::apply_dom_mutation(
            registry,
            mutation::DomMutation::SetTextContent { node: this, text },
        );
        registry.mark_layout_dirty(this);
        Ok(())
    }

    fn value(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(input_value(registry, this))
    }

    fn set_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_input_value(registry, this, value);
        Ok(())
    }
}
