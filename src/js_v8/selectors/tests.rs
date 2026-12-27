use super::matching::{all_matches, closest, first_match, matches};
use super::parser::parse;
use super::query::find_by_id;
use crate::dom::NodePtr;
use crate::html::Parser;
use crate::js_v8::registry::NodeRegistry;

fn page(html: &str) -> NodePtr {
    let document = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&document);
    document
}

fn id(node: &NodePtr) -> String {
    let node = node.borrow();
    node.as_element()
        .unwrap()
        .attributes
        .get("id")
        .unwrap()
        .clone()
}

/// The ids of what `selector` finds in `scope`.
fn ids_in(scope: &NodePtr, selector: &str) -> String {
    let selectors = parse(selector).expect("a valid selector");
    let registry = NodeRegistry::new();
    let found = all_matches(&registry, scope, &selectors);
    let first = first_match(&registry, scope, &selectors);
    assert_eq!(
        first.as_ref().map(std::rc::Rc::as_ptr),
        found.first().map(std::rc::Rc::as_ptr)
    );
    let ids = found.iter().map(|node| {
        // For `matches`, `:scope` is the node itself.
        assert!(selector.contains(":scope") || matches(&registry, node, &selectors));
        id(node)
    });
    ids.collect::<Vec<_>>().join(" ")
}

#[test]
fn combinators_follow_the_tree() {
    let page = page(
        "<div id=a><p id=b></p><span id=c><p id=d></p></span>text<p id=e></p><!-- --><p id=f></p></div>",
    );
    assert_eq!(ids_in(&page, "div p"), "b d e f");
    assert_eq!(ids_in(&page, "div > p"), "b e f");
    assert_eq!(ids_in(&page, "span + p"), "e");
    assert_eq!(ids_in(&page, "span ~ p"), "e f");
    assert_eq!(ids_in(&page, "p, span"), "b c d e f");
    assert_eq!(ids_in(&page, "p:not(span > p, #f)"), "b e");
    assert_eq!(ids_in(&page, "P:is(#b, #e):first-child"), "b");
}

#[test]
fn positions_count_elements() {
    let page = page("<div id=a>x<p id=b></p> <i id=c></i><p id=d></p><p id=e></p></div>");
    let children = find_by_id(&page, "a").unwrap();
    assert_eq!(ids_in(&children, ":nth-child(odd)"), "b d");
    assert_eq!(ids_in(&children, ":nth-last-child(2)"), "d");
    assert_eq!(ids_in(&children, "p:nth-of-type(2)"), "d");
    assert_eq!(ids_in(&children, ":only-of-type"), "c");
    assert_eq!(ids_in(&children, ":last-child"), "e");
}

#[test]
fn attributes_match_by_value() {
    let page = page(
        "<a id=a href=https://example.com/x lang=EN-gb></a><a id=b class='One two'></a>\
         <input id=c type=CheckBox>",
    );
    assert_eq!(ids_in(&page, "[href*='example']"), "a");
    assert_eq!(ids_in(&page, "[href^=https][href$=x]"), "a");
    assert_eq!(ids_in(&page, "[lang|=EN]"), "a");
    assert_eq!(ids_in(&page, "[class~=two]"), "b");
    assert_eq!(ids_in(&page, ".One.two"), "b");
    assert_eq!(ids_in(&page, "[CLASS='one two' i]"), "b");
    assert_eq!(ids_in(&page, "[type=checkbox]"), "c");
    assert_eq!(ids_in(&page, ":link"), "a");
    assert_eq!(ids_in(&page, ":lang(en)"), "a");
    assert_eq!(ids_in(&page, "[href='']"), "");
}

#[test]
fn elements_are_empty_without_elements_and_text() {
    let page = page("<p id=a></p><p id=b><!-- x --></p><p id=c>x</p><p id=d><i id=e></i></p>");
    assert_eq!(ids_in(&page, ":empty[id]"), "a b e");
}

#[test]
fn relative_selectors_look_at_other_elements() {
    let page = page(
        "<div id=a><p id=b class=x><i id=c></i></p><p id=d class=x></p><p id=e></p></div>\
         <div id=f><p id=g></p></div>",
    );
    assert_eq!(ids_in(&page, "div:has(i)"), "a");
    assert_eq!(ids_in(&page, "div:has(> i)"), "");
    assert_eq!(ids_in(&page, "p:has(+ .x)"), "b");
    assert_eq!(ids_in(&page, "p:has(~ p:not(.x))"), "b d");
    assert_eq!(ids_in(&page, "div:not(:has(.x))"), "f");
    assert_eq!(ids_in(&page, "p:nth-last-child(1 of .x)"), "d");
}

#[test]
fn scope_is_the_element_asked() {
    let page = page("<div id=a><p id=b><i id=c></i></p><i id=d></i></div>");
    let div = find_by_id(&page, "a").unwrap();
    assert_eq!(ids_in(&div, ":scope > i"), "d");
    assert_eq!(ids_in(&page, ":root > body > div"), "a");

    let registry = NodeRegistry::new();
    let inner = find_by_id(&page, "c").unwrap();
    let closest = |selector: &str| {
        closest(&registry, &inner, &parse(selector).unwrap()).map(|node| id(&node))
    };
    assert_eq!(closest("div, p").as_deref(), Some("b"));
    assert!(closest("p:scope").is_none());
    assert!(closest("span").is_none());
}

#[test]
fn names_of_svg_elements_are_case_sensitive() {
    let page = page("<svg id=a><linearGradient id=b></linearGradient></svg>");
    assert_eq!(ids_in(&page, "linearGradient"), "b");
    assert_eq!(ids_in(&page, "lineargradient"), "");
}

#[test]
fn quirks_mode_ignores_the_case_of_ids_and_classes() {
    let markup = "<p id=a class=B></p>";
    assert_eq!(ids_in(&page(markup), "#A.b"), "a");
    let standards = format!("<!doctype html>{markup}");
    assert_eq!(ids_in(&page(&standards), "#A, .b"), "");
}

#[test]
fn invalid_selectors_do_not_parse() {
    for selector in ["", "p >", "p,", ":nonsense", "::nonsense", "[a=]", "a|b"] {
        assert!(parse(selector).is_none(), "{selector:?} parsed");
    }
    for selector in ["*|*", "|a", ":hover", "::before", "p::after", ":is()"] {
        assert!(parse(selector).is_some(), "{selector:?} did not parse");
    }
}

#[test]
fn form_controls_have_states() {
    let page = page(
        "<fieldset id=a disabled><legend><input id=b></legend><input id=c required></fieldset>\
         <input id=d type=checkbox checked><input id=e type=radio><option id=f selected></option>\
         <optgroup id=g disabled><option id=h></option></optgroup><textarea id=i readonly></textarea>\
         <input id=j placeholder=x><input id=k placeholder=x value=y><p id=l contenteditable></p>",
    );
    assert_eq!(ids_in(&page, ":disabled"), "a c g h");
    assert_eq!(ids_in(&page, ":enabled"), "b d e f i j k");
    assert_eq!(ids_in(&page, ":checked"), "d f");
    assert_eq!(ids_in(&page, ":required"), "c");
    assert_eq!(ids_in(&page, ":optional"), "b d e i j k");
    assert_eq!(ids_in(&page, ":read-write"), "b j k l");
    assert_eq!(ids_in(&page, "input:read-only"), "c d e");
    assert_eq!(ids_in(&page, ":placeholder-shown"), "j");
}
