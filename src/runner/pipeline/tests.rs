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

    let blitz_doc =
        build_hydrated_blitz_doc(&dom, None, &headless_identity(), 800, 600).unwrap();
    let summary = blitz_doc.debug_summary();

    assert!(summary.contains("text_len=5"), "{summary}");
    assert!(summary.contains("nodes=5"), "{summary}");
    assert!(summary.contains("elements=4"), "{summary}");
}

fn headless_identity() -> Identity {
    Identity::new(
        "did:headless:test",
        "Headless",
        crate::identity::IdentityKind::Agent,
        crate::identity::Capabilities::all(),
    )
}
