pub(crate) mod classlist;
pub(crate) mod computed_style;
pub(crate) mod style;

use crate::blitz_document::BlitzDocument;

/// Maps a JS property name on a `CSSStyleDeclaration` (`zIndex`, `cssFloat`,
/// `webkitTransform`, `margin-top`) to the CSS property it names, if Stylo
/// exposes that property. Shared by inline `el.style` and `getComputedStyle`.
pub(super) fn exposed_css_property(js_name: &str) -> Option<String> {
    let css_name = js_name_to_css_name(js_name)?;
    BlitzDocument::is_exposed_non_custom_property(&css_name).then_some(css_name)
}

/// Converts a JS CSSStyleDeclaration property name (`marginBottom`, `cssFloat`,
/// `webkitTransform`, `MozTransform`, `margin-bottom`) to its CSS name.
fn js_name_to_css_name(js_name: &str) -> Option<String> {
    if js_name == "cssFloat" {
        return Some("float".to_string());
    }
    if js_name.is_empty() || js_name.starts_with("--") {
        return None;
    }
    if !js_name.bytes().any(|b| b.is_ascii_uppercase()) {
        return Some(js_name.to_string());
    }
    let mut out = String::with_capacity(js_name.len() + 4);
    let bytes = js_name.as_bytes();
    // Vendor-prefixed camelCase properties (`webkit...`, `moz...`, `ms...`,
    // `Moz...`, `Webkit...`) carry a leading hyphen in CSSOM.
    if js_name.starts_with("webkit")
        || js_name.starts_with("moz")
        || js_name.starts_with("ms")
        || matches!(bytes.first(), Some(b'A'..=b'Z'))
    {
        out.push('-');
    }
    for &b in bytes {
        if b.is_ascii_uppercase() {
            out.push('-');
            out.push(b.to_ascii_lowercase() as char);
        } else {
            out.push(b as char);
        }
    }
    // Avoid doubling leading '-' if `WebkitTransform` started uppercase.
    if out.starts_with("--") {
        out.remove(0);
    }
    Some(out)
}
