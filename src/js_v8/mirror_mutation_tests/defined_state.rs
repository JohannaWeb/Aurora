use super::super::test_identity;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

/// Pages hide a component until its script is there, with `:not(:defined)`.
#[test]
fn stylesheets_know_which_custom_elements_are_defined() {
    let html = r#"<!DOCTYPE html><style>
body { margin: 0 } x-a, x-b, x-c, p { display: block; height: 10px; margin: 0 }
:not(:defined) { height: 40px } p:defined { height: 20px }
</style><body><x-a></x-a><x-b></x-b><p></p></body>"#;
    let dom = Parser::new(html).parse_document();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(render_doc.clone()));
    let mut heights = |script: &str| {
        runtime.eval_to_string(script).unwrap();
        runtime.perform_style_and_layout();
        runtime
            .eval_to_string("[...document.body.children].map(it => it.offsetHeight).join(' ')")
            .unwrap()
    };
    assert_eq!(heights(""), "40 40 20");
    let define = "customElements.define('x-a', class extends HTMLElement {});";
    assert_eq!(heights(define), "10 40 20");
    // Made after its definition, before one, and with a constructor that fails
    let add =
        "for (const name of ['x-a', 'x-c']) document.body.append(document.createElement(name));";
    assert_eq!(heights(add), "10 40 20 10 40");
    let fail =
        "customElements.define('x-b', class extends HTMLElement { constructor() { throw 1; } });";
    assert_eq!(heights(fail), "10 40 20 10 40");
    // Shown the same when the page is built from scratch
    assert!(render_doc.borrow_mut().rebuild_from_dom(&dom));
    assert_eq!(heights(""), "10 40 20 10 40");
}
