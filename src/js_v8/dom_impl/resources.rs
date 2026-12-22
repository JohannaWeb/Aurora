use super::hyperlink::document_base_url;
use super::{Dom, Scope};
use super::{attribute, remove_attribute, set_attribute, set_boolean_attribute};
use crate::dom::NodePtr;
use crate::js_v8::bindings::{
    Fallible, HTMLImageElementMembers, HTMLLinkElementMembers, HTMLScriptElementMembers,
};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::{image_load, script_load};
use std::rc::Rc;

/// Resolve a reflected URL against the document base, preserving invalid values.
pub(super) fn url_attribute(scope: Scope, this: &NodePtr, name: &str) -> String {
    let Some(value) = attribute(this, name) else {
        return String::new();
    };
    let resolved = match document_base_url(scope) {
        Some(base) => base.join(&value).ok(),
        None => url::Url::parse(&value).ok(),
    };
    resolved.map_or(value, String::from)
}

// --- HTMLImageElement ------------------------------------------------------

/// Reflected unsigned long setters default to zero above the signed 32-bit limit.
fn set_dimension(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str, value: u32) {
    let value = i32::try_from(value).unwrap_or_default();
    set_attribute(registry, this, name, &value.to_string());
}

impl HTMLImageElementMembers for Dom {
    fn alt(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "alt").unwrap_or_default())
    }

    fn set_alt(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "alt", &value);
        Ok(())
    }

    /// Reflects `src` as a URL: resolved against the document's URL, or the
    /// raw attribute when it does not parse.
    fn src(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(url_attribute(scope, this, "src"))
    }

    /// Setting the attribute is what makes the renderer load the image.
    fn set_src(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "src", &value);
        Ok(())
    }

    fn srcset(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "srcset").unwrap_or_default())
    }

    fn set_srcset(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "srcset", &value);
        Ok(())
    }

    fn sizes(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "sizes").unwrap_or_default())
    }

    fn set_sizes(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "sizes", &value);
        Ok(())
    }

    fn width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(image_load::dimensions(registry, this).0)
    }

    fn set_width(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: u32,
    ) -> Fallible<()> {
        set_dimension(registry, this, "width", value);
        Ok(())
    }

    fn height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(image_load::dimensions(registry, this).1)
    }

    fn set_height(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: u32,
    ) -> Fallible<()> {
        set_dimension(registry, this, "height", value);
        Ok(())
    }

    fn natural_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(image_load::natural_size(registry, this).0)
    }

    fn natural_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(image_load::natural_size(registry, this).1)
    }

    /// Also true for a broken image and without a `src`.
    fn complete(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(image_load::complete(registry, this))
    }
}

/// <https://html.spec.whatwg.org/multipage/urls-and-fetching.html#cors-settings-attributes>:
/// null without the attribute, else one of the two keywords, with
/// `anonymous` for an empty or unknown value.
pub(super) fn cors_attribute(this: &NodePtr) -> Option<String> {
    attribute(this, "crossorigin").map(|value| {
        if value.eq_ignore_ascii_case("use-credentials") {
            "use-credentials"
        } else {
            "anonymous"
        }
        .to_string()
    })
}

pub(super) fn set_cors_attribute(
    registry: &Rc<NodeRegistry>,
    this: &NodePtr,
    value: Option<String>,
) {
    match value {
        Some(value) => set_attribute(registry, this, "crossorigin", &value),
        None => remove_attribute(registry, this, "crossorigin"),
    }
}

// --- HTMLLinkElement -------------------------------------------------------

impl HTMLLinkElementMembers for Dom {
    fn href(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(url_attribute(scope, this, "href"))
    }

    fn set_href(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "href", &value);
        Ok(())
    }

    fn cross_origin(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(cors_attribute(this))
    }

    fn set_cross_origin(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: Option<String>,
    ) -> Fallible<()> {
        set_cors_attribute(registry, this, value);
        Ok(())
    }

    fn rel(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "rel").unwrap_or_default())
    }

    fn set_rel(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "rel", &value);
        Ok(())
    }

    fn r#as(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "as").unwrap_or_default())
    }

    fn set_as(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "as", &value);
        Ok(())
    }

    fn media(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "media").unwrap_or_default())
    }

    fn set_media(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "media", &value);
        Ok(())
    }

    fn integrity(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "integrity").unwrap_or_default())
    }

    fn set_integrity(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "integrity", &value);
        Ok(())
    }

    fn hreflang(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "hreflang").unwrap_or_default())
    }

    fn set_hreflang(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "hreflang", &value);
        Ok(())
    }

    fn r#type(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "type").unwrap_or_default())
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

    fn referrer_policy(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "referrerpolicy").unwrap_or_default())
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

    fn disabled(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(attribute(this, "disabled").is_some())
    }

    fn set_disabled(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_boolean_attribute(registry, this, "disabled", value);
        Ok(())
    }
}

// --- HTMLScriptElement -----------------------------------------------------

impl HTMLScriptElementMembers for Dom {
    fn src(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(url_attribute(scope, this, "src"))
    }

    fn set_src(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, "src", &value);
        Ok(())
    }

    fn r#type(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "type").unwrap_or_default())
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

    /// True for a script-created script until `async` is set to false.
    fn r#async(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(script_load::is_async(registry, this))
    }

    fn set_async(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        script_load::async_set(registry, this);
        set_boolean_attribute(registry, this, "async", value);
        Ok(())
    }

    fn defer(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(attribute(this, "defer").is_some())
    }

    fn set_defer(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: bool,
    ) -> Fallible<()> {
        set_boolean_attribute(registry, this, "defer", value);
        Ok(())
    }

    fn cross_origin(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(cors_attribute(this))
    }

    fn set_cross_origin(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: Option<String>,
    ) -> Fallible<()> {
        set_cors_attribute(registry, this, value);
        Ok(())
    }
}
