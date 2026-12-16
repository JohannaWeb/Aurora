//! HTML's global attributes, ARIA reflection, `Element.slot` and
//! `Node.baseURI`.

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{
    ARIAMixinMembers, Error, Fallible, HTMLElementGlobalAttributesMembers,
};
use crate::js_v8::registry::NodeRegistry;

use super::reflect::enumerated;
use super::{Dom, Scope, attribute, local_name, set_attribute};

/// The `attr` value of `this` or its nearest ancestor element that has one.
fn inherited(this: &NodePtr, attr: &str) -> Option<String> {
    let mut node = Some(this.clone());
    while let Some(current) = node {
        if let Some(value) = attribute(&current, attr) {
            return Some(value.to_ascii_lowercase());
        }
        node = crate::dom::parent_ptr(&current);
    }
    None
}

impl HTMLElementGlobalAttributesMembers for Dom {
    reflect_string!(title, set_title, "title");
    reflect_string!(lang, set_lang, "lang");
    reflect_string!(access_key, set_access_key, "accesskey");
    reflect_string!(autocapitalize, set_autocapitalize, "autocapitalize");
    reflect_string!(nonce, set_nonce, "nonce");
    reflect_bool!(inert, set_inert, "inert");
    reflect_bool!(autofocus, set_autofocus, "autofocus");

    /// <https://html.spec.whatwg.org/multipage/dom.html#attr-translate>:
    /// inherited, "no" turns it off.
    fn translate(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(inherited(this, "translate").is_none_or(|value| value != "no"))
    }

    fn set_translate(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_attribute(
            registry,
            this,
            "translate",
            if value { "yes" } else { "no" },
        );
        Ok(())
    }

    fn dir(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(enumerated(this, "dir", &["ltr", "rtl", "auto"], ""))
    }

    fn set_dir(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "dir", &value);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/dnd.html#dom-draggable>:
    /// images and links are draggable unless told otherwise.
    fn draggable(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(
            match attribute(this, "draggable")
                .map(|v| v.to_ascii_lowercase())
                .as_deref()
            {
                Some("true") => true,
                Some("false") => false,
                _ => match local_name(this).as_str() {
                    "img" => true,
                    "a" => attribute(this, "href").is_some(),
                    _ => false,
                },
            },
        )
    }

    fn set_draggable(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_attribute(
            registry,
            this,
            "draggable",
            if value { "true" } else { "false" },
        );
        Ok(())
    }

    /// Inherited; Chrome checks spelling by default.
    fn spellcheck(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(inherited(this, "spellcheck").is_none_or(|value| value != "false"))
    }

    fn set_spellcheck(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_attribute(
            registry,
            this,
            "spellcheck",
            if value { "true" } else { "false" },
        );
        Ok(())
    }

    fn enter_key_hint(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let keywords = ["enter", "done", "go", "next", "previous", "search", "send"];
        Ok(enumerated(this, "enterkeyhint", &keywords, ""))
    }

    fn set_enter_key_hint(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "enterkeyhint", &value);
        Ok(())
    }

    fn input_mode(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let keywords = [
            "none", "text", "tel", "url", "email", "numeric", "decimal", "search",
        ];
        Ok(enumerated(this, "inputmode", &keywords, ""))
    }

    fn set_input_mode(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "inputmode", &value);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/interaction.html#dom-contenteditable>
    fn content_editable(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(match attribute(this, "contenteditable")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            Some("" | "true") => "true",
            Some("false") => "false",
            Some("plaintext-only") => "plaintext-only",
            _ => "inherit",
        }
        .into())
    }

    fn set_content_editable(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        match value.to_ascii_lowercase().as_str() {
            "inherit" => super::remove_attribute(registry, this, "contenteditable"),
            keyword @ ("true" | "false" | "plaintext-only") => {
                set_attribute(registry, this, "contenteditable", keyword)
            }
            _ => {
                return Err(Error::Dom {
                    name: "SyntaxError",
                    message: format!(
                        "Failed to set the 'contentEditable' property on 'HTMLElement': \
                         The value provided ('{value}') is not one of 'true', 'false', \
                         'plaintext-only', or 'inherit'."
                    ),
                });
            }
        }
        Ok(())
    }

    /// Editable when the nearest `contenteditable` says so.
    fn is_content_editable(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(inherited(this, "contenteditable")
            .is_some_and(|value| matches!(value.as_str(), "" | "true" | "plaintext-only")))
    }
}

impl ARIAMixinMembers for Dom {
    reflect_nullable!(role, set_role, "role");
    reflect_nullable!(aria_atomic, set_aria_atomic, "aria-atomic");
    reflect_nullable!(
        aria_auto_complete,
        set_aria_auto_complete,
        "aria-autocomplete"
    );
    reflect_nullable!(
        aria_braille_label,
        set_aria_braille_label,
        "aria-braillelabel"
    );
    reflect_nullable!(
        aria_braille_role_description,
        set_aria_braille_role_description,
        "aria-brailleroledescription"
    );
    reflect_nullable!(aria_busy, set_aria_busy, "aria-busy");
    reflect_nullable!(aria_checked, set_aria_checked, "aria-checked");
    reflect_nullable!(aria_col_count, set_aria_col_count, "aria-colcount");
    reflect_nullable!(aria_col_index, set_aria_col_index, "aria-colindex");
    reflect_nullable!(
        aria_col_index_text,
        set_aria_col_index_text,
        "aria-colindextext"
    );
    reflect_nullable!(aria_col_span, set_aria_col_span, "aria-colspan");
    reflect_nullable!(aria_current, set_aria_current, "aria-current");
    reflect_nullable!(aria_description, set_aria_description, "aria-description");
    reflect_nullable!(aria_disabled, set_aria_disabled, "aria-disabled");
    reflect_nullable!(aria_expanded, set_aria_expanded, "aria-expanded");
    reflect_nullable!(aria_has_popup, set_aria_has_popup, "aria-haspopup");
    reflect_nullable!(aria_hidden, set_aria_hidden, "aria-hidden");
    reflect_nullable!(aria_invalid, set_aria_invalid, "aria-invalid");
    reflect_nullable!(
        aria_key_shortcuts,
        set_aria_key_shortcuts,
        "aria-keyshortcuts"
    );
    reflect_nullable!(aria_label, set_aria_label, "aria-label");
    reflect_nullable!(aria_level, set_aria_level, "aria-level");
    reflect_nullable!(aria_live, set_aria_live, "aria-live");
    reflect_nullable!(aria_modal, set_aria_modal, "aria-modal");
    reflect_nullable!(aria_multi_line, set_aria_multi_line, "aria-multiline");
    reflect_nullable!(
        aria_multi_selectable,
        set_aria_multi_selectable,
        "aria-multiselectable"
    );
    reflect_nullable!(aria_orientation, set_aria_orientation, "aria-orientation");
    reflect_nullable!(aria_placeholder, set_aria_placeholder, "aria-placeholder");
    reflect_nullable!(aria_pos_in_set, set_aria_pos_in_set, "aria-posinset");
    reflect_nullable!(aria_pressed, set_aria_pressed, "aria-pressed");
    reflect_nullable!(aria_read_only, set_aria_read_only, "aria-readonly");
    reflect_nullable!(aria_relevant, set_aria_relevant, "aria-relevant");
    reflect_nullable!(aria_required, set_aria_required, "aria-required");
    reflect_nullable!(
        aria_role_description,
        set_aria_role_description,
        "aria-roledescription"
    );
    reflect_nullable!(aria_row_count, set_aria_row_count, "aria-rowcount");
    reflect_nullable!(aria_row_index, set_aria_row_index, "aria-rowindex");
    reflect_nullable!(
        aria_row_index_text,
        set_aria_row_index_text,
        "aria-rowindextext"
    );
    reflect_nullable!(aria_row_span, set_aria_row_span, "aria-rowspan");
    reflect_nullable!(aria_selected, set_aria_selected, "aria-selected");
    reflect_nullable!(aria_set_size, set_aria_set_size, "aria-setsize");
    reflect_nullable!(aria_sort, set_aria_sort, "aria-sort");
    reflect_nullable!(aria_value_max, set_aria_value_max, "aria-valuemax");
    reflect_nullable!(aria_value_min, set_aria_value_min, "aria-valuemin");
    reflect_nullable!(aria_value_now, set_aria_value_now, "aria-valuenow");
    reflect_nullable!(aria_value_text, set_aria_value_text, "aria-valuetext");
}
