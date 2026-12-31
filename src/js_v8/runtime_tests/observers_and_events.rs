use super::blank_dom;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_mutation_observer_reports_childlist_and_attributes() {
    // Regression: MutationObserver used to be a never-firing JS stub.
    let dom = Parser::new("<html><body><div id='t'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            globalThis.records = [];
            const t = document.getElementById('t');
            const mo = new MutationObserver((recs) => {
                for (const r of recs) {
                    records.push(r.type + ':added=' + r.addedNodes.length
                        + ':removed=' + r.removedNodes.length
                        + ':target=' + (r.target && r.target.id)
                        + ':attr=' + r.attributeName);
                }
            });
            mo.observe(t, { childList: true, attributes: true });
            t.appendChild(document.createElement('span'));
            t.setAttribute('data-x', '1');
            "#,
        )
        .unwrap();

    // Records are delivered when the event loop is pumped.
    assert!(runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("globalThis.records.join('|')"),
        Ok("childList:added=1:removed=0:target=t:attr=null|attributes:added=0:removed=0:target=t:attr=data-x"
            .to_string())
    );

    // After disconnect, no further records are delivered.
    runtime
        .execute(
            "mo.disconnect(); globalThis.records = []; t.appendChild(document.createElement('b'));",
        )
        .unwrap();
    assert!(!runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("globalThis.records.length"),
        Ok("0".to_string())
    );
}

#[test]
fn v8_mutation_observer_subtree_observes_descendants() {
    let dom = Parser::new("<html><body><div id='root'><div id='mid'></div></div></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime
        .execute(
            r#"
            globalThis.hits = 0;
            const root = document.getElementById('root');
            const mid = document.getElementById('mid');
            const mo = new MutationObserver((recs) => { globalThis.hits += recs.length; });
            mo.observe(root, { childList: true, subtree: true });
            mid.appendChild(document.createElement('span')); // mutation on a descendant
            "#,
        )
        .unwrap();
    assert!(runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("globalThis.hits"),
        Ok("1".to_string())
    );
}

#[test]
fn v8_mutation_observer_delivers_character_data_and_old_values() {
    let dom = Parser::new("<html><body><div id='host'>hello</div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime
        .execute(
            r#"
            globalThis.recs = [];
            const host = document.getElementById('host');
            const detached = document.createTextNode('init');
            const mo = new MutationObserver((recs) => {
                for (const r of recs) {
                    recs_log = r.type + ':' + r.oldValue + ':' + (r.target === detached ? 'detached' : r.target.nodeName);
                    globalThis.recs.push(recs_log);
                }
            });
            mo.observe(detached, { characterData: true, characterDataOldValue: true });
            mo.observe(host, { characterData: true, subtree: true });
            detached.textContent = '1';
            detached.data = '2';
            host.firstChild.data = 'world';
            "#,
        )
        .unwrap();
    assert!(runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("globalThis.recs.join('|')"),
        Ok("characterData:init:detached|characterData:1:detached|characterData:null:#text".into())
    );
}

#[test]
fn v8_event_target_capture_once_and_remove() {
    // Exercises the JS EventTarget: capture-phase ordering, `once`, and
    // removeEventListener — all on real DOM nodes.
    let dom =
        Parser::new("<html><body><div id='outer'><span id='inner'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    // Capture fires on ancestors before the target; `once` auto-removes.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const outer = document.getElementById('outer');
                const inner = document.getElementById('inner');
                const order = [];
                outer.addEventListener('go', () => order.push('outer-capture'), { capture: true });
                inner.addEventListener('go', () => order.push('inner-target'));
                inner.dispatchEvent(new CustomEvent('go', { bubbles: true }));
                return order.join('>');
            })()"#
        ),
        Ok("outer-capture>inner-target".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const inner = document.getElementById('inner');
                let n = 0;
                inner.addEventListener('once-evt', () => n++, { once: true });
                inner.dispatchEvent(new CustomEvent('once-evt'));
                inner.dispatchEvent(new CustomEvent('once-evt'));
                let m = 0;
                const h = () => m++;
                inner.addEventListener('rm-evt', h);
                inner.removeEventListener('rm-evt', h);
                inner.dispatchEvent(new CustomEvent('rm-evt'));
                return n + '|' + m;
            })()"#
        ),
        Ok("1|0".to_string())
    );
}

#[test]
fn v8_dispatch_event_fires_window_and_document_listeners() {
    // Regression: window/document `dispatchEvent` used to be no-op polyfill stubs,
    // so listeners registered via addEventListener never fired.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                let win=false, doc=false;
                window.addEventListener('w-evt', () => { win = true; });
                document.addEventListener('d-evt', () => { doc = true; });
                window.dispatchEvent(new CustomEvent('w-evt'));
                document.dispatchEvent(new CustomEvent('d-evt'));
                return win + '|' + doc;
            })()"#
        ),
        Ok("true|true".to_string())
    );
}

#[test]
fn v8_event_subclasses_survive_wrapped_global_event() {
    // Regression: ShadyDOM replaces window.Event/CustomEvent with wrappers that
    // return `new Original(...)`. CustomEvent used to initialize via
    // `globalThis.Event.call(this)`, which then hit the wrapper and put
    // type/bubbles on a discarded object, so no listener ever matched.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                ['Event', 'CustomEvent', 'MouseEvent'].forEach(name => {
                    const Original = window[name];
                    const Wrapped = function(type, init) {
                        const e = new Original(type, init);
                        e.__composed = !!(init && init.composed);
                        return e;
                    };
                    Wrapped.prototype = Original.prototype;
                    window[name] = Wrapped;
                });
                const custom = new CustomEvent('ping', { bubbles: true, detail: 7 });
                const mouse = new MouseEvent('click', { bubbles: true });
                const el = document.createElement('div');
                document.body.appendChild(el);
                let hits = 0;
                document.addEventListener('ping', () => { hits++; });
                el.dispatchEvent(custom);
                return [custom.type, custom.bubbles, custom.detail, mouse.type, hits].join('|');
            })()"#
        ),
        Ok("ping|true|7|click|1".to_string())
    );
}

#[test]
fn v8_composed_event_reaches_shadow_host() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const root = host.attachShadow({ mode: 'open' });
                const child = document.createElement('span');
                root.appendChild(child);
                let hostCount = 0;
                host.addEventListener('shadow-ping', () => { hostCount++; });
                child.dispatchEvent(new CustomEvent('shadow-ping', { bubbles: true, composed: true }));
                return String(hostCount);
            })()"#
        ),
        Ok("1".to_string())
    );
}

#[test]
fn v8_dispatch_event_sets_composed_path() {
    let dom =
        Parser::new("<html><body><div id='outer'><span id='inner'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const outer = document.getElementById('outer');
                const inner = document.getElementById('inner');
                let result = '';
                outer.addEventListener('path-ping', event => {
                    const path = event.composedPath();
                    result = (path[0] === inner) + '|' + path.some(node => node === outer);
                });
                inner.dispatchEvent(new CustomEvent('path-ping', { bubbles: true, composed: true }));
                return result;
            })()"#
        ),
        Ok("true|true".to_string())
    );
}

#[test]
fn v8_dispatch_event_bubbles_to_ancestors_and_document() {
    // Regression: element dispatch fired only the target's own listeners. A
    // bubbling event must reach ancestor elements and document-level listeners.
    let dom =
        Parser::new("<html><body><div id='outer'><span id='inner'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const outer = document.getElementById('outer');
                const inner = document.getElementById('inner');
                let onOuter=false, onDoc=false, onTarget=false;
                inner.addEventListener('ping', () => { onTarget = true; });
                outer.addEventListener('ping', () => { onOuter = true; });
                document.addEventListener('ping', () => { onDoc = true; });
                inner.dispatchEvent(new CustomEvent('ping', { bubbles: true }));
                return [onTarget, onOuter, onDoc].join('|');
            })()"#
        ),
        Ok("true|true|true".to_string())
    );

    // A non-bubbling event must NOT reach ancestors.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const outer = document.getElementById('outer');
                const inner = document.getElementById('inner');
                let onOuter=false;
                outer.addEventListener('solo', () => { onOuter = true; });
                inner.dispatchEvent(new CustomEvent('solo', { bubbles: false }));
                return String(onOuter);
            })()"#
        ),
        Ok("false".to_string())
    );
}

#[test]
fn window_has_the_webidl_prototype_chain() {
    let mut runtime = V8Runtime::new(super::blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const chain = [];
                for (let o = Object.getPrototypeOf(window); o; o = Object.getPrototypeOf(o)) {
                    chain.push(Object.prototype.toString.call(o).slice(8, -1));
                }
                const own = ['addEventListener', 'removeEventListener', 'dispatchEvent',
                    '__shady_native_addEventListener']
                    .filter(n => Object.prototype.hasOwnProperty.call(window, n));
                let fired = 0;
                window.addEventListener('ping', () => fired++);
                window.dispatchEvent(new Event('ping'));
                return [chain.join('>'), window instanceof Window, window instanceof EventTarget,
                    Object.prototype.toString.call(window), own.join(), fired].join('|');
            })()"#
        ),
        Ok("Window>WindowProperties>EventTarget>Object|true|true|[object Window]||1".to_string())
    );
}

#[test]
fn listeners_leave_no_own_properties_on_targets() {
    let dom = Parser::new(
        "<html><body><button id='b' onclick='globalThis.inline = 1'></button></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const b = document.getElementById('b');
                let heard = 0;
                b.addEventListener('click', () => heard++);
                window.addEventListener('click', () => heard++);
                b.dispatchEvent(new Event('click', { bubbles: true }));
                const own = [b, document, window].map(t => Object.getOwnPropertyNames(t)
                    .filter(n => /ael|oncache/.test(n)).length);
                return [heard, globalThis.inline, own.join()].join('|');
            })()"#
        ),
        Ok("2|1|0,0,0".to_string())
    );
}

#[test]
fn event_handler_attributes_are_native_accessors() {
    let dom = Parser::new("<html><body><button id='b' onclick='globalThis.inline = 1'></button><div id='d'></div></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const d = document.getElementById('d');
                const desc = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'onclick');
                let heard = 0;
                d.onclick = () => heard++;
                d.dispatchEvent(new Event('click'));
                d.onclick = 'not a function';
                d.dispatchEvent(new Event('click'));
                window.onpopstate = () => heard += 10;
                window.dispatchEvent(new Event('popstate'));
                document.getElementById('b').dispatchEvent(new Event('click'));
                return ['onclick' in d, 'onkeydown' in document, 'onunhandledrejection' in window,
                    'ontouchstart' in window, typeof desc.get, desc.get.name, d.onclick,
                    heard, globalThis.inline,
                    Object.getOwnPropertyNames(d).filter(n => n.startsWith('on')).length,
                    Object.getOwnPropertyDescriptor(window, 'onload').get !== undefined].join('|');
            })()"#
        ),
        Ok("true|true|true|false|function|get onclick||11|1|0|true".to_string())
    );
}

/// <https://dom.spec.whatwg.org/#interface-document>, "get the parent"
#[test]
fn only_its_own_load_event_reaches_the_window() {
    let mut runtime = V8Runtime::new(Parser::new("<body><img></body>").parse_document());
    let script = "const seen = [];
        for (const type of ['load', 'error'])
            addEventListener(type, e => seen.push(type + ' ' + e.composedPath().length), true);
        const image = document.querySelector('img');
        document.addEventListener('load', () => seen.push('document'), true);
        image.dispatchEvent(new Event('load'));
        image.dispatchEvent(new Event('error'));
        document.dispatchEvent(new Event('load', { bubbles: true }));
        window.dispatchEvent(new Event('load'));
        seen.join(', ')";
    assert_eq!(
        runtime.eval_to_string(script).unwrap(),
        "document, error 5, document, load 1"
    );
}
