//! Attributes that only reflect a content attribute.
//! <https://html.spec.whatwg.org/multipage/common-dom-interfaces.html#reflecting-content-attributes-in-idl-attributes>

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{
    Fallible, HTMLButtonElementMembers, HTMLEmbedElementMembers, HTMLFormElementMembers,
    HTMLIFrameElementMembers, HTMLMapElementMembers, HTMLMetaElementMembers,
    HTMLObjectElementMembers, HTMLSelectElementMembers, HTMLSlotElementMembers,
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

impl HTMLFormElementMembers for Dom {
    reflect_string!(name, set_name, "name");
}

impl HTMLSelectElementMembers for Dom {
    reflect_string!(name, set_name, "name");
}

impl HTMLSlotElementMembers for Dom {
    reflect_string!(name, set_name, "name");
}

impl HTMLButtonElementMembers for Dom {
    reflect_string!(name, set_name, "name");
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
