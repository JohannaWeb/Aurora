use super::forms::form_owner;
use super::{Dom, Scope};
use super::{attribute, descendant_elements, document, set_attribute, set_boolean_attribute};
use crate::dom::{NodePtr, edit};
use crate::js_v8::bindings::{Fallible, HTMLInputElementMembers, HTMLTextAreaElementMembers};
use crate::js_v8::editing::{self, selection};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;
use std::rc::Rc;

/// Current checked state of a checkbox/radio `<input>`, falling back to the
/// `checked` attribute while clean.
pub(in crate::js_v8) fn is_input_checked(registry: &NodeRegistry, node: &NodePtr) -> bool {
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
/// shows the state.
pub(super) fn set_input_checked(registry: &Rc<NodeRegistry>, node: &NodePtr, checked: bool) {
    let id = registry.register(node.clone());
    registry.input_checked.borrow_mut().insert(id, checked);
    if checked
        && input_type(node) == "radio"
        && let Some(name) = attribute(node, "name").filter(|n| !n.is_empty())
    {
        let radio_form = form_owner(node);
        let root = radio_form
            .clone()
            .unwrap_or_else(|| document(registry, node));
        let mut candidates = Vec::new();
        descendant_elements(&root, &mut candidates);
        for other in candidates {
            if other == *node {
                continue;
            }
            let same_group = match (&radio_form, form_owner(&other)) {
                (Some(a), Some(b)) => *a == b,
                (None, None) => true,
                _ => false,
            };
            if other.is_tag("input")
                && input_type(&other) == "radio"
                && attribute(&other, "name").as_deref() == Some(name.as_str())
                && same_group
            {
                let other_id = registry.register(other.clone());
                registry.input_checked.borrow_mut().insert(other_id, false);
                edit::show_checked(&other, false);
                registry.mark_layout_dirty(&other);
            }
        }
    }
    edit::show_checked(node, checked);
    registry.mark_layout_dirty(node);
}

/// Shows again what was clicked or set by script, after a change to an
/// attribute has made the control follow its markup.
pub(in crate::js_v8) fn show_checked_again(registry: &NodeRegistry, node: &NodePtr) {
    let id = registry.register(node.clone());
    let checked = registry.input_checked.borrow().get(&id).copied();
    if let Some(checked) = checked {
        edit::show_checked(node, checked);
    }
}

/// Back to what the markup says about a checkbox or radio.
pub(super) fn show_default_checked(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let id = registry.register(node.clone());
    if registry.input_checked.borrow_mut().remove(&id).is_none() {
        return;
    }
    edit::show_checked(node, attribute(node, "checked").is_some());
    registry.mark_layout_dirty(node);
}

/// The members that `<input>` and `<textarea>` share for the selected text.
/// `$get` and `$set` convert the values, which are never null in a textarea.
macro_rules! text_selection {
    ($number:ty, $string:ty, $get:expr, $set:expr) => {
        fn select(scope: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<()> {
            selection::select_all(scope, registry, this);
            // As in Chrome, and as pages expect that copy what they select.
            super::focus::focus_element(scope, registry, this);
            Ok(())
        }

        fn selection_start(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
        ) -> Fallible<$number> {
            Ok($get(selection::start(registry, this)))
        }

        fn set_selection_start(
            scope: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: $number,
        ) -> Fallible<()> {
            selection::set_start(scope, registry, this, $set(value))
        }

        fn selection_end(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
        ) -> Fallible<$number> {
            Ok($get(selection::end(registry, this)))
        }

        fn set_selection_end(
            scope: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: $number,
        ) -> Fallible<()> {
            selection::set_end(scope, registry, this, $set(value))
        }

        fn selection_direction(
            _: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
        ) -> Fallible<$string> {
            Ok($get(selection::direction_name(registry, this)))
        }

        fn set_selection_direction(
            scope: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            value: $string,
        ) -> Fallible<()> {
            selection::set_direction(scope, registry, this, $set(value))
        }

        fn set_range_text(
            scope: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            replacement: String,
            start: Option<u32>,
            end: Option<u32>,
            mode: String,
        ) -> Fallible<()> {
            let range = (start, end);
            selection::set_range_text(scope, registry, this, &replacement, range, &mode)
        }

        fn set_selection_range(
            scope: Scope,
            registry: &Rc<NodeRegistry>,
            this: &NodePtr,
            start: Option<u32>,
            end: Option<u32>,
            direction: Option<String>,
        ) -> Fallible<()> {
            selection::set_range(scope, registry, this, (start, end), direction)
        }
    };
}

/// The other members that both have.
macro_rules! text_control {
    () => {
        reflect_string!(name, set_name, "name");
        reflect_string!(autocomplete, set_autocomplete, "autocomplete");
        reflect_string!(placeholder, set_placeholder, "placeholder");
        reflect_bool!(disabled, set_disabled, "disabled");
        reflect_bool!(read_only, set_read_only, "readonly");
        reflect_bool!(required, set_required, "required");
        reflect_length!(max_length, set_max_length, "maxlength");
        reflect_length!(min_length, set_min_length, "minlength");
        form_member!();
    };
}

impl HTMLInputElementMembers for Dom {
    text_control!();
    reflect_string!(accept, set_accept, "accept");
    reflect_string!(alt, set_alt, "alt");
    reflect_string!(max, set_max, "max");
    reflect_string!(min, set_min, "min");
    reflect_string!(pattern, set_pattern, "pattern");
    reflect_string!(step, set_step, "step");
    reflect_bool!(multiple, set_multiple, "multiple");
    reflect_size!(size, set_size, "size", 20);

    text_selection!(
        Option<u32>,
        Option<String>,
        std::convert::identity,
        std::convert::identity
    );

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
        Ok(editing::value(registry, this))
    }

    fn set_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        editing::set_value(registry, this, value);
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
    text_control!();
    reflect_string!(wrap, set_wrap, "wrap");
    reflect_size!(cols, set_cols, "cols", 20);
    reflect_size!(rows, set_rows, "rows", 2);
    text_selection!(u32, String, Option::unwrap_or_default, Some);

    fn text_length(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(editing::value(registry, this).encode_utf16().count() as u32)
    }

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
        Ok(editing::value(registry, this))
    }

    fn set_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        editing::set_value(registry, this, value);
        Ok(())
    }
}
