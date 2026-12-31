use super::*;
use crate::html::Parser;
use crate::js_engine::{JsRuntime, KeyInput};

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
    let url = "https://example.com/watch?v=1";
    super::scripts::run_scripts(
        &dom,
        Some(url),
        &headless_identity(),
        None,
        super::BootPump::Drain,
    );
    let stack = find_body_attribute(&dom, "data-stack").unwrap_or_default();
    assert!(
        stack.contains("at https://example.com/watch?v=1:1:"),
        "{stack}"
    );
}

fn find_body_attribute(node: &crate::dom::NodePtr, name: &str) -> Option<String> {
    node.subtree().find_map(|node| node.attribute(name))
}

pub(super) fn headless_identity() -> Identity {
    Identity::new(
        "did:headless:test",
        "Headless",
        crate::identity::IdentityKind::Agent,
        crate::identity::Capabilities::all(),
    )
}

#[test]
fn a_page_without_scripts_takes_text() {
    let viewport = crate::render::ViewportSize {
        width: 800.0,
        height: 600.0,
    };
    let mut page = super::document::build_document(
        "<html><body><input></body></html>",
        None,
        headless_identity(),
        viewport,
        crate::window::Insets::BROWSER,
        super::BootPump::Drain,
    );
    let field = page.dom.subtree().find(|node| node.is_tag("input"));
    let field = field.expect("the page has a field");
    let runtime = page.runtime.as_mut().expect("every page has a runtime");
    runtime.dispatch_mouse_down(&field, 1.0, 1.0, Default::default(), 1);
    runtime.dispatch_key(&KeyInput {
        key: "a".into(),
        text: Some("a".into()),
        ..KeyInput::default()
    });
    let read = "document.body.setAttribute('data-value', document.querySelector('input').value)";
    runtime.execute(read).unwrap();
    let value = find_body_attribute(&page.dom, "data-value");
    assert_eq!(value.as_deref(), Some("a"));
}
