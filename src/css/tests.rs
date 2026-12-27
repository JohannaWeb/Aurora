use super::selectors_impl::{element_matches, parse_selector_list};
use super::*;

fn el(tag_name: &str, attrs: &[(&str, &str)]) -> ElementData {
    ElementData {
        tag_name: tag_name.to_string(),
        attributes: attrs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        custom_element_defined: false,
    }
}

fn matches_in(
    selector: &str,
    el: &ElementData,
    ancestors: &[ElementData],
    siblings: &[ElementData],
    index: usize,
) -> bool {
    let selectors = parse_selector_list(selector).unwrap();
    selectors
        .slice()
        .iter()
        .any(|selector| element_matches(selector, el, ancestors, siblings, index))
}

fn matches(selector: &str, el: &ElementData) -> bool {
    matches_in(selector, el, &[], &[], 0)
}

#[test]
fn style_text_keeps_braces_in_values_and_drops_important() {
    let style = parse_style_text("content: \"{ ok; }\"; COLOR: red !important; width: 1px");
    let style: Vec<_> = style
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        style,
        [
            ("color", "red"),
            ("content", "\"{ ok; }\""),
            ("width", "1px")
        ]
    );
}

#[test]
fn child_combinator_requires_direct_parent() {
    let (div, span, p) = (el("div", &[]), el("span", &[]), el("p", &[]));
    assert!(matches_in(
        "div > p",
        &p,
        std::slice::from_ref(&div),
        &[],
        0
    ));
    assert!(!matches_in("div > p", &p, &[div, span], &[], 0));
}

#[test]
fn attribute_selectors_match_whole_values_and_substrings() {
    let exact = "input[type=checkbox]";
    assert!(matches(exact, &el("input", &[("type", "checkbox")])));
    assert!(!matches(exact, &el("input", &[("type", "text")])));
    assert!(!matches(exact, &el("input", &[])));

    let substring = r#"a[href*="example"]"#;
    assert!(matches(
        substring,
        &el("a", &[("href", "https://example.com/foo")])
    ));
    assert!(!matches(
        substring,
        &el("a", &[("href", "https://other.com")])
    ));
}

#[test]
fn not_and_is_take_selector_lists() {
    assert!(matches("p:not(.lead)", &el("p", &[])));
    assert!(!matches("p:not(.lead)", &el("p", &[("class", "lead")])));
    assert!(matches(":is(h1, h2, h3)", &el("h2", &[])));
    assert!(!matches(":is(h1, h2, h3)", &el("p", &[])));
}

#[test]
fn adjacent_sibling_combinator_matches_immediately_preceding() {
    let siblings = [el("h2", &[]), el("p", &[])];
    assert!(matches_in("h2 + p", &siblings[1], &[], &siblings, 1));
    assert!(!matches_in("h2 + p", &siblings[1], &[], &siblings, 0));
}
