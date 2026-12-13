use crate::blitz_document::BlitzDocument;
use crate::dom::NodePtr;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::js_engine::JsRuntime;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Copy)]
enum MirrorMode {
    NoMirror,
    WithMirror,
    AfterForcedRecovery,
}

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::sandboxed(),
    )
}

fn setup_runtime(mode: MirrorMode) -> (V8Runtime, NodePtr, Option<Rc<RefCell<BlitzDocument>>>) {
    let html = "<!doctype html><html><body><div id='p'><span id='a'>a</span><span id='b'>b</span></div></body></html>";
    let dom = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&dom);
    match mode {
        MirrorMode::NoMirror => (V8Runtime::new(dom.clone()), dom, None),
        MirrorMode::WithMirror => {
            let render_doc = Rc::new(RefCell::new(
                BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
                    .expect("render document should build"),
            ));
            let runtime = V8Runtime::with_render_document(dom.clone(), Some(render_doc.clone()));
            (runtime, dom, Some(render_doc))
        }
        MirrorMode::AfterForcedRecovery => {
            let initial = Rc::new(RefCell::new(
                BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
                    .expect("initial render document should build"),
            ));
            let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(initial));
            // Simulate a full snapshot rebuild (forced recovery) before running the probe.
            let rebuilt = Rc::new(RefCell::new(
                BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600)
                    .expect("rebuilt render document should build"),
            ));
            runtime.set_render_document(Some(rebuilt.clone()));
            (runtime, dom, Some(rebuilt))
        }
    }
}

fn check_mirror(runtime: &mut V8Runtime, render_doc: &Option<Rc<RefCell<BlitzDocument>>>) {
    if let Some(doc) = render_doc {
        assert_eq!(runtime.take_snapshot_rebuild_reason(), None);
        doc.borrow()
            .validate_mirror_integrity()
            .expect("render mirror must stay valid");
    }
}

fn run_in_all_modes(f: impl Fn(MirrorMode)) {
    for mode in [
        MirrorMode::NoMirror,
        MirrorMode::WithMirror,
        MirrorMode::AfterForcedRecovery,
    ] {
        f(mode);
    }
}

#[test]
fn replace_child_self_preserves_node_order_identity_and_observer() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const p = document.getElementById('p');
                    const a = document.getElementById('a');
                    const b = document.getElementById('b');
                    const mo = new MutationObserver(() => {});
                    mo.observe(p, { childList: true });
                    const ret = p.replaceChild(a, a);
                    const recs = mo.takeRecords();
                    return [
                        ret === a,
                        p.children.length,
                        p.children[0] === a,
                        p.children[1] === b,
                        a.parentNode === p,
                        b.parentNode === p,
                        recs.length,
                        recs[0] ? recs[0].removedNodes.length : -1,
                        recs[0] && recs[0].removedNodes[0] === a,
                        recs[0] ? recs[0].addedNodes.length : -1,
                        recs[0] && recs[0].addedNodes[0] === a,
                    ].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(result, "true|2|true|true|true|true|1|1|true|1|true");
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn replace_child_sibling_moves_preserves_order_and_mirror() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const p = document.getElementById('p');
                    const a = document.getElementById('a');
                    const b = document.getElementById('b');
                    const c = document.createElement('span');
                    c.id = 'c';
                    p.appendChild(c);
                    // Replace a with its nextSibling b: [a, b, c] -> [b, c]
                    const ret1 = p.replaceChild(b, a);
                    const ids1 = Array.from(p.children).map(n => n.id).join(',');
                    // Replace c with preceding sibling b: [b, c] -> [b]
                    const ret2 = p.replaceChild(b, c);
                    const ids2 = Array.from(p.children).map(n => n.id).join(',');
                    return [
                        ret1 === a,
                        a.parentNode === null,
                        ids1,
                        ret2 === c,
                        c.parentNode === null,
                        ids2,
                        b.parentNode === p,
                    ].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(result, "true|true|b,c|true|true|b|true");
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn insert_before_self_preserves_order_parent_and_observer() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const p = document.getElementById('p');
                    const a = document.getElementById('a');
                    const b = document.getElementById('b');
                    const mo = new MutationObserver(() => {});
                    mo.observe(p, { childList: true });
                    const ret = p.insertBefore(a, a);
                    const recs = mo.takeRecords();
                    const removedMatches = recs.some(
                        r => r.removedNodes.length === 1 && r.removedNodes[0] === a
                    );
                    const addedMatches = recs.some(
                        r => r.addedNodes.length === 1 && r.addedNodes[0] === a
                    );
                    return [
                        ret === a,
                        p.children.length,
                        p.children[0] === a,
                        p.children[1] === b,
                        a.parentNode === p,
                        b.parentNode === p,
                        removedMatches,
                        addedMatches,
                    ].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(result, "true|2|true|true|true|true|true|true");
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn style_wrapper_stays_live_across_set_and_remove_attribute() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const a = document.getElementById('a');
                    const saved = a.style;
                    a.setAttribute('style', 'color: red');
                    const afterSet = [
                        saved === a.style,
                        saved.color,
                        saved.getPropertyValue('color'),
                        saved.cssText,
                    ].join(',');
                    saved.width = '16px';
                    const attr = a.getAttribute('style') || '';
                    const afterWidth = [
                        saved.color,
                        saved.width,
                        attr.includes('color: red'),
                        attr.includes('width: 16px'),
                    ].join(',');
                    a.removeAttribute('style');
                    const afterRemove = [
                        saved.color,
                        saved.width,
                        saved.cssText,
                    ].join(',');
                    return [afterSet, afterWidth, afterRemove].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(result, "true,red,red,color: red|red,16px,true,true|,,");
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn classlist_and_style_writes_emit_mutation_observer_attribute_records() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const a = document.getElementById('a');
                    const mo = new MutationObserver(() => {});
                    mo.observe(a, { attributes: true, attributeOldValue: true });

                    a.setAttribute('title', 'hello');
                    const r1 = mo.takeRecords();

                    a.classList.add('one', 'two');
                    const r2 = mo.takeRecords();

                    a.style.color = 'red';
                    const r3 = mo.takeRecords();

                    a.classList.remove('one');
                    const r4 = mo.takeRecords();

                    a.classList.replace('absent', 'x');
                    const r5 = mo.takeRecords();

                    a.style.setProperty('width', '16px');
                    const r6 = mo.takeRecords();

                    const removedVal = a.style.removeProperty('color');
                    const r7 = mo.takeRecords();

                    a.style.cssText = '';
                    const r8 = mo.takeRecords();

                    a.style.removeProperty('nonexistent');
                    const r9 = mo.takeRecords();

                    return [
                        r1.length + ':' + (r1[0]?.attributeName || ''),
                        r2.length + ':' + (r2[0]?.attributeName || ''),
                        r3.length + ':' + (r3[0]?.attributeName || ''),
                        r4.length + ':' + (r4[0]?.attributeName || '') + ':' + (r4[0]?.oldValue || ''),
                        r5.length,
                        r6.length + ':' + (r6[0]?.attributeName || ''),
                        r7.length + ':' + removedVal,
                        r8.length + ':' + (r8[0]?.attributeName || ''),
                        r9.length,
                    ].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(
            result,
            "1:title|1:class|1:style|1:class:one two|0|1:style|1:red|1:style|0"
        );
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn inner_html_emits_child_list_mutation_record_with_removed_and_added_nodes() {
    run_in_all_modes(|mode| {
        let (mut runtime, _dom, render_doc) = setup_runtime(mode);
        let result = runtime
            .eval_to_string(
                r#"(() => {
                    const p = document.getElementById('p');
                    const a = document.getElementById('a');
                    const b = document.getElementById('b');
                    const mo = new MutationObserver(() => {});
                    mo.observe(p, { childList: true });

                    p.innerHTML = '<i>ok</i>';
                    const r1 = mo.takeRecords();
                    const added = p.firstChild;

                    p.innerHTML = '';
                    const r2 = mo.takeRecords();

                    p.innerHTML = '';
                    const r3 = mo.takeRecords();

                    return [
                        r1.length,
                        r1[0] ? r1[0].removedNodes.length : -1,
                        r1[0] && r1[0].removedNodes[0] === a && r1[0].removedNodes[1] === b,
                        r1[0] ? r1[0].addedNodes.length : -1,
                        r1[0] && r1[0].addedNodes[0] === added,
                        added && added.tagName,
                        a.parentNode === null,
                        b.parentNode === null,
                        r2.length,
                        r2[0] ? r2[0].removedNodes.length : -1,
                        r2[0] && r2[0].removedNodes[0] === added,
                        r2[0] ? r2[0].addedNodes.length : -1,
                        r3.length,
                    ].join('|');
                })()"#,
            )
            .expect("script should succeed");
        assert_eq!(result, "1|2|true|1|true|I|true|true|1|1|true|0|0");
        check_mirror(&mut runtime, &render_doc);
    });
}

#[test]
fn character_data_edit_preserves_identity_and_reports_the_old_value() {
    run_in_all_modes(|mode| {
        let (mut runtime, _, render_doc) = setup_runtime(mode);
        let result = runtime.eval_to_string(r#"(() => {
            const parent = document.getElementById('a');
            const text = parent.firstChild;
            const observer = new MutationObserver(() => {});
            observer.observe(parent, { subtree: true, characterData: true,
                                       characterDataOldValue: true });
            text.textContent = 'edited';
            const records = observer.takeRecords();
            return parent.firstChild === text && parent.textContent === 'edited'
                && records.length === 1 && records[0].target === text && records[0].oldValue === 'a';
        })()"#).unwrap();
        assert_eq!(result, "true");
        check_mirror(&mut runtime, &render_doc);
    });
}
