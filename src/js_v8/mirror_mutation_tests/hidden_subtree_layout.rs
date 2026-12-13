use super::super::test_identity;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

/// Content inserted into a `display: none` subtree after a resolve gets
/// layout boxes once the subtree is shown. YouTube stamps its consent
/// dialog's content into the closed dialog; the content measured 0 px and
/// the dialog was centered from the wrong height (blitz-dom patch 0008).
#[test]
fn layout_constructs_content_filled_while_hidden() {
    let html = r#"<!DOCTYPE html><html><body style="margin:0">
<div id="dlg" style="display:none;position:fixed;width:300px"></div>
</body></html>"#;
    let dom = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime.perform_style_and_layout();

    let steps = [
        // A shell lands in the hidden dialog and is resolved unstyled...
        "globalThis.dlg = document.getElementById('dlg'); \
         globalThis.shell = document.createElement('div'); dlg.appendChild(shell);",
        // ...then gets its content while the dialog is still hidden...
        "const inner = document.createElement('div'); \
         const leaf = document.createElement('div'); leaf.style.height = '40px'; \
         inner.appendChild(leaf); shell.appendChild(inner);",
        // ...and the dialog opens.
        "dlg.style.display = 'block';",
    ];
    for step in steps {
        runtime.eval_to_string(step).unwrap();
        runtime.perform_style_and_layout();
    }
    assert_eq!(
        runtime.eval_to_string("dlg.getBoundingClientRect().height"),
        Ok("40".into())
    );
}
