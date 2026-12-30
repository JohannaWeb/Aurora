//! Attributes that only reflect a content attribute.
//! <https://html.spec.whatwg.org/multipage/common-dom-interfaces.html#reflecting-content-attributes-in-idl-attributes>

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{
    Error, Fallible, HTMLButtonElementMembers, HTMLEmbedElementMembers, HTMLFieldSetElementMembers,
    HTMLIFrameElementMembers, HTMLLabelElementMembers, HTMLMapElementMembers,
    HTMLMetaElementMembers, HTMLObjectElementMembers, HTMLOptGroupElementMembers,
    HTMLOptionElementMembers, HTMLSelectElementMembers, HTMLSlotElementMembers,
    HTMLSourceElementMembers,
};
use crate::js_v8::registry::NodeRegistry;

use super::{Dom, Scope, attribute, set_attribute};

/// An enumerated attribute's keyword, or `default` for a missing or
/// unknown value.
pub(super) fn enumerated(this: &NodePtr, name: &str, keywords: &[&str], default: &str) -> String {
    let value = attribute(this, name)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if keywords.contains(&value.as_str()) {
        value
    } else {
        default.to_string()
    }
}

/// <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-non-negative-integers>
pub(super) fn non_negative(this: &NodePtr, name: &str) -> Option<i32> {
    let value = attribute(this, name)?;
    let value = value.trim_ascii_start();
    let digits = value.strip_prefix('+').unwrap_or(value);
    let end = digits.find(|c: char| !c.is_ascii_digit());
    digits[..end.unwrap_or(digits.len())].parse().ok()
}

pub(super) fn set_length(
    registry: &Rc<NodeRegistry>,
    this: &NodePtr,
    name: &str,
    value: i32,
) -> Fallible<()> {
    if value < 0 {
        return Err(Error::Dom {
            name: "IndexSizeError",
            message: format!("The value provided ({value}) is negative."),
        });
    }
    set_attribute(registry, this, name, &value.to_string());
    Ok(())
}

/// <https://html.spec.whatwg.org/multipage/urls-and-fetching.html#referrer-policy-attribute>
pub(super) fn referrer_policy(this: &NodePtr) -> String {
    const POLICIES: &[&str] = &[
        "no-referrer",
        "no-referrer-when-downgrade",
        "origin",
        "origin-when-cross-origin",
        "same-origin",
        "strict-origin",
        "strict-origin-when-cross-origin",
        "unsafe-url",
    ];
    enumerated(this, "referrerpolicy", POLICIES, "")
}

impl HTMLMetaElementMembers for Dom {
    reflect_string!(name, set_name, "name");
    reflect_string!(content, set_content, "content");
}

impl HTMLSourceElementMembers for Dom {
    reflect_url!(src, set_src, "src");
    reflect_string!(r#type, set_type, "type");
}

impl HTMLIFrameElementMembers for Dom {
    reflect_url!(src, set_src, "src");
    reflect_string!(name, set_name, "name");
    reflect_string!(srcdoc, set_srcdoc, "srcdoc");
    reflect_string!(allow, set_allow, "allow");
    reflect_bool!(allow_fullscreen, set_allow_fullscreen, "allowfullscreen");
    reflect_string!(width, set_width, "width");
    reflect_string!(height, set_height, "height");

    fn loading(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(enumerated(this, "loading", &["eager", "lazy"], "eager"))
    }

    fn set_loading(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "loading", &value);
        Ok(())
    }

    fn referrer_policy(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(referrer_policy(this))
    }

    fn set_referrer_policy(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "referrerpolicy", &value);
        Ok(())
    }
}

impl HTMLEmbedElementMembers for Dom {
    reflect_url!(src, set_src, "src");
    reflect_string!(r#type, set_type, "type");
}

impl HTMLObjectElementMembers for Dom {
    reflect_string!(r#type, set_type, "type");
    reflect_string!(name, set_name, "name");
}

impl HTMLMapElementMembers for Dom {
    reflect_string!(name, set_name, "name");
}

impl HTMLSelectElementMembers for Dom {
    reflect_string!(name, set_name, "name");
    reflect_string!(autocomplete, set_autocomplete, "autocomplete");
    reflect_bool!(disabled, set_disabled, "disabled");
    reflect_bool!(multiple, set_multiple, "multiple");
    reflect_bool!(required, set_required, "required");
    form_member!();
}

impl HTMLSlotElementMembers for Dom {
    reflect_string!(name, set_name, "name");
}

impl HTMLFieldSetElementMembers for Dom {
    reflect_string!(name, set_name, "name");
    reflect_bool!(disabled, set_disabled, "disabled");
    form_member!();
}

impl HTMLOptGroupElementMembers for Dom {
    reflect_bool!(disabled, set_disabled, "disabled");
    reflect_string!(label, set_label, "label");
}

impl HTMLOptionElementMembers for Dom {
    reflect_bool!(disabled, set_disabled, "disabled");
}

impl HTMLLabelElementMembers for Dom {
    reflect_string!(html_for, set_html_for, "for");

    fn control(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(labeled_control(registry, this))
    }

    fn form(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        let control = labeled_control(registry, this);
        Ok(control.and_then(|control| super::forms::form_owner(&control)))
    }
}

fn labeled_control(registry: &NodeRegistry, label: &NodePtr) -> Option<NodePtr> {
    super::activation::find_labeled_control(&super::document(registry, label), label)
}

impl HTMLButtonElementMembers for Dom {
    reflect_string!(name, set_name, "name");
    reflect_bool!(disabled, set_disabled, "disabled");
    form_member!();
    reflect_string!(value, set_value, "value");

    /// <https://html.spec.whatwg.org/multipage/form-elements.html#attr-button-type>
    fn r#type(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(enumerated(
            this,
            "type",
            &["submit", "reset", "button"],
            "submit",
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
}
