use super::*;
use crate::html::Parser;
use crate::js_engine::JsRuntime;

#[test]
fn hydrated_blitz_doc_reflects_dom_mutations_before_first_paint() {
    let html = "<html><body><div id='root'>before</div></body></html>";
    let dom = Parser::new(html).parse_document();
    let mut runtime = crate::js_v8::V8Runtime::new(dom.clone());

    runtime
        .execute(
            r#"
            document.getElementById("root").textContent = "after";
            "#,
        )
        .unwrap();

    let blitz_doc = build_hydrated_blitz_doc(&dom, None, &headless_identity(), 800, 600).unwrap();
    let summary = blitz_doc.debug_summary();

    assert!(summary.contains("text_len=5"), "{summary}");
    assert!(summary.contains("nodes=5"), "{summary}");
    assert!(summary.contains("elements=4"), "{summary}");
}

#[test]
fn inline_page_scripts_are_named_by_the_document_url() {
    let html = "<html><body><script>\
                document.body.setAttribute('data-stack', new Error('x').stack);\
                </script></body></html>";
    let dom = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&dom);
    let url = "https://example.com/watch?v=1";
    let runtime = super::scripts::run_scripts(
        &dom,
        Some(url),
        &headless_identity(),
        None,
        super::BootPump::Drain,
    );
    assert!(runtime.is_some());
    let stack = find_body_attribute(&dom, "data-stack").unwrap_or_default();
    assert!(
        stack.contains("at https://example.com/watch?v=1:1:"),
        "{stack}"
    );
}

fn find_body_attribute(node: &crate::dom::NodePtr, name: &str) -> Option<String> {
    let node = node.borrow();
    let crate::dom::Node::Element(el) = &*node else {
        return match &*node {
            crate::dom::Node::Document { children, .. } => children
                .iter()
                .find_map(|child| find_body_attribute(child, name)),
            _ => None,
        };
    };
    el.attributes.get(name).cloned().or_else(|| {
        el.children
            .iter()
            .find_map(|child| find_body_attribute(child, name))
    })
}

fn headless_identity() -> Identity {
    Identity::new(
        "did:headless:test",
        "Headless",
        crate::identity::IdentityKind::Agent,
        crate::identity::Capabilities::all(),
    )
}
