use super::V8Runtime;
use crate::html::Parser;

#[path = "../../../codegen/webidl.rs"]
mod webidl;

mod collections_and_templates;
mod element_and_selectors;
mod interfaces_and_prototypes;
mod node_operations;

fn runtime() -> V8Runtime {
    V8Runtime::new(
        Parser::new("<html><head></head><body><div id='parsed'></div></body></html>")
            .parse_document(),
    )
}

#[test]
fn snake_case_member_names() {
    #[path = "../../../codegen/generate.rs"]
    #[allow(dead_code, unused_imports)]
    mod generate;
    use generate::snake_case;
    assert_eq!(
        snake_case("compareDocumentPosition"),
        "compare_document_position"
    );
    assert_eq!(snake_case("innerHTML"), "inner_html");
    assert_eq!(
        snake_case("getElementsByTagNameNS"),
        "get_elements_by_tag_name_ns"
    );
    assert_eq!(snake_case("HTMLElement"), "html_element");
    assert_eq!(snake_case("type"), "r#type");
}
