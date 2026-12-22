//! Header lists: <https://fetch.spec.whatwg.org/#concept-header-list>.
//! Their names are in lower case.

use crate::js_v8::web_url::Pairs;
use url::form_urlencoded;

pub(super) fn parse(list: &str) -> Pairs {
    form_urlencoded::parse(list.as_bytes())
        .into_owned()
        .collect()
}

pub(super) fn serialize(list: &[(String, String)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(list)
        .finish()
}

/// The values of `name` as one.
pub(super) fn combined(list: &[(String, String)], name: &str) -> Option<String> {
    let values: Vec<&str> = list
        .iter()
        .filter(|pair| pair.0 == name)
        .map(|pair| pair.1.as_str())
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

/// <https://fetch.spec.whatwg.org/#concept-header-list-sort-and-combine>
pub(super) fn sort_and_combine(list: &[(String, String)]) -> Pairs {
    let mut sorted: Pairs = Vec::new();
    for (name, value) in list {
        match sorted.iter_mut().find(|pair| pair.0 == *name) {
            Some(pair) if name != "set-cookie" => {
                pair.1.push_str(", ");
                pair.1.push_str(value);
            }
            _ => sorted.push((name.clone(), value.clone())),
        }
    }
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted
}

/// <https://fetch.spec.whatwg.org/#no-cors-safelisted-request-header>
pub(super) fn is_no_cors_safelisted(name: &str, value: &str) -> bool {
    let essence = value.split(';').next().unwrap_or_default().trim();
    match name {
        "accept" | "accept-language" | "content-language" => value.len() <= 128,
        "content-type" => [
            "application/x-www-form-urlencoded",
            "multipart/form-data",
            "text/plain",
        ]
        .iter()
        .any(|safe| essence.eq_ignore_ascii_case(safe)),
        _ => false,
    }
}
