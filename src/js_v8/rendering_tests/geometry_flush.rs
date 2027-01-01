use super::super::test_identity;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

/// Geometry reads force style and layout, as in browsers: script measures the
/// box it just moved (iron-fit sets `position: fixed`, then centers the dialog
/// from its rect), not the box from the last frame.
#[test]
fn geometry_reads_force_layout_after_dom_and_style_changes() {
    let html = r#"<!DOCTYPE html><html><body style="margin:0">
<div style="height:2000px"></div><div id="box" style="width:100px;height:50px"></div>
</body></html>"#;
    let dom = Parser::new(html).parse_document();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime.perform_style_and_layout();

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const box = document.getElementById('box');
                const before = box.getBoundingClientRect().top;
                box.style.cssText = 'width:100px;height:50px;position:fixed;top:20px;left:30px';
                const r = box.getBoundingClientRect();
                const hit = document.elementFromPoint(40, 30) === box;
                const tall = document.createElement('div');
                tall.style.height = '3000px';
                document.body.appendChild(tall);
                return [
                    before,
                    r.top + ',' + r.left + ',' + r.width,
                    box.offsetTop + ',' + box.offsetLeft,
                    hit,
                    document.documentElement.scrollHeight,
                ].join('|');
            })()"#
        ),
        Ok("2000|20,30,100|20,30|true|5000".into())
    );
}

/// If the renderer breaks off in the middle of a change, the page has wrong
/// boxes until it is rebuilt. A geometry read in between must rebuild it first
/// instead of measuring them.
#[test]
fn geometry_reads_rebuild_a_damaged_page_first() {
    let html = r#"<!DOCTYPE html><html><body style="margin:0"><div id="top" style="height:30px"></div></body></html>"#;
    let dom = Parser::new(html).parse_document();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc.clone()));
    runtime.perform_style_and_layout();

    render_doc.borrow().break_off();
    assert_eq!(
        runtime.eval_to_string(
            "(() => { const late = document.createElement('div'); \
             late.style = 'height:40px;width:50px'; document.body.append(late); \
             const r = late.getBoundingClientRect(); \
             return r.top + ',' + r.width + ',' + r.height; })()"
        ),
        Ok("30,50,40".into())
    );
    render_doc.borrow_mut().assert_same_when_rebuilt();
}

/// Reading a size lays the page out. The next frame has nothing left to do
/// then, unless something changed after that.
#[test]
fn a_frame_lays_out_only_what_no_read_did_before() {
    let html = r#"<!DOCTYPE html><body><div id="box" style="width:100px">x</div></body>"#;
    let dom = Parser::new(html).parse_document();
    let document = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(document.clone()));
    runtime.perform_style_and_layout();

    // What the script finds, whether the frame lays out, and all passes.
    let mut frame = |script: &str| {
        let before = document.borrow().layout_generation();
        let seen = runtime.eval_to_string(script).unwrap();
        let laid_out = runtime.perform_style_and_layout();
        let passes = document.borrow().layout_generation() - before;
        (seen, laid_out, passes)
    };
    let width = |script: &str| format!("box.style.width = '{script}px'; box.offsetWidth");
    assert_eq!(frame(&width("200")), ("200".into(), false, 1));
    assert_eq!(frame(&width("201")), ("201".into(), false, 1));
    assert_eq!(
        frame("box.style.width = '300px'; box.offsetWidth; box.style.width = '50px'"),
        ("50px".into(), true, 2)
    );
    assert_eq!(frame("box.offsetWidth"), ("50".into(), false, 0));
    let detached = "document.createElement('p').id = 'new'";
    assert_eq!(frame(detached), ("new".into(), false, 0));
}
