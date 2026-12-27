use super::{blank_dom, runtime_with_render_doc, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn v8_text_node_move_detaches_from_previous_parent() {
    let html = "<html><body><div id='p1'>hello</div><div id='p2'></div></body></html>";
    let mut runtime = V8Runtime::new(Parser::new(html).parse_document());

    runtime
        .execute(
            r#"
        const p1 = document.getElementById('p1');
        const p2 = document.getElementById('p2');
        const text = p1.firstChild;
        p2.appendChild(text);
    "#,
        )
        .unwrap();

    // The text node should no longer be a child of p1
    assert_eq!(
        runtime.eval_to_string("document.getElementById('p1').childNodes.length"),
        Ok("0".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.getElementById('p2').childNodes.length"),
        Ok("1".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.getElementById('p2').firstChild.textContent"),
        Ok("hello".to_string())
    );
}

#[test]
fn v8_detached_attribute_mutation_delivers_observer_records_without_rebuild() {
    let dom = blank_dom();
    let identity = test_identity();
    let render_doc = BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
        .expect("render document should build");
    let mut runtime = V8Runtime::with_render_document(dom, Some(Rc::new(RefCell::new(render_doc))));

    runtime
        .execute(
            r#"
            globalThis.hits = 0;
            const t = document.createElement('div');
            const mo = new MutationObserver((recs) => { globalThis.hits += recs.length; });
            mo.observe(t, { attributes: true });
            t.setAttribute('data-x', '1');
            "#,
        )
        .unwrap();

    assert!(runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("globalThis.hits"),
        Ok("1".to_string())
    );
    assert_eq!(runtime.take_snapshot_rebuild_reason(), None);
}

// ─── Task 4.2: core Shadow DOM semantics ────────────────────────────────────

#[test]
fn v8_set_text_content_on_text_node_syncs_without_reborrow_panic() {
    // Regression: the SetTextContent dispatcher held `node.borrow_mut()` across
    // the render-sync call. `sync_text_node` re-borrows the node via `parent_ptr`
    // / `is_shadow_root_node`, which aborted the process with "RefCell already
    // mutably borrowed". YouTube hit this immediately because Polymer rewrites
    // `textContent` on text nodes during hydration. Requires a render document so
    // the sync path actually runs.
    let dom = Parser::new("<html><body><div id='t'>before</div></body></html>").parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const t = document.getElementById('t');
                const textNode = t.firstChild;
                textNode.textContent = 'after';
                return t.textContent;
            })()"#
        ),
        Ok("after".to_string())
    );
}

/// Real Comment nodes: nodeType 8, `#comment` nodeName, CharacterData
/// surface, exclusion from parent textContent, deep-clone fidelity, and use
/// as an insertBefore anchor. Polymer's dom-if/dom-repeat rely on comment
/// markers and on childNodes indices staying exactly as recorded at
/// template-parse time, so comments must be first-class nodes rather than
/// approximated with text nodes (nodeType 3), as they were historically.
#[test]
fn v8_supports_comment_nodes() {
    let dom = blank_dom();
    let identity = test_identity();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
            .expect("render document should build"),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc.clone()));

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const c = document.createComment('marker');
                const parts = [];
                parts.push(c.nodeType);
                parts.push(c.nodeName);
                parts.push(c.data);
                parts.push(c.textContent);

                const div = document.createElement('div');
                div.appendChild(document.createTextNode('a'));
                div.appendChild(c);
                div.appendChild(document.createTextNode('b'));
                document.body.appendChild(div);
                parts.push(div.childNodes.length);
                parts.push(div.textContent);

                c.textContent = 'renamed';
                parts.push(c.data);

                const clone = div.cloneNode(true);
                parts.push(clone.childNodes.length);
                parts.push(clone.childNodes[1].nodeType);
                parts.push(clone.childNodes[1].data);

                const span = document.createElement('span');
                div.insertBefore(span, c);
                parts.push(div.childNodes.length);
                parts.push(div.childNodes[1].nodeName.toLowerCase());
                parts.push(div.childNodes[2].nodeType);
                return parts.join('|');
            })()"#,
        ),
        Ok("8|#comment|marker|marker|3|ab|renamed|3|8|renamed|4|span|8".to_string())
    );

    render_doc.borrow().validate_mirror_integrity().unwrap();
}

/// Comments written via innerHTML survive the HTML parser as real comment
/// nodes and serialize back out as `<!-- -->` markup.
#[test]
fn v8_parses_and_serializes_comments_in_inner_html() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const div = document.createElement('div');
                div.innerHTML = '<span>x</span><!--mark--><b>y</b>';
                const kinds = [];
                for (let i = 0; i < div.childNodes.length; i++) {
                    kinds.push(div.childNodes[i].nodeType);
                }
                return kinds.join(',') + '|' + div.innerHTML;
            })()"#,
        ),
        Ok("1,8,1|<span>x</span><!--mark--><b>y</b>".to_string())
    );
}

#[test]
fn v8_deep_clone_preserves_template_content() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const template = document.createElement('template');
                template.innerHTML = '<section><span>inside</span></section>';
                const clone = template.cloneNode(true);
                return [
                    template.content.childNodes.length,
                    clone.content.childNodes.length,
                    clone.content.firstChild.localName,
                    clone.content.firstChild.textContent,
                ].join('|');
            })()"#,
        ),
        Ok("1|1|section|inside".to_string())
    );
}

#[test]
fn v8_insertions_that_would_corrupt_the_tree_throw() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const err = f => {
                try { f(); return 'none'; }
                catch (e) { return e instanceof DOMException ? e.name : 'other:' + e; }
            };
            const outer = document.createElement('div');
            const inner = outer.appendChild(document.createElement('span'));
            const leaf = inner.appendChild(document.createElement('b'));
            const text = document.createTextNode('t');
            const doc = document.documentElement.parentNode;
            const extra = document.createElement('i');
            return [
                err(() => inner.appendChild(outer)),
                err(() => leaf.insertBefore(inner, null)),
                err(() => inner.replaceChild(outer, leaf)),
                err(() => outer.appendChild(outer)),
                err(() => text.appendChild(extra)),
                err(() => outer.appendChild(doc)),
                err(() => inner.append(extra, outer)),
                err(() => leaf.replaceWith(outer)),
                err(() => leaf.before(inner)),
                // Nothing was half-inserted. `append` first gathers its
                // arguments into a new fragment (DOM "convert nodes into a
                // node"), so extra and outer stay in that detached fragment
                // when the insertion is then rejected, as in browsers.
                outer.parentNode.nodeType === 11, inner.parentNode === outer, leaf.parentNode === inner,
                extra.parentNode === outer.parentNode, inner.childNodes.length,
                // Valid insertions still work.
                err(() => outer.appendChild(leaf)), leaf.parentNode === outer,
            ].join('|');
            })()"#
        ),
        Ok(["HierarchyRequestError"; 9].join("|") + "|true|true|true|true|1|none|true")
    );
}

#[test]
fn v8_fragment_self_append_throws_hierarchy_request_error() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const f = document.createElement('div').ownerDocument.createDocumentFragment();
            const child = f.appendChild(document.createElement('p'));
            let errName = 'none';
            try {
                f.appendChild(f);
            } catch (e) {
                errName = e instanceof DOMException ? e.name : String(e);
            }
            return [errName, f.childNodes.length, child.parentNode === f].join('|');
            })()"#
        ),
        Ok("HierarchyRequestError|1|true".into())
    );
}

#[test]
fn v8_text_content_replaces_all_children() {
    let dom = Parser::new("<div id=box><p>old</p></div>").parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    let result = runtime.eval_to_string(
        r#"(() => {
            const log = [];
            customElements.define('x-old', class extends HTMLElement {
                connectedCallback() { log.push('connected'); }
                disconnectedCallback() { log.push('disconnected'); }
            });
            const box = document.getElementById('box');
            const old = box.appendChild(document.createElement('x-old'));
            const observer = new MutationObserver(() => {});
            observer.observe(box, { childList: true });
            box.textContent = 'new';
            const [record] = observer.takeRecords();
            log.push(old.isConnected, old.parentNode, box.innerHTML);
            log.push(record.removedNodes.length, record.addedNodes.length);
            old.setAttribute('class', 'gone');
            box.textContent = '';
            log.push(box.childNodes.length, box.firstChild, document.textContent);
            box.textContent = '';
            log.push(observer.takeRecords().length);
            return log.join(' ');
        })()"#,
    );
    assert_eq!(
        result.as_deref(),
        Ok("connected disconnected false  new 2 1 0   1")
    );
    assert_eq!(runtime.take_snapshot_rebuild_reason(), None);
}

#[test]
fn trees_end_at_shadow_roots_and_template_contents() {
    let dom = Parser::new("<!doctype html><body><p id=host></p></body>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    let script = "(() => {
        const seen = [];
        const fails = (edit) => { try { edit(); return 'done'; } catch (error) { return error.name; } };
        const host = document.getElementById('host');
        const inner = host.attachShadow({ mode: 'open' }).appendChild(document.createElement('i'));
        seen.push(document.contains(host), host.contains(inner), host.shadowRoot.contains(inner));
        seen.push(fails(() => inner.append(host)));

        const fragment = document.createDocumentFragment();
        const template = fragment.appendChild(document.createElement('template'));
        template.innerHTML = '<b></b><u></u>';
        const bold = template.content.firstChild;
        seen.push(template.contains(bold), fails(() => template.content.append(template)));
        fragment.insertBefore(template.content, template);
        seen.push(Array.from(fragment.childNodes, (node) => node.localName).join('+'));
        seen.push(fragment.contains(bold), template.content.childNodes.length);
        seen.push(fails(() => bold.append(fragment)));
        return seen.join(' ');
    })()";
    assert_eq!(
        runtime.eval_to_string(script).unwrap(),
        "true false true HierarchyRequestError false HierarchyRequestError b+u+template true 0 \
         HierarchyRequestError"
    );
}
