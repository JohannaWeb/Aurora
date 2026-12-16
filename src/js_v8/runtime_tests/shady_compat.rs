use super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn v8_shadycss_lite_rewrites_host_and_slotted_selectors() {
    // ShadyCSS-lite rewrites shadow-scoped selectors to target the flattened
    // (synthetic, no-native-shadow) render tree, scoped by the component tag.
    let mut runtime = V8Runtime::new(blank_dom());
    // The CSS fixtures below contain no single quotes, so they embed directly.
    let mut scope_css = |css: &str| {
        runtime.eval_with_internals(&format!(
            "__aurora.__aurora_shadycss__.scopeCss('{css}', 'x-foo')"
        ))
    };

    // :host -> tag ; :host(sel) -> tagsel
    assert_eq!(
        scope_css(":host { color: red; }"),
        Ok("x-foo{ color: red; }".to_string())
    );
    assert_eq!(
        scope_css(":host(.dark) { background: black; }"),
        Ok("x-foo.dark{ background: black; }".to_string())
    );
    // ::slotted(sel) -> tag sel (flattened: slotted children are descendants)
    assert_eq!(
        scope_css("::slotted(.a) { color: blue; }"),
        Ok("x-foo .a{ color: blue; }".to_string())
    );
    // Component-internal selectors are scoped as descendants of the host tag.
    assert_eq!(
        scope_css(".inner { color: green; }"),
        Ok("x-foo .inner{ color: green; }".to_string())
    );
    // Global selectors that define resets/variables must not be scoped (the
    // selector is preserved verbatim; only surrounding whitespace is trimmed).
    assert_eq!(
        scope_css(":root { --x: 1; }"),
        Ok(":root{ --x: 1; }".to_string())
    );
}

// ─── Task 5.1 / 5.2: ShadyCSS instrumentation + warning ──────────────────────

#[test]
fn v8_shadycss_diagnostics_are_gated_behind_debug_flag() {
    // Without the debug flag, no diagnostics are recorded; with it on, selector
    // rewrites and at-rule passthroughs are captured on the diagnostics buffer.
    let mut runtime = V8Runtime::new(blank_dom());

    // Gated off by default.
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const sc = __aurora.__aurora_shadycss__;
                sc.diagnostics.length = 0;
                sc.scopeCss(':host { color: red; } @keyframes spin { from {} }', 'x-comp');
                return String(sc.diagnostics.length);
            })()"#
        ),
        Ok("0".to_string())
    );

    // Enabled: selector rewrite + at-rule passthrough are recorded.
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const sc = __aurora.__aurora_shadycss__;
                __aurora.__aurora_debug_shadycss__ = true;
                sc.diagnostics.length = 0;
                sc.scopeCss(':host { color: red; } @keyframes spin { from {} }', 'x-comp');
                const kinds = sc.diagnostics.map(d => d.kind).sort().join(',');
                const sel = sc.diagnostics.find(d => d.kind === 'selector');
                return kinds + '|' + (sel ? sel.from + '=>' + sel.to + '@' + sel.component : 'no-sel');
            })()"#
        ),
        Ok("at-rule-passthrough,selector|:host=>x-comp@x-comp".to_string())
    );
}

#[test]
fn v8_shadycss_emits_once_per_page_warning() {
    // The synthetic-rewriting warning fires once per page regardless of how many
    // times the rewriter runs.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const sc = __aurora.__aurora_shadycss__;
                const before = sc.warningCount;
                sc.scopeCss(':host { color: red; }', 'x-a');
                sc.scopeCss('.inner { color: blue; }', 'x-b');
                sc.scopeCss(':host(.x) { color: green; }', 'x-c');
                return before + '|' + sc.warningCount;
            })()"#
        ),
        Ok("0|1".to_string())
    );
}

#[test]
fn v8_shadydom_logical_roots_and_stamps_are_not_adopted_or_redirected() {
    let dom = blank_dom();
    let identity = test_identity();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
            .expect("render document should build"),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc.clone()));

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                let connected = 0;
                class XShadyChild extends HTMLElement {
                    connectedCallback() { connected++; }
                }
                customElements.define('x-shady-child', XShadyChild);

                const host = document.createElement('x-shady-host');
                document.body.appendChild(host);

                const logicalRoot = document.createDocumentFragment();
                const child = document.createElement('x-shady-child');
                child.__dataHost = host;
                logicalRoot.appendChild(child);
                host.root = logicalRoot;
                customElements.__aurora_track_custom_element__(child);

                const shadyAttachType = typeof host.__shady_attachShadow;

                const shadowHost = document.createElement('div');
                document.body.appendChild(shadowHost);
                const nativeRoot = shadowHost.attachShadow({ mode: 'open' });
                const lightText = document.createTextNode('light');
                Node.prototype.appendChild.call(shadowHost, lightText);

                return [
                    shadyAttachType,
                    host.shadowRoot === null,
                    logicalRoot.host === undefined,
                    child.parentNode === logicalRoot,
                    connected,
                    lightText.parentNode === shadowHost,
                    nativeRoot.childNodes.length,
                ].join('|');
            })()"#
        ),
        Ok("undefined|true|true|true|0|true|0".to_string())
    );
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime
            .eval_to_string("document.querySelector('x-shady-host').root.firstChild.isConnected"),
        Ok("false".to_string())
    );
    render_doc.borrow().validate_mirror_integrity().unwrap();
}
