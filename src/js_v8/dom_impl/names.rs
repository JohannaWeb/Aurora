//! The names that scripts give to elements and attributes.
//! <https://dom.spec.whatwg.org/#namespaces>

use markup5ever::{LocalName, Namespace, Prefix, QualName, ns};

use crate::js_v8::bindings::{Error, Fallible};

fn dom_error<T>(name: &'static str, message: String) -> Fallible<T> {
    Err(Error::Dom { name, message })
}

/// Whether `c` would end the name of a tag.
fn ends_tag_name(c: char) -> bool {
    c.is_ascii_whitespace() || matches!(c, '\0' | '/' | '>')
}

/// <https://dom.spec.whatwg.org/#valid-attribute-local-name>
fn is_valid_attribute_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c| ends_tag_name(c) || c == '=')
}

/// <https://dom.spec.whatwg.org/#valid-element-local-name>
fn is_valid_element_name(name: &str) -> bool {
    if name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return !name.contains(ends_tag_name);
    }
    let can_start = |c: char| matches!(c, ':' | '_') || !c.is_ascii();
    let can_follow = |c: char| can_start(c) || c.is_ascii_alphanumeric() || matches!(c, '-' | '.');
    name.starts_with(can_start) && name.chars().all(can_follow)
}

pub(super) fn valid_attribute_name(name: String) -> Fallible<String> {
    if is_valid_attribute_name(&name) {
        return Ok(name);
    }
    let message = format!("'{name}' is not a valid attribute name.");
    dom_error("InvalidCharacterError", message)
}

/// The attribute name that `namespace` and `qualified_name` describe.
pub(super) fn attribute_name(
    namespace: Option<String>,
    qualified_name: &str,
) -> Fallible<QualName> {
    validate_and_extract(namespace, qualified_name, is_valid_attribute_name)
}

/// The element name that `namespace` and `qualified_name` describe.
pub(super) fn element_name(namespace: Option<String>, qualified_name: &str) -> Fallible<QualName> {
    validate_and_extract(namespace, qualified_name, is_valid_element_name)
}

/// <https://dom.spec.whatwg.org/#validate-and-extract>
fn validate_and_extract(
    namespace: Option<String>,
    qualified_name: &str,
    is_valid: impl Fn(&str) -> bool,
) -> Fallible<QualName> {
    let ns = namespace.map_or(ns!(), Namespace::from);
    let (prefix, local_name) = match qualified_name.split_once(':') {
        Some((prefix, local_name)) => (Some(prefix), local_name),
        None => (None, qualified_name),
    };
    if prefix.is_some_and(|prefix| prefix.is_empty() || prefix.contains(ends_tag_name)) {
        let message = format!("'{qualified_name}' does not start with a valid namespace prefix.");
        return dom_error("InvalidCharacterError", message);
    }
    if !is_valid(local_name) {
        let message = format!("'{qualified_name}' is not a valid name.");
        return dom_error("InvalidCharacterError", message);
    }
    let xmlns = prefix == Some("xmlns") || qualified_name == "xmlns";
    if (prefix.is_some() && ns == ns!())
        || (prefix == Some("xml") && ns != ns!(xml))
        || (xmlns != (ns == ns!(xmlns)))
    {
        let message = format!("'{qualified_name}' cannot be used with this namespace.");
        return dom_error("NamespaceError", message);
    }
    Ok(QualName::new(
        prefix.map(Prefix::from),
        ns,
        LocalName::from(local_name),
    ))
}
