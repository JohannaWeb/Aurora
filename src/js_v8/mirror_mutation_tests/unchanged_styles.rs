use super::super::test_identity;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

/// Pages write the style an element already has again and again, often between
/// two reads of its size. That costs no layout, but is still observed where
/// the attribute is written.
#[test]
fn writing_a_style_that_is_there_already_costs_no_layout() {
    let html = r#"<!DOCTYPE html><style>.wide { height: 7px }</style>
<body style="margin:0"><div id="box" class="wide" style="width: 100px"></div></body>"#;
    let dom = Parser::new(html).parse_document();
    let document = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(document.clone()));
    runtime
        .execute(
            r#"
            const box = document.getElementById('box');
            let records = [];
            new MutationObserver(it => records.push(...it)).observe(box, { attributes: true });
            "#,
        )
        .unwrap();
    runtime.perform_style_and_layout();

    // Whether a frame is due, and how many changes were observed.
    let mut write = |script: &str| {
        runtime.execute(script).unwrap();
        runtime.deliver_mutation_records();
        let due = document.borrow().needs_repaint();
        assert_eq!(runtime.perform_style_and_layout(), due, "{script}");
        let seen = "[records.splice(0).length, box.offsetWidth, box.offsetHeight].join()";
        (due, runtime.eval_to_string(seen).unwrap())
    };
    let nothing = (false, "0,100,7".to_string());
    assert_eq!(write("box.style.width = '100px'"), nothing);
    assert_eq!(write("box.style.setProperty('width', '100px')"), nothing);
    assert_eq!(write("box.style.height = ''"), nothing);

    let observed = (false, "1,100,7".to_string());
    assert_eq!(
        write("box.setAttribute('style', box.getAttribute('style'))"),
        observed
    );
    assert_eq!(write("box.style.cssText = 'width: 100px'"), observed);
    assert_eq!(write("box.className = 'wide'"), observed);

    assert_eq!(write("box.style.width = '90px'"), (true, "1,90,7".into()));
    assert_eq!(write("box.style.width = ''"), (true, "1,800,7".into()));
    assert_eq!(write("box.className = 'x'"), (true, "1,800,0".into()));
}
