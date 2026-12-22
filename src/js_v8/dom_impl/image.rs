//! `HTMLImageElement`.
//! <https://html.spec.whatwg.org/multipage/embedded-content.html#htmlimageelement>

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{Fallible, HTMLImageElementMembers};
use crate::js_v8::image_load;
use crate::js_v8::registry::NodeRegistry;

use super::reflect::{enumerated, referrer_policy};
use super::resources::{cors_attribute, set_cors_attribute, url_attribute};
use super::{Dom, Scope, attribute, set_attribute};

/// Reflected unsigned long setters default to zero above the signed 32-bit limit.
fn set_dimension(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str, value: u32) {
    let value = i32::try_from(value).unwrap_or_default();
    set_attribute(registry, this, name, &value.to_string());
}

/// A reflected `unsigned long`: 0 unless the attribute starts with a
/// non-negative integer that fits a `long`.
/// <https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#rules-for-parsing-non-negative-integers>
fn reflected_unsigned(this: &NodePtr, name: &str) -> u32 {
    let value = attribute(this, name).unwrap_or_default();
    let value = value.trim_ascii_start();
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let len = digits.bytes().take_while(u8::is_ascii_digit).count();
    let number = digits[..len].parse::<i32>().unwrap_or_default();
    if value.starts_with('-') {
        0
    } else {
        number.unsigned_abs()
    }
}

/// The left and top border edge of the image's box from the document's
/// origin; 0 without a box.
/// <https://drafts.csswg.org/cssom-view/#dom-htmlimageelement-x>
fn document_position(registry: &Rc<NodeRegistry>, this: &NodePtr) -> (i32, i32) {
    if !registry.is_rendered(this) {
        return (0, 0);
    }
    let Some(rect) = registry.client_rect(this) else {
        return (0, 0);
    };
    let (scroll_x, scroll_y) = registry.scroll_position();
    (
        (f64::from(rect.x) + scroll_x).round() as i32,
        (f64::from(rect.y) + scroll_y).round() as i32,
    )
}

impl HTMLImageElementMembers for Dom {
    reflect_string!(alt, set_alt, "alt");
    // Setting `src` is what makes the renderer load the image.
    reflect_url!(src, set_src, "src");
    reflect_string!(srcset, set_srcset, "srcset");
    reflect_string!(sizes, set_sizes, "sizes");
    reflect_string!(use_map, set_use_map, "usemap");
    reflect_bool!(is_map, set_is_map, "ismap");
    reflect_enumerated!(
        referrer_policy,
        set_referrer_policy,
        "referrerpolicy",
        referrer_policy
    );
    reflect_enumerated!(decoding, set_decoding, "decoding", |this| {
        enumerated(this, "decoding", &["sync", "async", "auto"], "auto")
    });
    reflect_enumerated!(loading, set_loading, "loading", |this| {
        enumerated(this, "loading", &["lazy", "eager"], "eager")
    });
    reflect_enumerated!(
        fetch_priority,
        set_fetch_priority,
        "fetchpriority",
        |this| { enumerated(this, "fetchpriority", &["high", "low", "auto"], "auto") }
    );
    reflect_string!(name, set_name, "name");
    reflect_url!(lowsrc, set_lowsrc, "lowsrc");
    reflect_string!(align, set_align, "align");
    reflect_url!(long_desc, set_long_desc, "longdesc");
    reflect_string!(border, set_border, "border");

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

    fn hspace(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(reflected_unsigned(this, "hspace"))
    }

    fn set_hspace(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: u32,
    ) -> Fallible<()> {
        set_dimension(registry, this, "hspace", value);
        Ok(())
    }

    fn vspace(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(reflected_unsigned(this, "vspace"))
    }

    fn set_vspace(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: u32,
    ) -> Fallible<()> {
        set_dimension(registry, this, "vspace", value);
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

    /// Always from `src`: Aurora does not select from `srcset` yet.
    fn current_src(scope: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(match attribute(this, "src") {
            Some(src) if !src.is_empty() => url_attribute(scope, this, "src"),
            _ => String::new(),
        })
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

    fn x(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(document_position(registry, this).0)
    }

    fn y(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(document_position(registry, this).1)
    }
}
