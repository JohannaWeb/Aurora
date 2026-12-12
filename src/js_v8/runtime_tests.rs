use super::V8Runtime;
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::js_engine::{EngineKind, JsRuntime, create_runtime};
use crate::window::SnapshotRebuildReason;
use std::cell::RefCell;
use std::rc::Rc;

#[path = "mirror_mutation_tests.rs"]
mod mirror_mutation_tests;

fn blank_dom() -> crate::dom::NodePtr {
    Parser::new("<html><body></body></html>").parse_document()
}

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::all(),
    )
}

#[test]
fn v8_executes_javascript_and_reports_exceptions() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string("[1, 2, 3].map(x => x * 2).join('-')"),
        Ok("2-4-6".to_string())
    );

    let err = runtime
        .eval_to_string("throw new TypeError('boom')")
        .unwrap_err();
    assert!(err.contains("boom"), "{err}");

    // State persists across execute calls within the same context.
    runtime.eval_to_string("globalThis.counter = 41").unwrap();
    assert_eq!(
        runtime.eval_to_string("++globalThis.counter"),
        Ok("42".to_string())
    );
}

#[test]
fn v8_supports_basic_globals_and_console() {
    let mut runtime = V8Runtime::new(blank_dom());

    // window and self should be aliases for globalThis
    assert_eq!(
        runtime.eval_to_string("window === globalThis"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("self === globalThis"),
        Ok("true".to_string())
    );

    // console.log should be defined (it prints to stdout, so we just check it doesn't throw)
    assert_eq!(
        runtime.eval_to_string("typeof console.log"),
        Ok("function".to_string())
    );
    runtime
        .execute("console.log('Hello from V8!', {a: 1})")
        .unwrap();
}

#[test]
fn v8_structured_clone_follows_html_structured_serialize() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                const source = { date: new Date(5), map: new Map([[1, 'a']]), set: new Set([2]),
                    re: /x/g, bytes: new Uint8Array([7, 8]), big: 3n, undef: undefined, nested: {} };
                source.self = source;
                source.list = [source.nested, source.nested];
                const c = structuredClone(source);
                const shape = [
                    c !== source, c.self === c, c.date instanceof Date && c.date.getTime(),
                    c.map.get(1), c.set.has(2), String(c.re), c.bytes[1], typeof c.big,
                    'undef' in c, c.list[0] === c.list[1], c.nested !== source.nested,
                ].join('|');
                const errors = [() => {}, Symbol('s'), document.body, { f() {} }].map(value => {
                    try { structuredClone(value); return 'cloned'; }
                    catch (e) { return e instanceof DOMException && e.name; }
                });
                return shape + ' :: ' + errors.join(',') + ' :: ' + structuredClone(4) + structuredClone('s');
            })()"#,
            )
            .unwrap(),
        "true|true|5|a|true|/x/g|8|bigint|true|true|true :: DataCloneError,DataCloneError,DataCloneError,DataCloneError :: 4s"
    );
}

#[test]
fn v8_supports_timers_and_raf() {
    let mut runtime = V8Runtime::new(blank_dom());
    let now = std::time::Instant::now();

    // setTimeout
    runtime.execute("globalThis.timeoutFired = false; setTimeout(() => { globalThis.timeoutFired = true; }, 10)").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("false".to_string())
    );

    // Tick with immediate 'now' shouldn't fire it (delay is 10ms)
    runtime.tick(now);
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("false".to_string())
    );

    // Tick after delay should fire it
    runtime.tick(now + std::time::Duration::from_millis(20));
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("true".to_string())
    );

    // requestAnimationFrame
    runtime.execute("globalThis.rafFired = false; requestAnimationFrame((ts) => { globalThis.rafFired = true; globalThis.rafTs = ts; })").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.rafFired"),
        Ok("false".to_string())
    );

    runtime.drain_animation_frame_callbacks(now);
    assert_eq!(
        runtime.eval_to_string("globalThis.rafFired"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("typeof globalThis.rafTs"),
        Ok("number".to_string())
    );
}

#[test]
fn v8_drains_raf_scheduled_from_timer_then_zero_timer() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(
            r#"
            globalThis.chain = [];
            setTimeout(() => {
                chain.push('timer1');
                try {
                    requestAnimationFrame(() => {
                        chain.push('raf');
                        setTimeout(() => chain.push('timer2'));
                    });
                    chain.push('scheduled');
                } catch (e) {
                    chain.push('error:' + e.message);
                }
            });
            "#,
        )
        .unwrap();

    let now = std::time::Instant::now();
    let mut scheduler = crate::runner::event_loop::FrameScheduler::new(now);
    scheduler.run_turn(
        now + std::time::Duration::from_millis(1),
        &mut runtime,
        false,
        |rt| rt.perform_style_and_layout(),
        |_| false,
    );
    scheduler.run_turn(
        now + std::time::Duration::from_millis(2),
        &mut runtime,
        false,
        |rt| rt.perform_style_and_layout(),
        |_| false,
    );

    assert_eq!(
        runtime.eval_to_string("chain.join('|')"),
        Ok("timer1|scheduled|raf|timer2".to_string())
    );
}

#[test]
fn v8_supports_event_listeners() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime.execute("globalThis.eventFired = false; window.addEventListener('test', () => { globalThis.eventFired = true; })").unwrap();
    runtime.fire_dom_content_loaded(); // This fires 'DOMContentLoaded' but not 'test'
    assert_eq!(
        runtime.eval_to_string("globalThis.eventFired"),
        Ok("false".to_string())
    );

    runtime
        .execute(
            "window.addEventListener('DOMContentLoaded', () => { globalThis.eventFired = true; })",
        )
        .unwrap();
    runtime.fire_dom_content_loaded();
    assert_eq!(
        runtime.eval_to_string("globalThis.eventFired"),
        Ok("true".to_string())
    );
}

#[test]
fn v8_lifecycle_events_reach_window_once() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(
            r#"
            globalThis.dclWindowCount = 0;
            globalThis.dclDocumentCount = 0;
            window.addEventListener('DOMContentLoaded', () => { globalThis.dclWindowCount++; });
            document.addEventListener('DOMContentLoaded', () => { globalThis.dclDocumentCount++; });
            "#,
        )
        .unwrap();

    runtime.fire_dom_content_loaded();

    assert_eq!(
        runtime.eval_to_string("globalThis.dclWindowCount + '|' + globalThis.dclDocumentCount"),
        Ok("1|1".to_string())
    );
}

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
fn v8_supports_dom_queries() {
    let dom =
        Parser::new("<html><body><div id='mydiv' class='foo'>Hello</div><p>Para</p></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    // getElementById
    runtime
        .execute("globalThis.el = document.getElementById('mydiv')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.el.tagName"),
        Ok("DIV".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.el.id"),
        Ok("mydiv".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.el.className"),
        Ok("foo".to_string())
    );

    // getElementsByTagName
    runtime
        .execute("globalThis.paras = document.getElementsByTagName('p')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.paras.length"),
        Ok("1".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.paras[0].tagName"),
        Ok("P".to_string())
    );

    // querySelector
    runtime
        .execute("globalThis.q = document.querySelector('.foo')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.q.id"),
        Ok("mydiv".to_string())
    );
}

#[test]
fn v8_supports_extended_dom_methods() {
    let dom =
        Parser::new("<html><body><div id='parent'><div id='child'></div></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    // querySelectorAll
    assert_eq!(
        runtime.eval_to_string("document.querySelectorAll('div').length"),
        Ok("2".to_string())
    );

    // parentNode, firstChild, lastChild
    runtime.execute("globalThis.child = document.getElementById('child'); globalThis.parent = document.getElementById('parent');").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.child.parentNode === globalThis.parent"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.firstChild === globalThis.child"),
        Ok("true".to_string())
    );

    // matches and closest
    assert_eq!(
        runtime.eval_to_string("globalThis.child.matches('#child')"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.child.closest('#parent') === globalThis.parent"),
        Ok("true".to_string())
    );

    // appendChild
    runtime.execute("globalThis.newDiv = document.createElement('div'); globalThis.newDiv.id = 'new-div'; globalThis.parent.appendChild(globalThis.newDiv);").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.querySelectorAll('div').length"),
        Ok("2".to_string())
    ); // parent has #child and #new-div
    assert_eq!(
        runtime.eval_to_string("document.querySelectorAll('div').length"),
        Ok("3".to_string())
    );

    // getAttribute / setAttribute
    runtime
        .execute("globalThis.newDiv.setAttribute('data-test', 'v8')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.getAttribute('data-test')"),
        Ok("v8".to_string())
    );

    // removeChild
    runtime
        .execute("globalThis.parent.removeChild(globalThis.child)")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.querySelectorAll('div').length"),
        Ok("1".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.firstChild.id"),
        Ok("new-div".to_string())
    );

    // textContent
    runtime
        .execute("globalThis.newDiv.appendChild(document.createTextNode('Hello Text'))")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.textContent"),
        Ok("Hello Text".to_string())
    );

    // innerHTML
    runtime
        .execute("globalThis.newDiv.innerHTML = '<span>Nested</span>'")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.querySelectorAll('span').length"),
        Ok("1".to_string())
    );

    // classList
    runtime
        .execute("globalThis.newDiv.classList.add('my-class');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.classList.contains('my-class')"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.className"),
        Ok("my-class".to_string())
    );
    runtime
        .execute("globalThis.newDiv.classList.remove('my-class');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.classList.contains('my-class')"),
        Ok("false".to_string())
    );

    // style
    runtime
        .execute("globalThis.newDiv.style.color = 'red';")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.color"),
        Ok("red".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.getAttribute('style')"),
        Ok("color: red".to_string())
    );
    runtime
        .execute("globalThis.newDiv.style.backgroundColor = 'blue';")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.backgroundColor"),
        Ok("blue".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.getPropertyValue('background-color')"),
        Ok("blue".to_string())
    );
}

#[test]
fn v8_supports_youtube_relevant_element_navigation_surface() {
    let dom = Parser::new(
        "<html><body><section id='root'>text<span id='a'></span><em id='b'></em></section></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const root = document.getElementById('root');
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            [
                root.childElementCount,
                root.firstElementChild.id,
                root.lastElementChild.id,
                a.nextElementSibling.id,
                b.previousElementSibling.id,
                a.parentElement.id,
                root.hasChildNodes(),
                a.isConnected
            ].join('|')
            "#
        ),
        Ok("2|a|b|b|a|root|true|true".to_string())
    );
}

#[test]
fn v8_attributed_string_setup_props_tolerates_inherited_callable_style() {
    // Regression: YouTube's setUpProps reads every declared prop off
    // `rawProps` and throws "Function props must be configured as STATIC, not
    // SIGNAL." when a SIGNAL prop holds a Function. Our bootstrap installs a
    // callable fallback `style` on Object.prototype, so a `yt-attributed-string`
    // whose `rawProps` lacks an own `style` resolves `rawProps.style` to that
    // inherited callable and trips the check. The custom-element hook wraps
    // rawProps in a Proxy that neutralizes such inherited callables.
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            class YtAttributedString extends HTMLElement {
                // A non-function own style so normalizeAttributedStringProps
                // leaves rawProps.style resolving to the inherited callable.
                get style() { return { color: 'red' }; }
                connectedCallback() {
                    this.rawProps = this.rawProps || {};
                    this.setUpProps();
                    this.__setup_ok__ = true;
                }
                setUpProps() {
                    var config = { style: 1, data: 1 };
                    for (var name in config) {
                        if (this.rawProps[name] instanceof Function) {
                            throw new Error(
                                'Function props must be configured as STATIC, not SIGNAL.');
                        }
                    }
                }
            }
            customElements.define('yt-attributed-string', YtAttributedString);
            var el = document.createElement('yt-attributed-string');
            document.body.appendChild(el);
            return String(el.__setup_ok__ === true);
            })()
            "#
        ),
        Ok("true".to_string())
    );
}

#[test]
fn v8_define_mirrors_into_native_registry() {
    let mut runtime = V8Runtime::new(blank_dom());

    // `customElements.define` should populate the native CE registry (Phase 1
    // of the native custom-element-reaction plan). Observed via the
    // `__aurora_ce_is_defined_native` binding.
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            class NativeMirror extends HTMLElement {
                static get observedAttributes() { return ['data-x']; }
                connectedCallback() {}
            }
            const before = String(__aurora_ce_is_defined_native('native-mirror'));
            customElements.define('native-mirror', NativeMirror);
            const after = String(__aurora_ce_is_defined_native('native-mirror'));
            return before + '|' + after;
            })()
            "#
        ),
        Ok("false|true".to_string())
    );
}

#[test]
fn v8_native_upgrade_candidates_collect_subtree_elements() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const host = document.createElement('div');
            const child = document.createElement('x-upgrade-candidate');
            host.appendChild(child);
            const tags = __aurora_ce_upgrade_candidates_native(host)
                .map(node => node.localName)
                .join(',');
            return tags;
            })()
            "#
        ),
        Ok("div,x-upgrade-candidate".to_string())
    );
}

#[test]
fn v8_native_reactions_fire_connected_callback_once() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    // With the CEReactions stack wired, appending a custom element fires
    // connectedCallback before appendChild returns. The backup queue drain is a
    // no-op afterward.
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            globalThis.__cc_calls__ = 0;
            class NativeConnect extends HTMLElement {
                connectedCallback() { globalThis.__cc_calls__++; }
            }
            customElements.define('native-connect', NativeConnect);
            const el = document.createElement('native-connect');
            document.body.appendChild(el);
            return String(globalThis.__cc_calls__);
            })()
            "#
        ),
        Ok("1".to_string()),
        "connectedCallback must fire synchronously at the end of appendChild"
    );

    assert!(!runtime.drain_custom_element_reactions());

    assert_eq!(
        runtime.eval_to_string("String(globalThis.__cc_calls__)"),
        Ok("1".to_string()),
        "connectedCallback must fire exactly once"
    );

    // Draining again with nothing queued is still a no-op.
    assert!(!runtime.drain_custom_element_reactions());
    assert_eq!(
        runtime.eval_to_string("String(globalThis.__cc_calls__)"),
        Ok("1".to_string())
    );
}

#[test]
fn v8_native_reactions_drain_in_mutation_observer_phase() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    // The production event-loop pump still reaches the MutationObserver
    // delivery phase, but the queue should already be empty because the
    // boundary drained synchronously.
    let _ = runtime.eval_to_string(
        r#"
        (() => {
        globalThis.__cc2__ = 0;
        class NcTwo extends HTMLElement { connectedCallback() { globalThis.__cc2__++; } }
        customElements.define('nc-two', NcTwo);
        document.body.appendChild(document.createElement('nc-two'));
        return 'ok';
        })()
        "#,
    );

    assert_eq!(
        runtime.eval_to_string("String(globalThis.__cc2__)"),
        Ok("1".to_string())
    );
    assert!(!runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("String(globalThis.__cc2__)"),
        Ok("1".to_string()),
        "connectedCallback must not fire again during production mutation delivery"
    );
}

#[test]
fn v8_native_reactions_drain_synchronously() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    let _ = runtime.eval_to_string(
        r#"
        (() => {
        globalThis.__sync_calls__ = 0;
        class NativeSync extends HTMLElement {
            connectedCallback() { globalThis.__sync_calls__++; }
        }
        customElements.define('native-sync', NativeSync);
        const el = document.createElement('native-sync');
        document.body.appendChild(el);
        return 'ok';
        })()
        "#,
    );

    // After appendChild (which is a [CEReactions] boundary), connectedCallback should have run synchronously!
    assert_eq!(
        runtime.eval_to_string("String(globalThis.__sync_calls__)"),
        Ok("1".to_string()),
        "connectedCallback must fire synchronously at the end of the appendChild call"
    );
}

#[test]
fn v8_native_reactions_fire_disconnected_callback() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    // Removing a connected custom element fires disconnectedCallback at the
    // end of removeChild. The backup queue drain is a no-op afterward.
    let _ = runtime.eval_to_string(
        r#"
        (() => {
        globalThis.__dc_calls__ = 0;
        class NativeDisconnect extends HTMLElement {
            disconnectedCallback() { globalThis.__dc_calls__++; }
        }
        customElements.define('native-disconnect', NativeDisconnect);
        const el = document.createElement('native-disconnect');
        document.body.appendChild(el);
        document.body.removeChild(el);
        return 'ok';
        })()
        "#,
    );

    assert_eq!(
        runtime.eval_to_string("String(globalThis.__dc_calls__)"),
        Ok("1".to_string()),
        "disconnectedCallback must fire synchronously at the end of removeChild"
    );
    assert!(!runtime.drain_custom_element_reactions());
    assert_eq!(
        runtime.eval_to_string("String(globalThis.__dc_calls__)"),
        Ok("1".to_string()),
        "disconnectedCallback must fire exactly once"
    );
}

#[test]
fn v8_native_reactions_fire_attribute_changed_callback() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    // attributeChangedCallback fires synchronously for observed attributes, with
    // the old (null when absent) and new values, in mutation order.
    let _ = runtime.eval_to_string(
        r#"
        (() => {
        globalThis.__ac_log__ = [];
        class NativeAttr extends HTMLElement {
            static get observedAttributes() { return ['data-x']; }
            attributeChangedCallback(name, oldV, newV) {
                globalThis.__ac_log__.push(name + ':' + oldV + '->' + newV);
            }
        }
        customElements.define('native-attr', NativeAttr);
        const el = document.createElement('native-attr');
        document.body.appendChild(el);
        el.setAttribute('data-x', '1');   // observed: null -> 1
        el.setAttribute('data-y', '2');   // NOT observed -> no callback
        el.setAttribute('data-x', '3');   // observed: 1 -> 3
        el.removeAttribute('data-x');     // observed: 3 -> null
        return 'ok';
        })()
        "#,
    );

    assert_eq!(
        runtime.eval_to_string("globalThis.__ac_log__.join('|')"),
        Ok("data-x:null->1|data-x:1->3|data-x:3->null".to_string())
    );
    assert!(!runtime.drain_custom_element_reactions());
}

/// Genuine native-first upgrade for a `class ... extends HTMLElement`
/// definition: registered directly through `__aurora_ce_define_native`,
/// bypassing `customElements.define`, so the JS shim's own eager
/// `tryUpgrade` (which normally wins the construction race — see
/// `run_upgrade_constructor`'s `wrapper_is_already_upgraded` shortcut) never
/// touches the element. This is the code path every other native-reaction
/// test in this file avoids exercising, since they all go through
/// `customElements.define`/`document.createElement`, both of which the shim
/// intercepts.
///
/// Verifies the full spec order in one pass: the constructor runs, the
/// `HTMLElement` constructor sets the instance's prototype from
/// `new.target` (so `super()` inside a `class` upgrade adopts the existing
/// element rather than minting a detached one — the fix in
/// `PatchedHTMLElement`), and only *after* construction succeeds are
/// `attributeChangedCallback` (for the attribute already present) and
/// `connectedCallback` invoked, in that order, exactly once each.
#[test]
fn v8_native_first_upgrade_constructs_class_style_element_in_spec_order() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                globalThis.__order__ = [];
                const el = document.createElement('x-native-first');
                el.setAttribute('data-x', '1');

                class C extends HTMLElement {
                    constructor() {
                        super();
                        this.__marked__ = true;
                        globalThis.__order__.push('ctor');
                    }
                    static get observedAttributes() { return ['data-x']; }
                    attributeChangedCallback(name, oldV, newV) {
                        globalThis.__order__.push('attr:' + name + ':' + oldV + '->' + newV);
                    }
                    connectedCallback() { globalThis.__order__.push('connected'); }
                }
                // Native-only definition: the JS shim's registry never
                // learns about 'x-native-first', so its own eager upgrade
                // paths (document.createElement's patch, flushPending) find
                // no definition and leave the element alone.
                __aurora_ce_define_native('x-native-first', C);

                document.body.appendChild(el);

                return 'proto=' + (Object.getPrototypeOf(el) === C.prototype) +
                    ' marked=' + !!el.__marked__ +
                    ' state=' + __aurora_ce_state_native(el) +
                    ' order=' + globalThis.__order__.join(',');
            })()"#,
        ),
        Ok("proto=true marked=true state=custom order=ctor,attr:data-x:null->1,connected".to_string())
    );
}

/// The ES5-adapter shape (`function C() { HTMLElement.call(this); }`,
/// Polymer's `custom-elements-es5-adapter` pattern) must upgrade through the
/// same native construction-stack path as a `class` constructor, with no
/// special-casing. Companion to the `class`-style test above.
#[test]
fn v8_native_first_upgrade_constructs_es5_style_element_via_construction_stack() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                globalThis.__es5_order__ = [];
                const el = document.createElement('x-native-first-es5');

                function C() {
                    const self = HTMLElement.call(this) || this;
                    self.__marked__ = true;
                    globalThis.__es5_order__.push('ctor');
                    return self;
                }
                C.prototype = Object.create(HTMLElement.prototype);
                C.prototype.constructor = C;
                C.prototype.connectedCallback = function() {
                    globalThis.__es5_order__.push('connected');
                };
                __aurora_ce_define_native('x-native-first-es5', C);

                document.body.appendChild(el);

                return 'proto=' + (Object.getPrototypeOf(el) === C.prototype) +
                    ' marked=' + !!el.__marked__ +
                    ' state=' + __aurora_ce_state_native(el) +
                    ' order=' + globalThis.__es5_order__.join(',');
            })()"#,
        ),
        Ok("proto=true marked=true state=custom order=ctor,connected".to_string())
    );
}

/// A constructor that throws leaves the element `Failed`, per spec, and the
/// element keeps its original prototype rather than a half-adopted one —
/// without poisoning reactions queued for other elements in the same drain.
#[test]
fn v8_native_first_upgrade_marks_failed_on_throwing_constructor() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const bad = document.createElement('x-native-throws');
                const good = document.createElement('x-native-ok');

                class Bad extends HTMLElement {
                    constructor() { super(); throw new Error('nope'); }
                }
                globalThis.__good_connected__ = 0;
                class Good extends HTMLElement {
                    connectedCallback() { globalThis.__good_connected__++; }
                }
                __aurora_ce_define_native('x-native-throws', Bad);
                __aurora_ce_define_native('x-native-ok', Good);

                const container = document.createElement('div');
                document.body.appendChild(container);
                container.appendChild(bad);
                container.appendChild(good);

                return 'bad=' + __aurora_ce_state_native(bad) +
                    ' good=' + __aurora_ce_state_native(good) +
                    ' goodConnected=' + globalThis.__good_connected__;
            })()"#,
        ),
        Ok("bad=failed good=custom goodConnected=1".to_string())
    );
}

/// Stage 2: a genuinely native-constructed element must get the same Polymer
/// compensation (`created()`, `ready()`) a shim-constructed one gets from
/// `tryUpgrade` — previously `run_upgrade_constructor`'s real-construction
/// branch ran the constructor and moved straight to attribute/connect
/// reactions, calling neither. Both are legacy Polymer lifecycle hooks (not
/// part of the custom-element spec), invoked only when present on the
/// element, so this exercises `afterConstruct`/
/// `__aurora_ce_after_construct_native__` specifically.
#[test]
fn v8_native_first_upgrade_runs_polymer_created_and_ready_hooks() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                globalThis.__hooks_order__ = [];
                const el = document.createElement('x-native-polymer');

                class C extends HTMLElement {
                    constructor() { super(); globalThis.__hooks_order__.push('ctor'); }
                    created() { globalThis.__hooks_order__.push('created'); }
                    ready() { globalThis.__hooks_order__.push('ready'); }
                    connectedCallback() { globalThis.__hooks_order__.push('connected'); }
                }
                __aurora_ce_define_native('x-native-polymer', C);

                document.body.appendChild(el);

                return globalThis.__hooks_order__.join(',');
            })()"#,
        ),
        Ok("ctor,created,ready,connected".to_string())
    );
}

/// `__aurora_ce_has_pending_connected_reaction_native` must report only
/// pending `connectedCallback` reactions, not just "some reaction queued".
/// The JS shim (`connectUpgraded`) defers to the native trampoline when this
/// returns true; a false positive from a queued disconnected/attributeChanged
/// reaction would make it wait for a trampoline call that never comes, losing
/// the connectedCallback entirely. Probe the distinction mid-drain: while the
/// first old child's disconnectedCallback runs, its sibling still has a
/// disconnected reaction queued (must NOT count) and the incoming child has a
/// connected reaction queued (must count).
#[test]
fn v8_native_pending_connected_check_ignores_non_connect_reactions() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const probe = [];
                class XPendOld extends HTMLElement {
                    disconnectedCallback() {
                        if (this.id !== 'first') return;
                        probe.push('sibling=' + __aurora_ce_has_pending_connected_reaction_native(
                            globalThis.__pend_sibling__));
                        probe.push('incoming=' + __aurora_ce_has_pending_connected_reaction_native(
                            globalThis.__pend_incoming__));
                        probe.push('self=' + __aurora_ce_has_pending_connected_reaction_native(this));
                    }
                }
                let incomingConnected = 0;
                class XPendNew extends HTMLElement {
                    connectedCallback() { incomingConnected++; }
                }
                customElements.define('x-pend-old', XPendOld);
                customElements.define('x-pend-new', XPendNew);

                const container = document.createElement('div');
                document.body.appendChild(container);
                const first = document.createElement('x-pend-old');
                first.id = 'first';
                const sibling = document.createElement('x-pend-old');
                container.appendChild(first);
                container.appendChild(sibling);
                globalThis.__pend_sibling__ = sibling;
                const incoming = document.createElement('x-pend-new');
                globalThis.__pend_incoming__ = incoming;

                container.replaceChildren(incoming);
                return probe.join('|') + '|connected=' + incomingConnected;
            })()"#,
        ),
        Ok("sibling=false|incoming=true|self=false|connected=1".to_string()),
        "a queued disconnected reaction must not read as a pending connected reaction"
    );
}

/// YouTube's controller-extraction pattern: the registered class is a thin
/// shell whose prototype has no lifecycle methods, so define-time capture
/// finds nothing; the Polymer instance actually implementing the lifecycle is
/// created lazily on first access of `el.polymerController`. The native
/// insertion path must still fire connectedCallback for such elements —
/// enqueued as `Reaction::DynamicConnected` and resolved through the
/// controller at drain time, with the controller (not the shell) as `this`.
#[test]
fn v8_native_reactions_drive_polymer_controller_connected_callback() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_native_ce_reactions(true);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const log = [];
                class XCtrlShell extends HTMLElement {
                    constructor() {
                        super();
                        const shell = this;
                        let ctrl = null;
                        Object.defineProperty(this, 'polymerController', {
                            configurable: true,
                            get() {
                                if (!ctrl) {
                                    ctrl = {
                                        hostElement: shell,
                                        connectedCallback() {
                                            log.push('connected host=' + this.hostElement.localName +
                                                ' this-is-ctrl=' + (this !== shell));
                                        }
                                    };
                                }
                                return ctrl;
                            }
                        });
                    }
                }
                customElements.define('x-ctrl-shell', XCtrlShell);
                const el = document.createElement('x-ctrl-shell');
                document.body.appendChild(el);
                return log.join('|');
            })()"#,
        ),
        Ok("connected host=x-ctrl-shell this-is-ctrl=true".to_string()),
        "native drain must resolve connectedCallback through polymerController"
    );
}

#[test]
fn v8_never_connected_custom_element_stops_retrying() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            globalThis.connected = 0;
            customElements.define('x-never-connected', class extends HTMLElement {
                connectedCallback() { connected++; }
            });
            globalThis.el = document.createElement('x-never-connected');
            customElements.__aurora_track_custom_element__(el);
            "#,
        )
        .unwrap();
    let mut now = crate::clock::now();
    for _ in 0..20 {
        now += std::time::Duration::from_millis(100);
        runtime.tick(now);
    }
    assert_eq!(runtime.next_deadline(), None, "no retry is left scheduled");
    assert_eq!(
        runtime.eval_to_string("document.body.appendChild(el); String(connected)"),
        Ok("1".to_string()),
        "a real insertion still connects it"
    );
}

#[test]
fn v8_custom_element_connects_only_after_append() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const calls = [];
            class LateConnect extends HTMLElement {
                ready() {
                    calls.push('ready:' + this.isConnected);
                }
                connectedCallback() {
                    calls.push('connected:' + this.isConnected);
                }
            }
            customElements.define('late-connect', LateConnect);
            const el = document.createElement('late-connect');
            const before = calls.join(',');
            document.body.appendChild(el);
            return before + '|' + calls.join(',');
            })()
            "#
        ),
        Ok("ready:false|ready:false,connected:true".to_string())
    );
}

#[test]
fn v8_defers_stamped_child_upgrade_until_polymer_finishes_indexing() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const events = [];
            function StampChild() {
                events.push('child-ctor');
                HTMLElement.call(this);
            }
            StampChild.prototype = Object.create(HTMLElement.prototype);
            StampChild.prototype.constructor = StampChild;
            StampChild.prototype.ready = function() {
                events.push('child-ready');
            };
            StampChild.prototype.connectedCallback = function() {
                globalThis.stampChildConnected = this.isConnected;
            };

            function StampHost() { HTMLElement.call(this); }
            StampHost.prototype = Object.create(HTMLElement.prototype);
            StampHost.prototype.constructor = StampHost;
            StampHost.prototype._stampTemplate = function(template) {
                const fragment = document.importNode(template.content, true);
                events.length = 0;
                events.push('stamp-start');
                const child = fragment.childNodes[0];
                events.push('during:' + !!child.__ce_upgraded__);
                events.push('stamp-end');
                return fragment;
            };
            StampHost.prototype.ready = function() {
                const template = document.createElement('template');
                template.innerHTML = '<x-stamp-child></x-stamp-child>';
                const fragment = this._stampTemplate(template);
                events.push('after:' + !!fragment.firstChild.__ce_upgraded__);
                const child = fragment.firstChild;
                this.appendChild(fragment);
                events.push('parent:' + (this.firstChild === child));
            };

            customElements.define('x-stamp-child', StampChild);
            customElements.define('x-stamp-host', StampHost);
            document.body.appendChild(document.createElement('x-stamp-host'));
            return events.join('|');
            })()
            "#
        ),
        Ok(
            "stamp-start|during:false|stamp-end|child-ctor|child-ready|after:true|parent:true"
                .to_string()
        )
    );
    assert_eq!(
        runtime.eval_to_string("String(globalThis.stampChildConnected)"),
        Ok("true".to_string())
    );
}

#[test]
fn v8_restores_consumed_template_content_when_cached_metadata_is_reused() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
                function ReusedTemplateHost() { HTMLElement.call(this); }
                ReusedTemplateHost.prototype = Object.create(HTMLElement.prototype);
                ReusedTemplateHost.prototype.constructor = ReusedTemplateHost;
                ReusedTemplateHost.prototype._stampTemplate = function(template) {
                    return document.importNode(template.content, true);
                };
                ReusedTemplateHost.prototype.ready = function() {
                    const template = document.createElement('template');
                    template.innerHTML = '<yt-button-shape></yt-button-shape><tp-yt-paper-tooltip><slot></slot></tp-yt-paper-tooltip>';
                    template._templateInfo = { nodeInfoList: [{}, {}, {}] };
                    this._stampTemplate(template);
                    while (template.content.firstChild) {
                        template.content.removeChild(template.content.firstChild);
                    }
                    const second = this._stampTemplate(template);
                    this.result = second.childNodes.length + '|' + second.childNodes[0].localName + '|' +
                        second.childNodes[1].localName + '|' + second.childNodes[1].firstChild.localName;
                };
                customElements.define('x-reused-template-host', ReusedTemplateHost);
                const host = document.createElement('x-reused-template-host');
                document.body.appendChild(host);
                return host.result;
            })()
            "#
        ),
        Ok("2|yt-button-shape|tp-yt-paper-tooltip|slot".to_string())
    );
}

#[test]
fn v8_defers_controller_stamped_child_upgrade_until_indexing_finishes() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const events = [];
            function ControllerStampChild() {
                events.push('child-ctor');
                HTMLElement.call(this);
            }
            ControllerStampChild.prototype = Object.create(HTMLElement.prototype);
            ControllerStampChild.prototype.constructor = ControllerStampChild;
            ControllerStampChild.prototype.ready = function() {
                events.push('child-ready');
            };

            function ControllerStampHost() { HTMLElement.call(this); }
            ControllerStampHost.prototype = Object.create(HTMLElement.prototype);
            ControllerStampHost.prototype.constructor = ControllerStampHost;
            // Aurora sees this shell method, but YouTube delegates ready() to
            // a raw controller on `inst`. Its public polymerController proxy
            // intentionally does not expose private methods like _stampTemplate.
            ControllerStampHost.prototype._stampTemplate = function() {
                throw new Error('shell stamp should not run');
            };
            ControllerStampHost.prototype.created = function() {
                const host = this;
                this.inst = {
                    hostElement: host,
                    _stampTemplate(template) {
                        const fragment = document.importNode(template.content, true);
                        events.length = 0;
                        events.push('stamp-start');
                        const child = fragment.childNodes[0];
                        events.push('during:' + !!child.__ce_upgraded__);
                        events.push('stamp-end');
                        return fragment;
                    },
                    ready() {
                        const template = document.createElement('template');
                        template.innerHTML = '<x-controller-stamp-child></x-controller-stamp-child>';
                        const fragment = this._stampTemplate(template);
                        events.push('after:' + !!fragment.firstChild.__ce_upgraded__);
                        this.hostElement.appendChild(fragment);
                    },
                };
                this.polymerController = {
                    ready() { host.inst.ready(); },
                };
            };
            ControllerStampHost.prototype.ready = function() {
                this.polymerController.ready();
            };

            customElements.define('x-controller-stamp-child', ControllerStampChild);
            customElements.define('x-controller-stamp-host', ControllerStampHost);
            document.body.appendChild(document.createElement('x-controller-stamp-host'));
            return events.join('|');
            })()
            "#
        ),
        Ok(
            "stamp-start|during:false|stamp-end|child-ctor|child-ready|after:true"
                .to_string()
        )
    );
}

#[test]
fn v8_define_rejects_invalid_and_duplicate_names() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const results = [];
            function make() {
                function C() { HTMLElement.call(this); }
                C.prototype = Object.create(HTMLElement.prototype);
                C.prototype.constructor = C;
                return C;
            }
            try { customElements.define('nohyphen', make()); results.push('no-throw'); }
            catch (e) { results.push('invalid:' + e.name); }

            const first = make();
            customElements.define('x-dup', first);
            try { customElements.define('x-dup', make()); results.push('no-throw'); }
            catch (e) { results.push('dupname:' + e.name); }

            try { customElements.define('x-other', first); results.push('no-throw'); }
            catch (e) { results.push('dupctor:' + e.name); }
            return results.join('|');
            })()
            "#
        ),
        Ok("invalid:SyntaxError|dupname:NotSupportedError|dupctor:NotSupportedError".to_string())
    );
}

#[test]
fn v8_custom_elements_get_reads_the_native_registry() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function C() { HTMLElement.call(this); }
            C.prototype = Object.create(HTMLElement.prototype);
            C.prototype.constructor = C;
            const before = customElements.get('x-lookup') === undefined;
            customElements.define('x-lookup', C);
            const after = customElements.get('x-lookup') === C;
            return 'before=' + before + ' after=' + after;
            })()
            "#
        ),
        Ok("before=true after=true".to_string())
    );
}

#[test]
fn v8_element_custom_state_tracks_upgrade() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const plain = document.createElement('div');
            const before = __aurora_ce_state_native(plain);
            const el = document.createElement('x-state-probe');
            const undef = __aurora_ce_state_native(el);
            function C() { HTMLElement.call(this); }
            C.prototype = Object.create(HTMLElement.prototype);
            C.prototype.constructor = C;
            customElements.define('x-state-probe', C);
            document.body.appendChild(el);
            return 'div=' + before + ' pre=' + undef + ' post=' + __aurora_ce_state_native(el);
            })()
            "#
        ),
        Ok("div=uncustomized pre=undefined post=custom".to_string())
    );
}

#[test]
fn v8_attach_internals_requires_form_associated_and_round_trips_validity() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const out = [];
            function Plain() { HTMLElement.call(this); }
            Plain.prototype = Object.create(HTMLElement.prototype);
            Plain.prototype.constructor = Plain;
            customElements.define('x-plain-internals', Plain);
            const plain = document.createElement('x-plain-internals');
            try { plain.attachInternals(); out.push('no-throw'); }
            catch (e) { out.push('plain:' + e.name); }

            function Formy() { HTMLElement.call(this); }
            Formy.formAssociated = true;
            Formy.prototype = Object.create(HTMLElement.prototype);
            Formy.prototype.constructor = Formy;
            customElements.define('x-form-internals', Formy);
            const el = document.createElement('x-form-internals');
            const internals = el.attachInternals();
            out.push('willValidate=' + internals.willValidate);
            out.push('validBefore=' + internals.checkValidity());
            internals.setFormValue('hello');
            internals.setValidity({ valueMissing: true }, 'required');
            out.push('validAfter=' + internals.checkValidity());
            internals.setValidity({});
            out.push('validReset=' + internals.checkValidity());
            try { el.attachInternals(); out.push('no-throw'); }
            catch (e) { out.push('second:' + e.name); }
            return out.join('|');
            })()
            "#
        ),
        Ok(concat!(
            "plain:NotSupportedError|willValidate=true|validBefore=true|",
            "validAfter=false|validReset=true|second:NotSupportedError"
        )
        .to_string())
    );
}

/// The shared preamble for the form lifecycle tests: a form-associated
/// definition that records every callback it receives into `out`.
const FORM_ASSOCIATED_DEFINITION: &str = r#"
    const out = [];
    function Formy() { HTMLElement.call(this); }
    Formy.formAssociated = true;
    Formy.prototype = Object.create(HTMLElement.prototype);
    Formy.prototype.constructor = Formy;
    Formy.prototype.formAssociatedCallback = function(form) {
        out.push('assoc=' + (form ? form.getAttribute('id') : 'null'));
    };
    Formy.prototype.formDisabledCallback = function(disabled) {
        out.push('disabled=' + disabled);
    };
    Formy.prototype.formResetCallback = function() { out.push('reset'); };
"#;

#[test]
fn v8_form_associated_callback_follows_the_form_owner() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-owner-track', Formy);

            const form = document.createElement('form');
            form.setAttribute('id', 'f1');
            document.body.appendChild(form);

            const el = document.createElement('x-owner-track');
            form.appendChild(el);
            form.removeChild(el);
            return out.join('|');
            }})()
            "#
        )),
        Ok("assoc=f1|assoc=null".to_string())
    );
}

#[test]
fn v8_form_attribute_associates_across_the_document() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-form-attr', Formy);

            const target = document.createElement('form');
            target.setAttribute('id', 'target');
            document.body.appendChild(target);
            const other = document.createElement('form');
            other.setAttribute('id', 'other');
            document.body.appendChild(other);

            // Inserted inside `other`, but the form attribute points elsewhere.
            const el = document.createElement('x-form-attr');
            el.setAttribute('form', 'target');
            other.appendChild(el);

            // Repointing the attribute moves the association.
            el.setAttribute('form', 'other');
            return out.join('|');
            }})()
            "#
        )),
        Ok("assoc=target|assoc=other".to_string())
    );
}

#[test]
fn v8_form_disabled_callback_follows_an_ancestor_fieldset() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-disabled-track', Formy);

            const fieldset = document.createElement('fieldset');
            document.body.appendChild(fieldset);
            const el = document.createElement('x-disabled-track');
            fieldset.appendChild(el);

            fieldset.setAttribute('disabled', '');
            const willValidate = el.attachInternals().willValidate;
            fieldset.removeAttribute('disabled');
            return out.join('|') + '|willValidate=' + willValidate;
            }})()
            "#
        )),
        Ok("disabled=true|disabled=false|willValidate=false".to_string())
    );
}

#[test]
fn v8_form_reset_fires_reset_callback_on_owned_custom_elements() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-reset-track', Formy);

            const form = document.createElement('form');
            form.setAttribute('id', 'f1');
            document.body.appendChild(form);
            const owned = document.createElement('x-reset-track');
            form.appendChild(owned);

            // Outside the form, so it must not be reset by it.
            const unowned = document.createElement('x-reset-track');
            document.body.appendChild(unowned);

            out.length = 0;
            form.reset();
            return out.join('|');
            }})()
            "#
        )),
        Ok("reset".to_string())
    );
}

#[test]
fn v8_element_internals_form_resolves_live() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(&format!(
            r#"
            (() => {{
            {FORM_ASSOCIATED_DEFINITION}
            customElements.define('x-internals-form', Formy);

            const el = document.createElement('x-internals-form');
            const internals = el.attachInternals();
            // attachInternals runs while the element is still disconnected,
            // which is exactly when a snapshot would go stale.
            const before = internals.form === null;
            const form = document.createElement('form');
            document.body.appendChild(form);
            form.appendChild(el);
            return 'before=' + before + ' after=' + (internals.form === form);
            }})()
            "#
        )),
        Ok("before=true after=true".to_string())
    );
}

#[test]
fn v8_custom_element_calls_attached_when_connected_callback_missing() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function LegacyAttached() {
                HTMLElement.call(this);
            }
            LegacyAttached.prototype = Object.create(HTMLElement.prototype);
            LegacyAttached.prototype.constructor = LegacyAttached;
            LegacyAttached.prototype.attached = function() {
                this.__attached_count__ = (this.__attached_count__ || 0) + 1;
            };
            customElements.define('legacy-attached', LegacyAttached);
            const el = document.createElement('legacy-attached');
            const before = el.__attached_count__ || 0;
            document.body.appendChild(el);
            const once = el.__attached_count__;
            // Per spec the second append re-inserts (disconnect, connect) and
            // attaches again; Aurora does that only for definitions with a
            // disconnectedCallback (see mutation::enqueue_lifecycle_reactions).
            document.body.appendChild(el);
            return before + '|' + once + '|' + el.__attached_count__;
            })()
            "#
        ),
        Ok("0|1|1".to_string())
    );
}

#[test]
fn v8_custom_element_runs_before_register_and_created() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function PolymerLike() {
                HTMLElement.call(this);
            }
            PolymerLike.prototype = Object.create(HTMLElement.prototype);
            PolymerLike.prototype.constructor = PolymerLike;
            PolymerLike.prototype.beforeRegister = function() {
                this.__before_register_count__ = (this.__before_register_count__ || 0) + 1;
            };
            PolymerLike.prototype.created = function() {
                this.__created_count__ = (this.__created_count__ || 0) + 1;
            };
            customElements.define('polymer-like', PolymerLike);
            const el = document.createElement('polymer-like');
            return [el.__before_register_count__, el.__created_count__].join('|');
            })()
            "#
        ),
        Ok("1|1".to_string())
    );
}

#[test]
fn v8_custom_element_before_register_can_be_invoked_on_upgrade() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function LateBeforeRegister() {
                HTMLElement.call(this);
            }
            LateBeforeRegister.prototype = Object.create(HTMLElement.prototype);
            LateBeforeRegister.prototype.constructor = LateBeforeRegister;
            customElements.define('late-before-register', LateBeforeRegister);
            LateBeforeRegister.prototype.beforeRegister = function() {
                this.__before_register_count__ = (this.__before_register_count__ || 0) + 1;
            };
            const el = document.createElement('late-before-register');
            return String(el.__before_register_count__);
            })()
            "#
        ),
        Ok("1".to_string())
    );
}

#[test]
fn v8_append_child_moves_node_out_of_previous_parent() {
    // Regression: inserting a node that already has a parent must *move* it
    // (detach from the old parent first). Without this, the node stays parented
    // in two places, so `oldParent.firstChild` never changes — which spun
    // YouTube's `while (el.firstChild) frag.appendChild(el.firstChild)` icon
    // clear-loop forever.
    let dom = Parser::new(
        "<html><body><div id='a'><span id='c'></span></div><div id='b'></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            const c = document.getElementById('c');
            b.appendChild(c);
            return [
                a.firstChild === null,        // c left a
                a.childNodes.length,          // a is now empty
                b.firstChild === c,           // c is now in b
                c.parentNode === b
            ].join('|');
            })()
            "#
        ),
        Ok("true|0|true|true".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const host = document.getElementById('a');
            const frag = document.createDocumentFragment();
            const one = document.createElement('span');
            const two = document.createElement('em');
            frag.appendChild(one);
            frag.appendChild(two);
            host.appendChild(frag);
            return [
                frag.childNodes.length,
                host.childNodes.length,
                host.firstChild === one,
                host.lastChild === two,
                one.parentNode === host,
                two.parentNode === host
            ].join('|');
            })()
            "#
        ),
        Ok("0|2|true|true|true|true".to_string())
    );

    // A clear-and-rebuild loop must terminate.
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const b = document.getElementById('b');
            const frag = document.createDocumentFragment();
            let guard = 0;
            while (b.firstChild) {
                frag.appendChild(b.firstChild);
                if (++guard > 1000) return 'runaway';
            }
            return frag.childNodes.length + '|' + (b.firstChild === null);
            })()
            "#
        ),
        Ok("1|true".to_string())
    );
}

#[test]
fn v8_polymer_id_map_exposes_direct_and_camel_aliases_before_ready() {
    // YouTube/Polymer templates expose stamped ids both through `this.$` and as
    // direct host properties before `ready()` runs. `ytd-watch-flexy.ready()`
    // relies on `this.primary`/`this.secondary`; dashed ids are commonly read as
    // camelCase properties such as `this.playerContainer`.
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function TestPolymerIdMap() {
                HTMLElement.call(this);
                const root = this.attachShadow({ mode: 'open' });
                const primary = document.createElement('div');
                primary.id = 'primary';
                const player = document.createElement('div');
                player.id = 'player-container';
                root.appendChild(primary);
                root.appendChild(player);
            }
            TestPolymerIdMap.prototype = Object.create(HTMLElement.prototype);
            TestPolymerIdMap.prototype.constructor = TestPolymerIdMap;
            TestPolymerIdMap.prototype.ready = function() {
                globalThis.idMapProbe = [
                    this.$ && this.$.primary === this.primary,
                    this.primary && this.primary.id,
                    this.$ && this.$['player-container'] === this.playerContainer,
                    this.playerContainer && this.playerContainer.id
                ].join('|');
            };
            customElements.define('test-polymer-id-map', TestPolymerIdMap);
            document.createElement('test-polymer-id-map');
            const tpl = document.createElement('template');
            tpl.innerHTML = '<div id="secondary"></div><div id="player-container"></div>';
            function TestLazyIdMap() { HTMLElement.call(this); }
            TestLazyIdMap.template = tpl;
            TestLazyIdMap.prototype = Object.create(HTMLElement.prototype);
            TestLazyIdMap.prototype.constructor = TestLazyIdMap;
            TestLazyIdMap.prototype.ready = function() {
                const t = this.constructor.template;
                const root = this.attachShadow({ mode: 'open' });
                root.appendChild(t.content.cloneNode(true));
                globalThis.lazyIdMapProbe = [
                    this.secondary && this.secondary.id,
                    this.playerContainer && this.playerContainer.id,
                    typeof this.secondary.addEventListener
                ].join('|');
            };
            customElements.define('test-lazy-id-map', TestLazyIdMap);
            document.createElement('test-lazy-id-map');
            return globalThis.idMapProbe + '||' + globalThis.lazyIdMapProbe;
            })()
            "#
        ),
        Ok("true|primary|true|player-container||secondary|player-container|function".to_string())
    );
}

#[test]
fn v8_supports_prepend_before_after_mutation_helpers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='middle'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const root = document.getElementById('root');
            const middle = document.getElementById('middle');
            root.prepend('lead');
            middle.before(document.createElement('before'));
            middle.after(document.createElement('after'), 'tail');
            Array.prototype.map.call(root.childNodes, n => n.nodeType === 1 ? n.localName : n.textContent).join('|')
            "#
        ),
        Ok("lead|before|span|after|tail".to_string())
    );
}

#[test]
fn v8_supports_insert_adjacent_and_replace_helpers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='middle'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            const middle = document.getElementById('middle');
            middle.insertAdjacentHTML('beforebegin', '<b id="before">B</b>');
            middle.insertAdjacentText('afterend', 'tail');
            const after = document.createElement('i');
            after.id = 'after';
            middle.insertAdjacentElement('afterend', after);
            return Array.prototype.map.call(root.childNodes, n => n.nodeType === 1 ? n.localName + ':' + (n.id || '') : n.textContent).join('|');
            })()
            "#
        ),
        Ok("b:before|span:middle|i:after|tail".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            root.replaceChildren('start', document.createElement('main'));
            return root.firstChild.textContent + '|' + root.lastElementChild.localName + '|' + root.childElementCount;
            })()
            "#
        ),
        Ok("start|main|1".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const main = document.querySelector('main');
            main.replaceWith(document.createElement('aside'), 'end');
            return Array.prototype.map.call(document.getElementById('root').childNodes, n => n.nodeType === 1 ? n.localName : n.textContent).join('|');
            })()
            "#
        ),
        Ok("start|aside|end".to_string())
    );
}

#[test]
fn v8_template_inner_html_parses_as_fragment() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<!--scope--><yt-guide-manager id="guide-service"></yt-guide-manager><div id="x">y</div>';
            const first = template.content.firstChild;
            return [
                template.content.childNodes.length,
                first.nodeType,
                first.localName || first.nodeName,
                first.nextSibling ? first.nextSibling.localName : 'none',
                template.innerHTML.indexOf('<html') === -1
            ].join('|');
            })()
            "#
        ),
        Ok("2|1|yt-guide-manager|div|true".to_string())
    );
}

#[test]
fn v8_template_content_children_keep_parent_links() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<div id="a"><span id="b"></span></div><p id="c"></p>';
            const original = template.content;
            const cloned = original.cloneNode(true);
            const firstOriginal = original.firstChild;
            const firstClone = cloned.firstChild;
            return [
                firstOriginal.parentNode === original,
                firstOriginal.firstChild.parentNode === firstOriginal,
                firstClone.parentNode === cloned,
                firstClone.firstChild.parentNode === firstClone
            ].join('|');
            })()
            "#
        ),
        Ok("true|true|true|true".to_string())
    );
}

#[test]
fn v8_template_content_parent_and_siblings_are_visible() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<div id="a"></div><p id="b"></p>';
            const content = template.content;
            const first = content.firstChild;
            const second = first.nextSibling;
            return [
                first.parentNode === content,
                second.parentNode === content,
                first.nextSibling === second,
                second.previousSibling === first
            ].join('|');
            })()
            "#
        ),
        Ok("true|true|true|true".to_string())
    );
}

#[test]
fn v8_dom_constructor_prototypes_forward_to_native_wrappers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='child'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            const child = HTMLElement.prototype.querySelector.call(root, '#child');
            HTMLElement.prototype.setAttribute.call(child, 'data-proto', 'ok');
            const clone = Node.prototype.cloneNode.call(child, false);
            const rootNode = child.getRootNode();
            const all = DocumentFragment.prototype.querySelectorAll.call(document.createRange().createContextualFragment('<a></a><b></b>'), 'a,b');
            return [child.id, child.getAttribute('data-proto'), clone.localName, rootNode.nodeType, Node.prototype.contains.call(root, child), all.length, '__shady_appendChild' in {}].join('|');
            })()
            "#
        ),
        // The connected span's root is the document (nodeType 9).
        Ok("child|ok|span|9|true|2|false".to_string())
    );
}

#[test]
fn v8_exposes_youtube_bootstrap_constructor_and_config_shape() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            [
                Object.getOwnPropertyNames(Element.prototype).indexOf('style') >= 0,
                typeof document.createElement('div').style.cssText,
                // A plain object's `style` is an ordinary property: the old
                // callable `Object.prototype.style` shim was removed (it leaked
                // into Polymer's rawProps.style), so this stays `undefined:undefined`.
                (() => { const o = {}; o.style = 'display: block'; return o.style.cssText + ':' + typeof o.style.call; })(),
                (ytcfg.set({WEB_PLAYER_CONTEXT_CONFIGS: {OTHER: {contextId: 'OTHER'}}}), typeof ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH.serializedExperimentIds),
                ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_KEVLAR_WATCH.serializedExperimentFlags,
                ytcfg.get('WEB_PLAYER_CONTEXT_CONFIGS').WEB_PLAYER_CONTEXT_CONFIG_ID_UNKNOWN.serializedExperimentFlags,
                ({a: {compactVideoRenderer: true}}).some(v => v.compactVideoRenderer),
                (() => { const wm = new WeakMap(); wm.set('dom-repeat', 7); return wm.get('dom-repeat'); })(),
                typeof ytcfg.set
            ].join('|')
            "#
        ),
        Ok("true|string|undefined:undefined|string|0|0|true|7|function".to_string())
    );
}

#[test]
fn v8_supports_svg_namespace_attribute_methods() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
            path.setAttributeNS(null, 'd', 'M0 0L1 1');
            path.setAttributeNS('http://www.w3.org/1999/xlink', 'href', '#icon');
            const before = [
                path.getAttribute('d'),
                path.getAttributeNS(null, 'd'),
                path.getAttributeNS('http://www.w3.org/1999/xlink', 'href'),
                path.hasAttributeNS(null, 'd'),
                typeof path.style.cssText
            ].join('|');
            path.removeAttributeNS(null, 'd');
            return before + '|' + path.hasAttribute('d');
            })()
            "#
        ),
        Ok("M0 0L1 1|M0 0L1 1|#icon|true|string|false".to_string())
    );
}

#[test]
fn v8_create_element_ns_exposes_svg_shape() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
                const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
                const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
                return [
                    svg.namespaceURI,
                    svg instanceof SVGElement,
                    path.namespaceURI,
                    path instanceof SVGElement
                ].join('|');
            })()
            "#
        ),
        Ok("http://www.w3.org/2000/svg|true|http://www.w3.org/2000/svg|true".to_string())
    );
}

#[test]
fn v8_element_style_survives_custom_element_prototype_swap() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            // The upgrade swaps the wrapper's prototype to the class; `style`
            // must still resolve (via Element.prototype) to the native
            // declaration. A class that *overrides* `style` wins, as in
            // browsers — see v8_element_style_is_a_prototype_accessor_not_an_own_property.
            class StyleProbe extends HTMLElement {
                connectedCallback() {
                    this.style.cssText = 'color: red';
                    this.__probe = this.getAttribute('style') + '|' + typeof this.style.cssText;
                }
            }
            customElements.define('style-probe', StyleProbe);
            const el = document.createElement('style-probe');
            document.body.appendChild(el);
            return el.__probe;
            })()
            "#
        ),
        Ok("color: red|string".to_string())
    );
}

#[test]
fn v8_exposes_common_element_metric_and_attribute_probes() {
    let dom = Parser::new("<html><body><div id='box' hidden data-token='abc'></div></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const box = document.getElementById('box');
            [
                box.hasAttributes(),
                box.hidden,
                box.tabIndex,
                box.offsetWidth,
                box.clientHeight,
                box.scrollTop,
                typeof box.normalize
            ].join('|')
            "#
        ),
        // tabIndex is -1: a div is not focusable without a tabindex attribute.
        Ok("true|true|-1|0|0|0|function".to_string())
    );
}

#[test]
fn v8_connected_custom_elements_get_metric_fallbacks() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const regular = document.createElement('div');
            const custom = document.createElement('metric-probe');
            const before = custom.clientWidth;
            document.body.appendChild(custom);
            return [
                regular.clientWidth,
                before,
                custom.clientWidth > 0,
                custom.offsetWidth === custom.clientWidth
            ].join('|');
            })()
            "#
        ),
        Ok("0|0|true|true".to_string())
    );
}

#[test]
fn v8_hydrates_dataset_from_data_attributes() {
    let dom = Parser::new(
        "<html><body><div id='item' data-video-id='abc' data-session='xyz'></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const item = document.getElementById('item');
            item.dataset.videoId + '|' + item.dataset.session
            "#
        ),
        Ok("abc|xyz".to_string())
    );
}

#[test]
fn v8_decorates_video_elements_with_media_surface() {
    let dom = Parser::new("<html><body><video id='player' src='clip.mp4'></video></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const player = document.getElementById('player');
            [
                typeof player.play,
                typeof player.pause,
                player.canPlayType('video/mp4'),
                player.canPlayType('video/mp4; codecs="avc1.4d401f"'),
                player.canPlayType('video/mp4; codecs="hev1.1.6.L93.B0"'),
                player.videoWidth,
                player.readyState,
                player.buffered.length
            ].join('|')
            "#
        ),
        Ok("function|function|maybe|probably||640|4|0".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const player = document.getElementById('player');
            player.play();
            return String(player.paused);
            })()
            "#
        ),
        Ok("false".to_string())
    );
}

#[test]
fn v8_supports_element_attributes_named_node_map() {
    let dom =
        Parser::new("<html><body><div id='app' class='one'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const el = document.getElementById('app');
            const attrs = el.attributes;
            const before = [
                attrs.length,
                attrs.getNamedItem('id').value,
                attrs.item(0).name ? 'item' : 'missing'
            ].join(':');
            attrs.removeNamedItem('id');
            attrs.setNamedItem({ name: 'data-ready', value: before });
            [
                before,
                el.hasAttribute('id'),
                el.getAttribute('data-ready'),
                el.attributes.length
            ].join('|')
            "#
        ),
        Ok("2:app:item|false|2:app:item|2".to_string())
    );
}

#[test]
fn v8_supports_storage_and_fetch() {
    let mut runtime = V8Runtime::new(blank_dom());

    // localStorage
    runtime
        .execute("localStorage.setItem('test', 'value');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("localStorage.getItem('test')"),
        Ok("value".to_string())
    );
    runtime.execute("localStorage.removeItem('test');").unwrap();
    assert_eq!(
        runtime.eval_to_string("localStorage.getItem('test')"),
        Ok("null".to_string())
    );

    // fetch polyfill (basic check)
    assert_eq!(
        runtime.eval_to_string("typeof fetch"),
        Ok("function".to_string())
    );
    // Keep this deterministic: the bridge itself has a transport-level test,
    // while this checks the browser-facing Promise surface.
    runtime
        .execute(
            r#"
            globalThis.__aurora_fetch_start__ = function() { return 1; };
            globalThis.__aurora_fetch_poll__ = function() {
                return { ok: true, status: 200, statusText: 'OK', body: '', headers: '' };
            };
            "#,
        )
        .unwrap();
    runtime
        .execute("globalThis.p = fetch('https://google.com')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.p instanceof Promise"),
        Ok("true".to_string())
    );

    // atob / btoa
    assert_eq!(
        runtime.eval_to_string("btoa('hello')"),
        Ok("aGVsbG8=".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("atob('aGVsbG8=')"),
        Ok("hello".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_forward_headers_and_preserve_http_status() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(
            r#"
            globalThis.__networkCalls = [];
            globalThis.__networkResult = {
                ok: true,
                status: 418,
                statusText: "I'm a teapot",
                body: '{"error":"teapot"}',
                headers: 'content-type=application%2Fjson&x-test=present'
            };
            globalThis.__recordNetworkCall = function(url, method, body, headers) {
                __networkCalls.push([url, method, body, headers].join('|'));
                return __networkResult;
            };
            globalThis.__aurora_fetch_sync__ = __recordNetworkCall;
            globalThis.__aurora_fetch_start__ = function(url, method, body, headers) {
                __recordNetworkCall(url, method, body, headers);
                return 7;
            };
            globalThis.__aurora_fetch_poll__ = function() { return __networkResult; };

            var request = new Request('/youtubei/v1/browse', {
                method: 'POST',
                body: '{"browseId":"FEwhat_to_watch"}',
                headers: { 'X-Youtube-Client-Name': '1' }
            });
            globalThis.__fetchPromise = fetch(request, {
                headers: new Headers([['X-Youtube-Client-Version', '2.20260619']])
            });

            var xhr = new XMLHttpRequest();
            xhr.open('POST', '/youtubei/v1/next', false);
            xhr.setRequestHeader('Content-Type', 'application/json+protobuf');
            xhr.setRequestHeader('X-Goog-Visitor-Id', 'visitor token');
            xhr.send('{}');
            globalThis.__xhrSummary = [
                xhr.status,
                xhr.responseText,
                xhr.getResponseHeader('content-type'),
                xhr.getResponseHeader('x-test'),
                xhr.getAllResponseHeaders().indexOf('x-test: present') >= 0
            ].join('|');
            __fetchPromise.then(function(response) {
                globalThis.__fetchSummary = [
                    response.status,
                    response.statusText,
                    response.ok,
                    response.headers.get('content-type')
                ].join('|');
            });
            "#,
        )
        .unwrap();
    runtime.tick(std::time::Instant::now() + std::time::Duration::from_millis(1));

    assert_eq!(
        runtime.eval_to_string("__networkCalls[0]"),
        Ok("about:/youtubei/v1/browse|POST|{\"browseId\":\"FEwhat_to_watch\"}|x-youtube-client-name=1&x-youtube-client-version=2.20260619".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__networkCalls[1]"),
        Ok("about:/youtubei/v1/next|POST|{}|content-type=application%2Fjson%2Bprotobuf&x-goog-visitor-id=visitor%20token".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrSummary"),
        Ok("418|{\"error\":\"teapot\"}|application/json|present|true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchSummary"),
        Ok("418|I'm a teapot|false|application/json".to_string())
    );
}

/// Serves `requests` HTTP requests on a local port, answering each with the
/// hex of the request body it received.
fn spawn_body_echo_server(requests: usize) -> u16 {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().expect("length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let hex: String = body.iter().map(|b| format!("{b:02x}")).collect();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{hex}",
                hex.len()
            )
            .expect("respond");
        }
    });
    port
}

#[test]
fn v8_fetch_and_xhr_send_binary_bodies_as_bytes() {
    // YouTube posts its continuation requests as gzip-compressed Uint8Arrays;
    // stringifying them sent "31,139,8,..." and got a 400 back.
    let port = spawn_body_echo_server(3);
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            var url = 'http://127.0.0.1:{port}/';
            var xhr = new XMLHttpRequest();
            xhr.open('POST', url, false);
            xhr.send(new Uint8Array([31, 139, 8, 0, 255]));
            globalThis.__xhr = xhr.responseText;
            var bytes = new Uint8Array([0, 1, 2, 3, 4, 5]);
            fetch(new Request(url, {{ method: 'POST', body: bytes.subarray(2, 5) }}))
                .then(function(r) {{ return r.text(); }})
                .then(function(t) {{ globalThis.__fetchView = t; }});
            fetch(url, {{ method: 'POST', body: 'é' }})
                .then(function(r) {{ return r.text(); }})
                .then(function(t) {{ globalThis.__fetchText = t; }});
            "#
        ))
        .unwrap();
    assert_eq!(runtime.eval_to_string("__xhr"), Ok("1f8b0800ff".to_string()));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __fetchView + typeof __fetchText")
        != Ok("stringstring".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(runtime.eval_to_string("__fetchView"), Ok("020304".to_string()));
    assert_eq!(runtime.eval_to_string("__fetchText"), Ok("c3a9".to_string()));
}

/// Serves `requests` HTTP requests with a fixed raw byte body and content-type.
fn spawn_binary_response_server(
    requests: usize,
    content_type: &'static str,
    payload: Vec<u8>,
) -> u16 {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                payload.len()
            )
            .expect("respond headers");
            stream.write_all(&payload).expect("respond body");
        }
    });
    port
}

#[test]
fn v8_fetch_and_xhr_preserve_binary_response_bodies() {
    // Non-UTF-8 bytes (NUL, invalid continuation/lead bytes, gzip header) must
    // survive untouched instead of being replaced with U+FFFD or empty buffers.
    let raw = vec![0x00, 0x80, 0xff, 0xfe, 0x1f, 0x8b, 0x08];
    let port = spawn_binary_response_server(4, "application/octet-stream", raw);
    let empty_port = spawn_binary_response_server(2, "application/octet-stream", Vec::new());
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            function hex(buf) {{
                return Array.from(new Uint8Array(buf), function(b) {{
                    return (b < 16 ? '0' : '') + b.toString(16);
                }}).join('');
            }}
            var url = 'http://127.0.0.1:{port}/bin';
            var emptyUrl = 'http://127.0.0.1:{empty_port}/empty';

            // 1. Sync XHR arraybuffer + readyState/progress events
            var states = [];
            var progress = '';
            var xhr = new XMLHttpRequest();
            xhr.onreadystatechange = function() {{ states.push(xhr.readyState); }};
            xhr.onprogress = function(e) {{ progress = [e.lengthComputable, e.loaded, e.total].join(':'); }};
            xhr.open('GET', url, false);
            xhr.responseType = 'arraybuffer';
            xhr.send();
            globalThis.__xhrSync = [
                xhr.response instanceof ArrayBuffer,
                hex(xhr.response),
                xhr.status,
                xhr.statusText,
                xhr.responseURL === url,
                states.join(','),
                progress
            ].join('|');

            // 2. Async XHR arraybuffer
            var xhrAsync = new XMLHttpRequest();
            xhrAsync.open('GET', url, true);
            xhrAsync.responseType = 'arraybuffer';
            xhrAsync.onload = function() {{
                globalThis.__xhrAsync = (xhrAsync.response instanceof ArrayBuffer) + '|' + hex(xhrAsync.response);
            }};
            xhrAsync.send();

            // 3. Async XHR blob
            var xhrBlob = new XMLHttpRequest();
            xhrBlob.open('GET', url, true);
            xhrBlob.responseType = 'blob';
            xhrBlob.onload = function() {{
                var b = xhrBlob.response;
                b.slice(1, 4).arrayBuffer().then(function(buf) {{
                    globalThis.__xhrBlob = [b instanceof Blob, b.size, b.type, hex(buf)].join('|');
                }});
            }};
            xhrBlob.send();

            // 4. fetch().arrayBuffer(), .bytes(), .blob(), .clone() isolation
            fetch(url).then(function(r) {{
                var isResp = r instanceof Response;
                var c1 = r.clone();
                var c2 = r.clone();
                return Promise.all([r.arrayBuffer(), c1.bytes(), c2.blob().then(function(b) {{
                    return b.arrayBuffer().then(function(buf) {{ return [b instanceof Blob, b.size, b.type, hex(buf)].join(':'); }});
                }})]).then(function(parts) {{
                    new Uint8Array(parts[0])[0] = 0xaa; // mutating original must not touch clone
                    return [isResp, hex(parts[0]), hex(parts[1].buffer), parts[2]].join('|');
                }});
            }}).then(function(s) {{ globalThis.__fetchBin = s; }});

            // 5. Empty binary responses (fetch + sync XHR)
            var xhrEmpty = new XMLHttpRequest();
            xhrEmpty.open('GET', emptyUrl, false);
            xhrEmpty.responseType = 'arraybuffer';
            xhrEmpty.send();
            globalThis.__emptyXhr = (xhrEmpty.response instanceof ArrayBuffer) + '|' + xhrEmpty.response.byteLength;
            fetch(emptyUrl).then(function(r) {{ return r.arrayBuffer(); }}).then(function(buf) {{
                globalThis.__emptyFetch = (buf instanceof ArrayBuffer) + '|' + buf.byteLength;
            }});

            // 6. Direct Response and Blob construction + Blob POST body
            var src = new Uint8Array([1, 2, 3, 255]);
            var rLocal = new Response(src.buffer, {{ headers: {{ 'Content-Type': 'video/mp4' }} }});
            src[0] = 99;
            rLocal.bytes().then(function(b) {{ globalThis.__localResp = hex(b.buffer); }});

            var blob = new Blob([new Uint8Array([0xde, 0xad]).subarray(0, 2), 'hi'], {{ type: 'Application/Octet-Stream' }});
            blob.text().then(function(t) {{
                globalThis.__blobInfo = [blob.size, blob.type, t.slice(-2)].join('|');
            }});
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[typeof __xhrAsync, typeof __xhrBlob, typeof __fetchBin, typeof __emptyFetch, typeof __localResp, typeof __blobInfo].join(',')",
    ) != Ok("string,string,string,string,string,string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }

    assert_eq!(
        runtime.eval_to_string("__xhrSync"),
        Ok("true|0080fffe1f8b08|200|OK|true|2,3,4|true:7:7".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrAsync"),
        Ok("true|0080fffe1f8b08".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrBlob"),
        Ok("true|7|application/octet-stream|80fffe".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchBin"),
        Ok("true|aa80fffe1f8b08|0080fffe1f8b08|true:7:application/octet-stream:0080fffe1f8b08".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__emptyXhr"),
        Ok("true|0".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__emptyFetch"),
        Ok("true|0".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__localResp"),
        Ok("010203ff".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__blobInfo"),
        Ok("4|application/octet-stream|hi".to_string())
    );

    // Also verify Blob POST request bodies reach the server as raw bytes.
    let echo_port = spawn_body_echo_server(1);
    runtime
        .execute(&format!(
            r#"
            fetch('http://127.0.0.1:{echo_port}/', {{
                method: 'POST',
                body: new Blob([new Uint8Array([0xde, 0xad]), 'hi'])
            }}).then(function(r) {{ return r.text(); }})
              .then(function(t) {{ globalThis.__blobPost = t; }});
            "#
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __blobPost") != Ok("string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__blobPost"),
        Ok("dead6869".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_abort_cancellation() {
    let mut runtime = V8Runtime::new(blank_dom());

    // 1. Pre-aborted signals must reject without ever starting a network call.
    runtime
        .execute(
            r#"
            globalThis.__starts = [];
            globalThis.__aborts = [];
            var origStart = globalThis.__aurora_fetch_start__;
            var origPoll = globalThis.__aurora_fetch_poll__;
            var origAbort = globalThis.__aurora_fetch_abort__;
            globalThis.__aurora_fetch_start__ = function(url) {
                __starts.push(url);
                return __starts.length;
            };
            globalThis.__aurora_fetch_poll__ = function() { return null; };
            globalThis.__aurora_fetch_abort__ = function(id) { __aborts.push(id); };

            fetch('https://example.test/pre-default', { signal: AbortSignal.abort() }).then(
                function() { globalThis.__preDefault = 'resolved'; },
                function(e) { globalThis.__preDefault = e.name; }
            );
            fetch(new Request('https://example.test/pre-custom', { signal: AbortSignal.abort('stop-now') })).then(
                function() { globalThis.__preCustom = 'resolved'; },
                function(e) { globalThis.__preCustom = String(e); }
            );

            // 2. In-flight fetch abort rejects with AbortError and cancels the Rust task.
            var c1 = new AbortController();
            fetch('https://example.test/in-flight', { signal: c1.signal }).then(
                function() { globalThis.__inFlight = 'resolved'; },
                function(e) { globalThis.__inFlight = e.name; }
            );
            c1.abort();

            // 3. In-flight XHR abort fires readystatechange(4) -> abort -> loadend, resets to 0.
            globalThis.__xhr = new XMLHttpRequest();
            var xhr = globalThis.__xhr;
            var events = [];
            xhr.onreadystatechange = function() { events.push('rs:' + xhr.readyState); };
            xhr.onabort = function() { events.push('abort'); };
            xhr.onload = function() { events.push('load'); };
            xhr.onerror = function() { events.push('error'); };
            xhr.onloadend = function() { events.push('loadend'); };
            xhr.open('GET', 'https://example.test/xhr-slow', true);
            xhr.send();
            xhr.abort();
            var afterAbortState = xhr.readyState;
            // Calling abort() again when idle fires no extra events.
            xhr.abort();
            globalThis.__xhrAbort = events.join(',') + '|' + afterAbortState + '|' + xhr.readyState;

            // Restore real hooks for live reuse check below.
            globalThis.__aurora_fetch_start__ = origStart;
            globalThis.__aurora_fetch_poll__ = origPoll;
            globalThis.__aurora_fetch_abort__ = origAbort;
            "#,
        )
        .unwrap();
    runtime.tick(std::time::Instant::now() + std::time::Duration::from_millis(10));

    assert_eq!(runtime.eval_to_string("__preDefault"), Ok("AbortError".to_string()));
    assert_eq!(runtime.eval_to_string("__preCustom"), Ok("stop-now".to_string()));
    assert_eq!(runtime.eval_to_string("__inFlight"), Ok("AbortError".to_string()));
    assert_eq!(
        runtime.eval_to_string("__starts.length + '|' + __aborts.join(',')"),
        Ok("2|1,2".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__xhrAbort"),
        Ok("rs:4,abort,loadend|0|0".to_string())
    );

    // 4. Reusing the aborted XHR instance against a real local server succeeds cleanly.
    let port = spawn_binary_response_server(1, "text/plain", b"recovered".to_vec());
    runtime
        .execute(&format!(
            r#"
            __xhr.open('GET', 'http://127.0.0.1:{port}/reuse', true);
            __xhr.onload = function() {{ globalThis.__reused = __xhr.status + ':' + __xhr.responseText; }};
            __xhr.send();
            "#
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __reused") != Ok("string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__reused"),
        Ok("200:recovered".to_string())
    );
}

#[test]
fn v8_readable_stream_and_response_body_streaming() {
    let raw = vec![0x01, 0x80, 0xfe, 0xff, 0x41];
    let port = spawn_binary_response_server(2, "application/octet-stream", raw);
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(&format!(
            r#"
            function hex(u8) {{
                return Array.from(u8, function(b) {{ return (b < 16 ? '0' : '') + b.toString(16); }}).join('');
            }}

            // 1. Pull-based ReadableStream + locking + releaseLock + closed + async iteration.
            (async function() {{
                var pulled = 0;
                var s = new ReadableStream({{
                    pull: function(c) {{
                        pulled++;
                        if (pulled === 1) c.enqueue('a');
                        else if (pulled === 2) c.enqueue('b');
                        else c.close();
                    }}
                }});
                var tag = Object.prototype.toString.call(s);
                var r = s.getReader();
                var lockedWhileHeld = s.locked;
                var lockDoubleThrew = false;
                try {{ s.getReader(); }} catch (e) {{ lockDoubleThrew = e instanceof TypeError; }}
                var first = await r.read();
                r.releaseLock();
                var lockedAfterRelease = s.locked;
                var rest = [];
                for await (var chunk of s) {{ rest.push(chunk); }}
                globalThis.__streamBasic = [
                    tag,
                    lockedWhileHeld,
                    lockDoubleThrew,
                    first.value,
                    lockedAfterRelease,
                    rest.join(','),
                    s.locked
                ].join('|');
            }})();

            // 2. cancel() and error() propagation.
            (async function() {{
                var cancelReason = '';
                var cs = new ReadableStream({{
                    start: function(c) {{ c.enqueue(1); }},
                    cancel: function(reason) {{ cancelReason = String(reason); }}
                }});
                await cs.cancel('done-early');

                var es = new ReadableStream({{
                    start: function(c) {{ c.error(new Error('boom')); }}
                }});
                var er = es.getReader();
                var errMsg = '';
                try {{ await er.read(); }} catch (e) {{ errMsg = e.message; }}
                var closedErr = '';
                try {{ await er.closed; }} catch (e) {{ closedErr = e.message; }}
                globalThis.__streamControl = [cancelReason, errMsg, closedErr].join('|');
            }})();

            // 3. tee() and streaming new Response(stream).clone().
            (async function() {{
                var chunks = [new Uint8Array([0x68, 0x69]), new Uint8Array([0x21])];
                var idx = 0;
                var src = new ReadableStream({{
                    pull: function(c) {{
                        if (idx < chunks.length) c.enqueue(chunks[idx++]);
                        else c.close();
                    }}
                }});
                var resp = new Response(src);
                var cloned = resp.clone();
                var results = await Promise.all([resp.text(), cloned.bytes()]);
                globalThis.__streamResp = [
                    new Response(null).body === null,
                    results[0],
                    hex(results[1])
                ].join('|');
            }})();

            // 4. fetch().body as ReadableStream (reader + for-await) and Blob.stream().
            (async function() {{
                var url = 'http://127.0.0.1:{port}/stream';
                var r1 = await fetch(url);
                var isStream = r1.body instanceof ReadableStream;
                var usedBefore = r1.bodyUsed;
                var reader = r1.body.getReader();
                var out1 = [];
                while (true) {{
                    var step = await reader.read();
                    if (step.done) break;
                    out1.push(hex(step.value));
                }}
                var usedAfter = r1.bodyUsed;

                var r2 = await fetch(url);
                var out2 = [];
                for await (var c of r2.body) {{ out2.push(hex(c)); }}

                var blob = new Blob([new Uint8Array([0xde, 0xad, 0xbe, 0xef])]);
                var outBlob = [];
                for await (var bc of blob.stream()) {{ outBlob.push(hex(bc)); }}

                globalThis.__fetchStream = [
                    isStream,
                    usedBefore,
                    usedAfter,
                    out1.join(''),
                    out2.join(''),
                    outBlob.join('')
                ].join('|');
            }})();
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[typeof __streamBasic, typeof __streamControl, typeof __streamResp, typeof __fetchStream].join(',')",
    ) != Ok("string,string,string,string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }

    assert_eq!(
        runtime.eval_to_string("__streamBasic"),
        Ok("[object ReadableStream]|true|true|a|false|b|false".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__streamControl"),
        Ok("done-early|boom|boom".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__streamResp"),
        Ok("true|hi!|686921".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("__fetchStream"),
        Ok("true|false|true|0180feff41|0180feff41|deadbeef".to_string())
    );
}

#[test]
fn v8_fetch_and_xhr_stream_incremental_wire_chunks_and_abort_mid_stream() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    // 1. Gated chunked server: flushes chunk 1 and waits on `gate` before
    // sending chunk 2 + EOF. A buffered client would deadlock here.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (gate1_tx, gate1_rx) = mpsc::channel::<()>();
    let (gate2_tx, gate2_rx) = mpsc::channel::<()>();
    let (gate3_tx, gate3_rx) = mpsc::channel::<()>();

    std::thread::spawn(move || {
        let mut gates = [Some(gate1_rx), Some(gate2_rx), Some(gate3_rx)];
        for (idx, stream) in listener.incoming().take(3).enumerate() {
            let mut stream = stream.expect("accept");
            let gate = gates[idx].take().expect("gate");
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-type: text/plain\r\nconnection: close\r\n\r\n5\r\nhello\r\n"
                )
                .expect("write chunk 1");
                stream.flush().expect("flush chunk 1");
                // Wait until the client has observed chunk 1 (or aborted).
                let _ = gate.recv_timeout(std::time::Duration::from_secs(5));
                let _ = write!(stream, "6\r\n world\r\n0\r\n\r\n");
                let _ = stream.flush();
            });
        }
    });

    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(&format!(
            r#"
            var dec = new TextDecoder();
            // Request 1: fetch().body streams chunk 1 before chunk 2 is sent.
            (async function() {{
                var res = await fetch('http://127.0.0.1:{port}/s1');
                var reader = res.body.getReader();
                var c1 = await reader.read();
                globalThis.__fetchChunk1 = dec.decode(c1.value);
                var c2 = await reader.read();
                var c3 = await reader.read();
                globalThis.__fetchRest = dec.decode(c2.value) + '|' + c3.done;
            }})();

            // Request 2: XHR fires progress with chunk 1 before chunk 2 is sent.
            var xhr = new XMLHttpRequest();
            var xhrProgress = [];
            xhr.onprogress = function(e) {{ xhrProgress.push(e.loaded + ':' + xhr.responseText); }};
            xhr.onload = function() {{ globalThis.__xhrDone = xhr.responseText + '|' + xhrProgress.join(','); }};
            xhr.open('GET', 'http://127.0.0.1:{port}/s2', true);
            xhr.send();
            globalThis.__xhrRef = xhr;

            // Request 3: AbortSignal cancels mid-stream after chunk 1.
            (async function() {{
                var ctrl = new AbortController();
                var res = await fetch('http://127.0.0.1:{port}/s3', {{ signal: ctrl.signal }});
                var reader = res.body.getReader();
                var c1 = await reader.read();
                globalThis.__abortChunk1 = dec.decode(c1.value);
                ctrl.abort();
                try {{
                    await reader.read();
                    globalThis.__abortErr = 'unexpected-ok';
                }} catch (e) {{
                    globalThis.__abortErr = e.name;
                }}
            }})();
            "#
        ))
        .unwrap();

    // Pump until chunk 1 arrives on all three streams BEFORE releasing any gate!
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string(
        "[globalThis.__fetchChunk1 || '', __xhrRef.responseText || '', globalThis.__abortChunk1 || '', globalThis.__abortErr || ''].join('|')",
    ) != Ok("hello|hello|hello|AbortError".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(runtime.eval_to_string("__fetchChunk1"), Ok("hello".to_string()));
    assert_eq!(runtime.eval_to_string("__xhrRef.responseText"), Ok("hello".to_string()));
    assert_eq!(runtime.eval_to_string("__abortChunk1"), Ok("hello".to_string()));
    assert_eq!(runtime.eval_to_string("__abortErr"), Ok("AbortError".to_string()));

    // Now release the server gates so chunk 2 + EOF arrive on requests 1 & 2.
    let _ = gate1_tx.send(());
    let _ = gate2_tx.send(());
    let _ = gate3_tx.send(());

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.eval_to_string("typeof __fetchRest + '|' + typeof __xhrDone")
        != Ok("string|string".to_string())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(runtime.eval_to_string("__fetchRest"), Ok(" world|true".to_string()));
    assert_eq!(
        runtime.eval_to_string("__xhrDone"),
        Ok("hello world|5:hello,11:hello world".to_string())
    );
}

#[test]
fn v8_storage_interface_and_origin_partitioning() {
    let mut rt_a1 = V8Runtime::new(blank_dom());
    rt_a1.set_document_url("https://storage-origin-a.test/first");
    rt_a1.execute("localStorage.clear();").unwrap();

    assert_eq!(
        rt_a1.eval_to_string(
            r#"
            var ctorThrew = false;
            try { new Storage(); } catch (e) { ctorThrew = e instanceof TypeError; }
            localStorage.setItem('alpha', '1');
            localStorage.beta = '2';
            sessionStorage.setItem('sess', 'only-a1');
            var keys = Object.keys(localStorage).sort().join(',');
            var hasBeta = 'beta' in localStorage;
            var lenBefore = localStorage.length;
            var k0 = localStorage.key(0);
            var deleted = delete localStorage.beta;
            [
                ctorThrew,
                localStorage instanceof Storage,
                sessionStorage instanceof Storage,
                Object.prototype.toString.call(localStorage),
                keys,
                hasBeta,
                lenBefore,
                k0,
                deleted,
                localStorage.length,
                localStorage.beta === undefined,
                typeof localStorage.getItem
            ].join('|')
            "#
        ),
        Ok("true|true|true|[object Storage]|alpha,beta|true|2|alpha|true|1|true|function".to_string())
    );

    // Same origin on a different path sees localStorage, but not sessionStorage.
    let mut rt_a2 = V8Runtime::new(blank_dom());
    rt_a2.set_document_url("https://storage-origin-a.test/second");
    assert_eq!(
        rt_a2.eval_to_string(
            "[localStorage.getItem('alpha'), localStorage.length, sessionStorage.getItem('sess')].join('|')"
        ),
        Ok("1|1|".to_string())
    );

    // A different origin cannot read origin A's keys.
    let mut rt_b = V8Runtime::new(blank_dom());
    rt_b.set_document_url("https://storage-origin-b.test/first");
    assert_eq!(
        rt_b.eval_to_string("[localStorage.getItem('alpha') === null, localStorage.length].join('|')"),
        Ok("true|0".to_string())
    );

    rt_a2.execute("localStorage.clear();").unwrap();
    assert_eq!(rt_a1.eval_to_string("localStorage.length"), Ok("0".to_string()));
}

#[test]
fn v8_url_polyfill_resolves_relative_urls_and_query_params() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const url = new URL('/watch?v=abc123&feature=share', 'https://www.youtube.com/feed/subscriptions?persist=1');
            url.searchParams.set('feature', 'related');
            url.searchParams.append('t', '42');
            const relative = new URL('../shorts/xyz?si=token', 'https://www.youtube.com/watch/');
            const params = new URLSearchParams('a=1&a=2&empty=');
            [
                url.href,
                url.origin,
                url.hostname,
                url.searchParams.get('v'),
                url.searchParams.get('feature'),
                relative.href,
                params.getAll('a').join(','),
                String(params.has('empty'))
            ].join('|')
            "#
        ),
        Ok("https://www.youtube.com/watch?v=abc123&feature=related&t=42|https://www.youtube.com|www.youtube.com|abc123|related|https://www.youtube.com/shorts/xyz?si=token|1,2|true".to_string())
    );
}

#[test]
fn v8_supports_document_structure_and_screen() {
    let dom = Parser::new(
        "<html><head><title>Test Title</title></head><body><div id='content'></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string("document.title"),
        Ok("Test Title".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.body.tagName"),
        Ok("BODY".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.head.tagName"),
        Ok("HEAD".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.documentElement.tagName"),
        Ok("HTML".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.defaultView === window"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.nodeType"),
        Ok("9".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("document.nodeName"),
        Ok("#document".to_string())
    );

    // screen stub — desktop dimensions (matches the 1440x1024 viewport the V8
    // bootstrap reports so sites like YouTube take their desktop layout path).
    assert_eq!(
        runtime.eval_to_string("screen.width"),
        Ok("1440".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("screen.height"),
        Ok("1024".to_string())
    );
}

#[test]
fn v8_exposes_iframe_document_surface() {
    let dom = Parser::new("<html><head></head><body></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            "var iframe = document.createElement('iframe'); !!(iframe.contentDocument && iframe.contentDocument.documentElement && iframe.contentWindow && iframe.contentWindow.document)"
        ),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string(
            "var iframe = document.createElement('iframe'); iframe.contentDocument.documentElement.tagName"
        ),
        Ok("HTML".to_string())
    );
}

#[test]
fn engines_hot_swap_behind_the_js_runtime_trait() {
    let dom = blank_dom();
    let mut runtime: Box<dyn JsRuntime> =
        create_runtime(EngineKind::V8, &dom, None, Capabilities::all()).unwrap();

    runtime
        .execute("globalThis.answer = 6 * 7;")
        .unwrap_or_else(|e| panic!("V8 failed to execute: {e}"));
    // Observable through the trait alone: a wrong value would throw and surface
    // as Err from execute.
    runtime
        .execute("if (globalThis.answer !== 42) throw new Error('engine state lost');")
        .unwrap_or_else(|e| panic!("V8 lost state across execute calls: {e}"));
    assert!(
        runtime.execute("syntax error here").is_err(),
        "V8 should surface compile errors"
    );
}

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
    assert_eq!(
        runtime.take_snapshot_rebuild_reason(),
        None
    );
}

// ─── Task 4.2: core Shadow DOM semantics ────────────────────────────────────

fn runtime_with_render_doc(dom: crate::dom::NodePtr) -> V8Runtime {
    let identity = test_identity();
    let render_doc = BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
        .expect("render document should build");
    V8Runtime::with_render_document(dom, Some(Rc::new(RefCell::new(render_doc))))
}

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

#[test]
fn v8_layout_accessors_read_blitz_layout() {
    // Phase 8.2: getBoundingClientRect and the native metric bridge report the
    // real Blitz/Stylo border-box size, not the old 0 stub.
    let dom = Parser::new(
        "<html><body><div id='box' style='width:200px;height:50px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const el = document.getElementById('box');
                const r = el.getBoundingClientRect();
                return [
                    r.width, r.height,
                    el.__aurora_metric__('offsetWidth'),
                    el.__aurora_metric__('clientHeight'),
                ].join('|');
            })()"#
        ),
        Ok("200|50|200|50".to_string())
    );
}

#[test]
fn v8_offset_position_accessors_read_blitz_layout() {
    // The `offsetTop`/`offsetLeft` getters (installed in v8_post.js) read the
    // real Blitz/Stylo box origin via __aurora_metric__ instead of the old
    // static 0 data property. Position is document-relative.
    let dom = Parser::new(
        "<html><body style='margin:0'><div id='box' style='position:absolute;left:40px;top:60px;width:100px;height:20px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const el = document.getElementById('box');
                return [el.offsetLeft, el.offsetTop].join('|');
            })()"#
        ),
        Ok("40|60".to_string())
    );
}

#[test]
fn v8_element_from_point_hits_blitz_layout() {
    // Phase 8.2 follow-up: document.elementFromPoint hit-tests the real Blitz
    // layout instead of the old `return null` stub.
    let dom = Parser::new(
        "<html><body><div id='box' style='position:absolute;left:0;top:0;width:200px;height:100px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const hit = document.elementFromPoint(20, 20);
                return hit ? (hit.id || hit.tagName) : 'null';
            })()"#
        ),
        Ok("box".to_string())
    );
}

#[test]
fn v8_element_from_point_returns_null_without_render_document() {
    let dom = Parser::new("<html><body><div id='box'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string("String(document.elementFromPoint(10, 10))"),
        Ok("null".to_string())
    );
}

#[test]
fn v8_layout_accessors_zero_without_render_document() {
    // No render document attached → no Blitz layout → metrics report 0 (the JS
    // heuristic fallback then takes over in v8_post.js, not exercised here).
    let dom = Parser::new("<html><body><div id='box'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const el = document.getElementById('box');
                const r = el.getBoundingClientRect();
                return [r.width, r.height, el.__aurora_metric__('offsetWidth')].join('|');
            })()"#
        ),
        Ok("0|0|0".to_string())
    );
}

#[test]
fn v8_attach_shadow_creates_distinct_shadow_root() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const root = host.attachShadow({ mode: 'open' });
                return [
                    root !== host,                 // distinct object
                    host.shadowRoot === root,      // host points back at root
                    root.host === host,            // root points back at host
                    root.parentNode === null,      // shadow root is not a light child
                    root.host === host,            // parentNode read preserved host link
                    root.nodeType === 11,          // DocumentFragment node type
                    root.mode === 'open',
                ].join('|');
            })()"#
        ),
        Ok("true|true|true|true|true|true|true".to_string())
    );
}

#[test]
fn v8_shadow_children_are_not_light_dom_children() {
    // A node appended to the shadow root must not appear among the host's light
    // DOM children, and must appear among the shadow root's children.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('p');
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const shadow = document.createElement('span');
                root.appendChild(shadow);
                return [
                    host.childNodes.length,                                // light only
                    Array.prototype.indexOf.call(host.childNodes, shadow), // -1: not light
                    Array.prototype.indexOf.call(host.childNodes, light),  // 0: is light
                    root.childNodes.length,                                // shadow only
                    root.childNodes[0] === shadow,
                ].join('|');
            })()"#
        ),
        Ok("1|-1|0|1|true".to_string())
    );
}

#[test]
fn v8_query_selector_respects_shadow_boundary() {
    // DOM selector queries use the logical DOM even when a composed Blitz tree
    // is attached: a document/host query sees light-DOM matches, and a
    // shadow-root query sees only its own shadow matches.
    let mut runtime = runtime_with_render_doc(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('p');
                light.className = 'target';
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const shadow = document.createElement('p');
                shadow.className = 'target';
                root.appendChild(shadow);
                return [
                    document.querySelectorAll('.target').length, // light only
                    host.querySelectorAll('.target').length,     // light only
                    root.querySelectorAll('.target').length,     // shadow only
                ].join('|');
            })()"#
        ),
        Ok("1|1|1".to_string())
    );
}

#[test]
fn v8_preserves_registered_lifecycle_after_constructor_replaces_prototype() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                let connected = 0;
                class XProtoSwap extends HTMLElement {
                    constructor() {
                        super();
                        Object.setPrototypeOf(this, HTMLElement.prototype);
                    }
                    connectedCallback() { connected++; }
                }
                customElements.define('x-proto-swap', XProtoSwap);
                const el = document.createElement('x-proto-swap');
                document.body.appendChild(el);
                customElements.__aurora_track_custom_element__(el);
                return [connected, typeof el.connectedCallback, el.isConnected].join('|');
            })()"#,
        ),
        Ok("1|function|true".to_string())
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
fn v8_shadycss_lite_rewrites_host_and_slotted_selectors() {
    // ShadyCSS-lite rewrites shadow-scoped selectors to target the flattened
    // (synthetic, no-native-shadow) render tree, scoped by the component tag.
    let mut runtime = V8Runtime::new(blank_dom());
    // The CSS fixtures below contain no single quotes, so they embed directly.
    let mut scope_css = |css: &str| {
        runtime.eval_to_string(&format!(
            "globalThis.__aurora_shadycss__.scopeCss('{css}', 'x-foo')"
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
        runtime.eval_to_string(
            r#"(() => {
                const sc = globalThis.__aurora_shadycss__;
                sc.diagnostics.length = 0;
                sc.scopeCss(':host { color: red; } @keyframes spin { from {} }', 'x-comp');
                return String(sc.diagnostics.length);
            })()"#
        ),
        Ok("0".to_string())
    );

    // Enabled: selector rewrite + at-rule passthrough are recorded.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const sc = globalThis.__aurora_shadycss__;
                globalThis.__aurora_debug_shadycss__ = true;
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
        runtime.eval_to_string(
            r#"(() => {
                const sc = globalThis.__aurora_shadycss__;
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
fn v8_shadow_slot_distribution_assigns_light_children_to_slots() {
    let mut runtime = V8Runtime::new(blank_dom());
    // Intended native behavior: light children are distributed to matching
    // <slot>s and exposed via slot.assignedNodes(). Synthetic shadow has no slot
    // outlets, so this documents the gap rather than current behavior.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('span');
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const slot = document.createElement('slot');
                root.appendChild(slot);
                const assigned = typeof slot.assignedNodes === 'function'
                    ? slot.assignedNodes()
                    : [];
                return String(assigned.length === 1 && assigned[0] === light);
            })()"#
        ),
        Ok("true".to_string())
    );
}

#[test]
#[ignore = "composed-path shadow semantics are unsupported: composedPath() does \
            not yet model the shadow-root boundary between a shadow child and \
            its host. Tracked for native shadow semantics (Phase 4 follow-up)."]
fn v8_composed_path_includes_shadow_root_between_child_and_host() {
    let mut runtime = V8Runtime::new(blank_dom());
    // Intended native behavior: a composed event dispatched inside a shadow tree
    // exposes the shadow root in its composedPath between the target and the host.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const root = host.attachShadow({ mode: 'open' });
                const child = document.createElement('span');
                root.appendChild(child);
                let sawRoot = false, sawHost = false;
                host.addEventListener('ping', (event) => {
                    const path = event.composedPath();
                    sawRoot = path.indexOf(root) !== -1;
                    sawHost = path.indexOf(host) !== -1;
                });
                child.dispatchEvent(new CustomEvent('ping', { bubbles: true, composed: true }));
                return sawRoot + '|' + sawHost;
            })()"#
        ),
        Ok("true|true".to_string())
    );
}

#[test]
fn multiple_runtimes_interleave_and_drop_in_any_order() {
    // Multi-tab support: each tab owns a runtime (and thus a V8 isolate) on the
    // same thread. Operations must be able to interleave across runtimes, and
    // runtimes must be droppable in arbitrary order — not just reverse order of
    // creation (tabs close in whatever order the user closes them).
    let mut first = V8Runtime::new(blank_dom());
    let mut second = V8Runtime::new(blank_dom());
    let mut third = V8Runtime::new(blank_dom());

    first.eval_to_string("globalThis.who = 'first'").unwrap();
    second.eval_to_string("globalThis.who = 'second'").unwrap();
    third.eval_to_string("globalThis.who = 'third'").unwrap();

    // Interleaved access: contexts stay isolated per runtime.
    assert_eq!(first.eval_to_string("who"), Ok("first".to_string()));
    assert_eq!(second.eval_to_string("who"), Ok("second".to_string()));
    assert_eq!(first.eval_to_string("who"), Ok("first".to_string()));

    // Drop the *middle* runtime first, then the oldest; the survivors must
    // still execute. With enter-forever isolates this ordering panics.
    drop(second);
    assert_eq!(first.eval_to_string("who"), Ok("first".to_string()));
    assert_eq!(third.eval_to_string("who"), Ok("third".to_string()));
    drop(first);
    assert_eq!(third.eval_to_string("who"), Ok("third".to_string()));
}

#[test]
fn v8_element_style_is_a_prototype_accessor_not_an_own_property() {
    // An own `style` data property on every wrapper shadowed custom-element
    // class accessors; YouTube's wrapped components then captured the
    // declaration object as a user-supplied `style` prop and crashed their
    // host render.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const div = document.createElement('div');
            const own = Object.prototype.hasOwnProperty.call(div, 'style');
            div.style.width = '5px';
            div.style = 'height: 7px';
            function Wrapped() { HTMLElement.call(this); }
            Wrapped.prototype = Object.create(HTMLElement.prototype);
            Wrapped.prototype.constructor = Wrapped;
            Object.defineProperty(Wrapped.prototype, 'style', { set(v) {}, configurable: true });
            customElements.define('x-wrapped-style', Wrapped);
            const wrapped = document.createElement('x-wrapped-style');
            return [own, div.style.height, typeof wrapped.style].join(',');
            })()
            "#
        ),
        Ok("false,7px,undefined".to_string())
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
        runtime.eval_to_string(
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
        runtime.eval_to_string("document.querySelector('x-shady-host').root.firstChild.isConnected"),
        Ok("false".to_string())
    );
    render_doc.borrow().validate_mirror_integrity().unwrap();
}

#[test]
fn replay_date_pinning_shifts_the_clock_and_keeps_native_dates() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .eval_to_string(&super::determinism::pin_date_script(1_794_595_964_000.0))
        .unwrap();

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const start = 1794595964000;
            const near = (ms) => ms >= start && ms < start + 60000;
            const d = new Date();
            return [
                near(Date.now()),
                near(d.getTime()),
                d instanceof Date,
                d.constructor === Date,
                typeof Date(),
                new Date(0).toISOString(),
                new Date(2020, 1).getMonth(),
                new Date(2020, 1).getDate(),
                Date.UTC(2020, 0, 2),
                Date.parse('2020-01-02T00:00:00Z')
            ].join('|');
            })()
            "#
        ),
        Ok("true|true|true|true|string|1970-01-01T00:00:00.000Z|1|1|1577923200000|1577923200000"
            .to_string())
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
fn v8_window_clicks_dispatch_the_pointer_and_mouse_sequence() {
    let dom = Parser::new(
        "<html><body><div id='outer'><button id='button'>Press</button></div><p id='host'></p></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (button, host) = (find("button"), find("host"));
    let label = match &*button.borrow() {
        crate::dom::Node::Element(el) => el.children[0].clone(),
        _ => unreachable!("button is an element"),
    };
    let mut runtime = V8Runtime::new(dom.clone());
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.seen = [];
            const log = (where) => (e) => seen.push(where + ':' + e.type + ':' + e.target.id
                + ':' + e.isTrusted + ':' + e.bubbles + ':' + e.clientX + ',' + e.clientY);
            for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click']) {
                document.getElementById('button').addEventListener(type, log('button'));
            }
            document.addEventListener('click', log('document'));
            const root = document.getElementById('host').attachShadow({ mode: 'open' });
            root.innerHTML = '<i id="inner">x</i>';
            root.firstChild.addEventListener('click', (e) => { seen.push('inner:click'); e.preventDefault(); });
            document.getElementById('host').addEventListener('click', () => seen.push('host:click'));
            return 'ok';
        })()"#,
        )
        .unwrap();

    assert!(runtime.dispatch_click(&label, 12.0, 34.0));
    let shadow_child = runtime
        .eval_to_string("document.getElementById('host').shadowRoot.firstChild.__aurora_node_id")
        .unwrap();
    let inner = runtime.registry.lookup(shadow_child.parse().unwrap()).unwrap();
    assert!(runtime.dispatch_click(&inner, 1.0, 2.0));

    assert_eq!(
        runtime.eval_to_string("seen.join(' ')").unwrap(),
        [
            "button:pointerdown:button:true:true:12,34",
            "button:mousedown:button:true:true:12,34",
            "button:pointerup:button:true:true:12,34",
            "button:mouseup:button:true:true:12,34",
            "button:click:button:true:true:12,34",
            "document:click:button:true:true:12,34",
            "inner:click",
            "host:click",
            // Spec: retargeted to `host` outside the shadow tree. The JS
            // EventTarget does not retarget yet (prs.md P2.7).
            "document:click:inner:true:true:1,2",
        ]
        .join(" ")
    );
}

#[test]
fn v8_clicks_and_focus_calls_move_focus_with_events() {
    let dom = Parser::new(
        "<html><body><label id='label'>Search <input id='search'></label><p id='para'>text</p>\
         <div id='box' tabindex='2'><span id='inner'>in</span></div><button id='off' disabled>x</button></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (search, para, inner) = (find("search"), find("para"), find("inner"));
    let mut runtime = V8Runtime::new(dom.clone());
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.seen = [];
            for (const type of ['focus', 'blur', 'focusin', 'focusout']) {
                document.addEventListener(type, (e) => seen.push(type + ':' + e.target.id
                    + '<' + (e.relatedTarget ? e.relatedTarget.id : '-') + ':' + e.isTrusted), true);
            }
            return 'ok';
        })()"#,
        )
        .unwrap();

    let active = |runtime: &mut V8Runtime| runtime.eval_to_string("document.activeElement.id || document.activeElement.localName").unwrap();
    assert_eq!(active(&mut runtime), "body");
    runtime.dispatch_click(&search, 5.0, 5.0);
    assert_eq!(active(&mut runtime), "search");
    runtime.dispatch_click(&inner, 5.0, 5.0);
    assert_eq!(active(&mut runtime), "box");
    runtime.dispatch_click(&para, 5.0, 5.0);
    assert_eq!(active(&mut runtime), "body");

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const out = [seen.join(' ')];
            const off = document.getElementById('off'), para = document.getElementById('para');
            const loose = document.createElement('input');
            off.focus(); para.focus(); loose.focus();
            out.push(document.activeElement.localName);
            document.getElementById('search').focus();
            out.push(document.activeElement.id);
            document.getElementById('search').blur();
            out.push(document.activeElement.localName);
            out.push([document.getElementById('search').tabIndex, para.tabIndex,
                document.getElementById('box').tabIndex, off.tabIndex].join(','));
            para.tabIndex = 0; para.focus();
            out.push(document.activeElement.id, para.getAttribute('tabindex'),
                Object.prototype.hasOwnProperty.call(para, 'focus'));
            return out.join(' | ');
        })()"#
        ),
        Ok([
            "focus:search<-:true focusin:search<-:true \
             blur:search<box:true focusout:search<box:true focus:box<search:true focusin:box<search:true \
             blur:box<-:true focusout:box<-:true",
            "body",
            "search",
            "body",
            "0,-1,2,-1",
            "para",
            "0",
            "false",
        ]
        .join(" | "))
    );
}

#[test]
fn v8_typing_into_a_focused_input_edits_its_value() {
    use crate::js_engine::KeyInput;
    let dom = Parser::new(
        "<html><body><input id='search' value='initial'><p id='para'>p</p></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (search, para) = (find("search"), find("para"));
    let mut runtime = V8Runtime::new(dom.clone());
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.seen = [];
            const input = document.getElementById('search');
            input.value = '';
            for (const type of ['keydown', 'keypress', 'keyup', 'input']) {
                document.addEventListener(type, (e) => seen.push(type + ':' + (e.key || e.inputType)
                    + ':' + e.target.localName + ':' + e.isTrusted));
            }
            input.addEventListener('keydown', (e) => { if (e.key === 'x') e.preventDefault(); });
            return 'ok';
        })()"#,
        )
        .unwrap();
    let press = |key: &str, text: Option<&str>| KeyInput {
        key: key.into(),
        code: format!("Key{}", key.to_uppercase()),
        key_code: key.chars().next().map_or(0, |c| c.to_ascii_uppercase() as u32),
        text: text.map(Into::into),
        ..KeyInput::default()
    };

    let unfocused = runtime.dispatch_key(&press("q", Some("q")));
    assert!(!unfocused.editable_target && !unfocused.default_prevented);
    runtime.dispatch_click(&search, 1.0, 1.0);
    for (key, text) in [("h", Some("h")), ("i", Some("i")), ("x", Some("x"))] {
        runtime.dispatch_key(&press(key, text));
    }
    let backspace = runtime.dispatch_key(&KeyInput { key: "Backspace".into(), key_code: 8, ..KeyInput::default() });
    let enter = runtime.dispatch_key(&KeyInput { key: "Enter".into(), key_code: 13, text: Some("\r".into()), ..KeyInput::default() });
    let release = runtime.dispatch_key(&KeyInput { key: "Enter".into(), released: true, ..KeyInput::default() });
    assert!(backspace.editable_target && enter.editable_target && release.editable_target);
    runtime.dispatch_click(&para, 1.0, 1.0);

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const input = document.getElementById('search');
            const out = [input.value, input.getAttribute('value'), input.defaultValue,
                Object.prototype.hasOwnProperty.call(input, 'value')];
            input.defaultValue = 'changed';
            out.push(input.value, input.getAttribute('value'));
            return out.join('|') + ' / ' + seen.join(' ');
        })()"#
        ),
        Ok(format!(
            "h|initial|initial|false|h|changed / {}",
            [
                "keydown:q:body:true keypress:q:body:true",
                "keydown:h:input:true keypress:h:input:true input:insertText:input:true",
                "keydown:i:input:true keypress:i:input:true input:insertText:input:true",
                "keydown:x:input:true",
                "keydown:Backspace:input:true input:deleteContentBackward:input:true",
                "keydown:Enter:input:true keypress:Enter:input:true keyup:Enter:input:true",
            ]
            .join(" ")
        ))
    );
}

#[test]
fn v8_moving_a_custom_element_disconnects_then_reconnects_it() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const log = [];
            class Full extends HTMLElement {
                connectedCallback() { log.push('connected:' + this.parentNode.id); }
                disconnectedCallback() { log.push('disconnected'); }
            }
            class ConnectOnly extends HTMLElement {
                connectedCallback() { log.push('only:' + this.parentNode.id); }
            }
            customElements.define('x-move-full', Full);
            customElements.define('x-move-only', ConnectOnly);
            const a = document.createElement('div'); a.id = 'a';
            const b = document.createElement('div'); b.id = 'b';
            const loose = document.createElement('div'); loose.id = 'loose';
            const looseChild = document.createElement('div'); looseChild.id = 'loose-child';
            loose.appendChild(looseChild);
            document.body.append(a, b);
            const el = document.createElement('x-move-full');
            a.appendChild(el);
            log.push('|');
            b.appendChild(el);
            log.push('|');
            b.removeChild(el); a.insertBefore(el, null);
            log.push('|');
            b.replaceChild(el, b.appendChild(document.createElement('span')));
            log.push('|');
            const only = document.createElement('x-move-only');
            a.appendChild(only); a.removeChild(only); b.appendChild(only);
            log.push('|');
            loose.appendChild(el); looseChild.appendChild(el);
            return log.join(' ');
        })()"#
        ),
        Ok([
            "connected:a |",
            "disconnected connected:b |",
            "disconnected connected:a |",
            "disconnected connected:b |",
            // Known gap: without a disconnectedCallback the shim's
            // once-only connect guard is never reset (see the comment in
            // mutation::enqueue_lifecycle_reactions), so no second connect.
            "only:a |",
            "disconnected",
        ]
        .join(" "))
    );
}

#[test]
fn v8_enter_and_submit_buttons_submit_forms_and_location_navigates() {
    use crate::js_engine::KeyInput;
    let dom = Parser::new(
        "<html><body>\
         <form id='search' action='/results'><input id='query' name='search_query'><input type='hidden' name='sp' value='x'></form>\
         <form id='spa' action='/results'><input id='spa-query' name='q'></form>\
         <form id='buttons' action='https://example.com/go?old=1#frag'><input name='a' value='1'>\
           <input type='checkbox' name='c' checked><input type='checkbox' name='d'>\
           <button id='go' name='btn' value='yes'>Go</button></form>\
         </body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (query, spa_query, go) = (find("query"), find("spa-query"), find("go"));
    let mut runtime = V8Runtime::new(dom.clone());
    runtime.set_document_url("https://www.youtube.com/");
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.seen = [];
            document.addEventListener('submit', (e) => seen.push(e.target.id + ':' + e.isTrusted
                + ':' + (e.submitter ? e.submitter.id : '-')));
            document.getElementById('spa').addEventListener('submit', (e) => e.preventDefault());
            return 'ok';
        })()"#,
        )
        .unwrap();
    let type_text = |runtime: &mut V8Runtime, text: &str| {
        for ch in text.chars() {
            let s = ch.to_string();
            runtime.dispatch_key(&KeyInput { key: s.clone(), text: Some(s), ..KeyInput::default() });
        }
        runtime.dispatch_key(&KeyInput { key: "Enter".into(), key_code: 13, text: Some("\r".into()), ..KeyInput::default() });
    };

    runtime.dispatch_click(&query, 1.0, 1.0);
    type_text(&mut runtime, "lofi beats");
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/results?search_query=lofi+beats&sp=x")
    );

    runtime.dispatch_click(&spa_query, 1.0, 1.0);
    type_text(&mut runtime, "cats");
    assert_eq!(runtime.take_pending_navigation(), None);

    runtime.dispatch_click(&go, 1.0, 1.0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/go?a=1&c=on&btn=yes")
    );

    runtime.eval_to_string("location.assign('/feed/trending'); ''").unwrap();
    assert_eq!(runtime.take_pending_navigation().as_deref(), Some("https://www.youtube.com/feed/trending"));
    runtime.eval_to_string("location.href = '#top'; ''").unwrap();
    assert_eq!(runtime.take_pending_navigation(), None);
    runtime.eval_to_string("location.href = 'https://example.org/'; location.reload(); ''").unwrap();
    assert_eq!(runtime.take_pending_navigation().as_deref(), Some("https://www.youtube.com/#top"));

    assert_eq!(
        runtime.eval_to_string("[location.href, seen.join(' ')].join(' | ')"),
        Ok("https://www.youtube.com/#top | search:true:- spa:true:- buttons:true:go".into())
    );
}

#[test]
fn v8_image_attributes_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://www.youtube.com/results");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const img = document.createElement('img');
            const out = [img.src, img.alt, 'src' in HTMLImageElement.prototype, Object.hasOwn(img, 'src')];
            img.src = '//i.ytimg.com/vi/x/hq720.jpg';
            out.push(img.getAttribute('src'), img.src);
            img.setAttribute('src', 'logo.png');
            out.push(img.src);
            img.removeAttribute('src');
            out.push(img.src);
            img.srcset = 'a.png 1x'; img.sizes = '100vw'; img.alt = 'A';
            out.push(img.outerHTML);
            return out.join(' | ');
        })()"#
        ),
        Ok([
            "",
            "",
            "true",
            "false",
            "//i.ytimg.com/vi/x/hq720.jpg",
            "https://i.ytimg.com/vi/x/hq720.jpg",
            "https://www.youtube.com/logo.png",
            "",
            "<img alt=\"A\" sizes=\"100vw\" srcset=\"a.png 1x\">",
        ]
        .join(" | "))
    );
}

#[test]
fn v8_performance_now_timing_and_user_timing_marks_and_measures() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const t1 = performance.now();
                const t2 = performance.now();
                const m1 = performance.mark('start', { startTime: 12, detail: { n: 1 } });
                const m2 = performance.mark('end', { startTime: 30 });
                const detached = new PerformanceMark('detached', { startTime: 5 });
                const meas1 = performance.measure('span', 'start', 'end');
                const meas2 = performance.measure('opts', { start: 10, end: 25, detail: 'ok' });
                let missingErr = '';
                try { performance.measure('bad', 'no-such-mark'); } catch (e) { missingErr = e.name; }
                let illegalErr = '';
                try { new Performance(); } catch (e) { illegalErr = e.constructor.name; }
                const allNames = performance.getEntries().map(e => `${e.entryType}:${e.name}:${e.startTime}:${e.duration}`).join(',');
                const navLen = performance.getEntriesByType('navigation').length;
                performance.clearMarks('start');
                const afterClearMarks = performance.getEntriesByType('mark').map(e => e.name).join(',');
                performance.clearMeasures();
                const afterClearMeasures = performance.getEntriesByType('measure').length;
                return [
                    performance instanceof Performance,
                    typeof t1 === 'number' && t1 >= 0 && t2 >= t1,
                    performance.timeOrigin > 0,
                    performance.timing.navigationStart > 0 && performance.navigation.type === 0,
                    m1 instanceof PerformanceMark && m1 instanceof PerformanceEntry,
                    m1.detail.n === 1 && m1.duration === 0,
                    detached instanceof PerformanceMark && performance.getEntriesByName('detached').length === 0,
                    meas1 instanceof PerformanceMeasure && meas1 instanceof PerformanceEntry,
                    meas1.duration,
                    meas2.duration,
                    meas2.detail,
                    missingErr,
                    illegalErr,
                    allNames,
                    navLen,
                    afterClearMarks,
                    afterClearMeasures,
                    typeof performance.toJSON().timeOrigin === 'number',
                ].join('|');
            })()"#
        ),
        Ok(
            "true|true|true|true|true|true|true|true|18|15|ok|SyntaxError|TypeError|measure:opts:10:15,mark:start:12:0,measure:span:12:18,mark:end:30:0|0|end|0|true"
                .into()
        )
    );
}

#[test]
fn v8_text_encoder_and_text_decoder_match_whatwg_encoding() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const enc = new TextEncoder();
            const encUndef = Array.from(enc.encode());
            const encSurrogate = Array.from(enc.encode('a\uD800😀'));
            const buf = new Uint8Array(5);
            const r1 = enc.encodeInto('a😀b', buf);

            const dec = new TextDecoder();
            const bom = new Uint8Array([0xEF, 0xBB, 0xBF, 0x68, 0x69]);
            const keepBom = new TextDecoder('utf-8', { ignoreBOM: true }).decode(bom);
            const stripBom = dec.decode(bom);

            // Split BOM + 4-byte UTF-8 sequence across streamed chunks.
            const s1 = dec.decode(new Uint8Array([0xEF, 0xBB]), { stream: true });
            const s2 = dec.decode(new Uint8Array([0xBF, 0xF0, 0x9F]), { stream: true });
            const s3 = dec.decode(new Uint8Array([0x98, 0x80]), { stream: false });

            // Invalid UTF-8 handling: replacement vs fatal TypeError.
            const replaced = dec.decode(new Uint8Array([0x61, 0xFF, 0x62]));
            let fatalErr = '';
            try {
                new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xC2]));
            } catch (e) { fatalErr = e.name; }

            let badLabel = '';
            try { new TextDecoder('invalid-encoding'); } catch (e) { badLabel = e.name; }
            let noNew = '';
            try { TextDecoder(); } catch (e) { noNew = e.name; }

            const latin = new TextDecoder('latin1').decode(new Uint8Array([0x80, 0xE9]));
            const utf16 = new TextDecoder('utf-16le').decode(new Uint8Array([0xFF, 0xFE, 0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE]).buffer);
            const subview = new TextDecoder().decode(new DataView(new Uint8Array([99, 0x6F, 0x6B, 99]).buffer, 1, 2));

            return [
                enc.encoding,
                Object.prototype.toString.call(enc),
                encUndef.length,
                encSurrogate.join(','),
                r1.read + ':' + r1.written + ':' + Array.from(buf).join(','),
                dec.encoding + ':' + dec.fatal + ':' + dec.ignoreBOM,
                stripBom,
                keepBom.charCodeAt(0) === 0xFEFF,
                s1 + '|' + s2 + '|' + s3,
                replaced === 'a\uFFFD' + 'b',
                fatalErr,
                badLabel,
                noNew,
                latin,
                utf16,
                subview,
            ].join(' / ');
        })()"#
        ),
        Ok("utf-8 / [object TextEncoder] / 0 / 97,239,191,189,240,159,152,128 / 3:5:97,240,159,152,128 / utf-8:false:false / hi / true / ||😀 / true / TypeError / RangeError / TypeError / €é / A😀 / ok".into())
    );
}

#[test]
fn v8_click_activation_handles_anchors_prevent_default_nested_submits_and_element_click() {
    let dom = Parser::new(
        "<html><body>\
         <a id='spa' href='/watch?v=1'><span id='spa-child'>Watch</span></a>\
         <a id='jslink' href='javascript:void(0)'>noop</a>\
         <a id='fraglink' href='#sec'>Jump</a>\
         <form id='f' action='/search'><input name='q' value='hi'>\
           <button id='sub' type='submit'><span id='sub-span'>Go</span></button>\
           <button id='dis' type='submit' disabled><span id='dis-span'>No</span></button>\
         </form>\
         <div id='sec'>Target</div>\
         </body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (spa_child, jslink, fraglink, sub_span, dis_span) = (
        find("spa-child"),
        find("jslink"),
        find("fraglink"),
        find("sub-span"),
        find("dis-span"),
    );
    let mut runtime = V8Runtime::new(dom.clone());
    runtime.set_document_url("https://www.youtube.com/");
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.blockNav = true;
            globalThis.clicks = [];
            document.getElementById('spa').addEventListener('click', (e) => {
                clicks.push(e.target.id || 'el');
                if (globalThis.blockNav) e.preventDefault();
            });
            return 'ok';
        })()"#,
        )
        .unwrap();

    // Prevented <a href> runs JS handler and does NOT navigate.
    runtime.dispatch_click(&spa_child, 10.0, 20.0);
    assert_eq!(runtime.take_pending_navigation(), None);
    assert_eq!(runtime.eval_to_string("clicks.join(',')").unwrap(), "spa-child");

    // Unprevented nested child inside <a href> navigates via activation.
    runtime.eval_to_string("globalThis.blockNav = false; ''").unwrap();
    runtime.dispatch_click(&spa_child, 10.0, 20.0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/watch?v=1")
    );

    // Programmatic element.click() fires click + navigates (unless prevented).
    runtime.eval_to_string("document.getElementById('spa').click(); ''").unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/watch?v=1")
    );

    // javascript: and same-document #fragment links do not trigger page reloads.
    runtime.dispatch_click(&jslink, 1.0, 1.0);
    assert_eq!(runtime.take_pending_navigation(), None);
    runtime.dispatch_click(&fraglink, 1.0, 1.0);
    assert_eq!(runtime.take_pending_navigation(), None);

    // Disabled button child never submits; enabled button child submits via press/release.
    runtime.dispatch_click(&dis_span, 1.0, 1.0);
    assert_eq!(runtime.take_pending_navigation(), None);
    runtime.dispatch_mouse_down(&sub_span, 5.0, 5.0, 0);
    runtime.dispatch_mouse_up_and_click(&sub_span, Some(&find("sub")), 5.0, 5.0, 0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/search?q=hi")
    );
}

#[test]
fn v8_checkbox_radio_and_label_activation_sync_checkedness_and_forms() {
    let dom = Parser::new(
        "<html><body><form id='f' action='/save'>\
         <input type='checkbox' id='cb' name='agree'>\
         <label id='cb-lbl' for='cb'>Agree</label>\
         <input type='radio' id='r1' name='choice' value='a' checked>\
         <input type='radio' id='r2' name='choice' value='b'>\
         <button id='go' type='submit'>Save</button>\
         </form></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (cb, cb_lbl, r2, go) = (find("cb"), find("cb-lbl"), find("r2"), find("go"));
    let mut runtime = V8Runtime::new(dom.clone());
    runtime.set_document_url("https://example.com/");
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.events = [];
            for (const id of ['cb', 'r1', 'r2']) {
                const el = document.getElementById(id);
                globalThis[id] = el;
                for (const ev of ['input', 'change']) {
                    el.addEventListener(ev, () => events.push(id + ':' + ev + ':' + el.checked));
                }
            }
            return 'ok';
        })()"#,
        )
        .unwrap();

    runtime.dispatch_click(&cb, 2.0, 2.0);
    assert_eq!(
        runtime.eval_to_string("[cb.checked, cb.defaultChecked, r1.checked, r2.checked].join('|')").unwrap(),
        "true|false|true|false"
    );
    // Label click focuses checkbox and toggles it back off.
    runtime.dispatch_click(&cb_lbl, 2.0, 2.0);
    assert_eq!(runtime.eval_to_string("String(cb.checked)").unwrap(), "false");

    // Radio selection unchecks r1 and checks r2.
    runtime.dispatch_click(&r2, 2.0, 2.0);
    assert_eq!(
        runtime.eval_to_string("[r1.checked, r2.checked].join('|')").unwrap(),
        "false|true"
    );
    assert_eq!(
        runtime.eval_to_string("events.join(' ')").unwrap(),
        "cb:input:true cb:change:true cb:input:false cb:change:false r2:input:true r2:change:true"
    );

    // Toggle checkbox back on via element.click() and submit form.
    runtime.eval_to_string("document.getElementById('cb').click(); ''").unwrap();
    runtime.dispatch_click(&go, 2.0, 2.0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/save?agree=on&choice=b")
    );
}

#[test]
fn v8_inline_handlers_handle_event_phases_textarea_and_web_animations() {
    use crate::js_engine::KeyInput;
    let dom = Parser::new(
        "<html><body>\
         <div id='wrap'>\
           <button id='inline-btn' onclick='globalThis.log.push(\"attr:\" + event.eventPhase)'>Inline</button>\
           <a id='blocked-link' href='/blocked' onclick='globalThis.log.push(\"blocked\"); return false'>Blocked</a>\
         </div>\
         <form id='f' action='/post'>\
           <textarea id='ta' name='msg'>hi</textarea>\
           <button id='sub' type='submit'>Send</button>\
         </form>\
         <div id='host'></div>\
         </body></html>",
    )
    .parse_document();
    let find = |id: &str| super::selectors::query::find_by_id(&dom, id).unwrap();
    let (inline_btn, blocked_link, ta, sub, host) = (
        find("inline-btn"),
        find("blocked-link"),
        find("ta"),
        find("sub"),
        find("host"),
    );
    let mut runtime = V8Runtime::new(dom.clone());
    runtime.set_document_url("https://example.com/");
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.log = [];
            const wrap = document.getElementById('wrap');
            const objListener = { tag: 'obj', handleEvent(e) { globalThis.log.push(this.tag + ':' + e.eventPhase); } };
            wrap.addEventListener('click', objListener, { capture: true });
            wrap.onclick = function(e) { globalThis.log.push('prop:' + e.eventPhase); };
            return 'ok';
        })()"#,
        )
        .unwrap();

    runtime.dispatch_click(&inline_btn, 1.0, 1.0);
    assert_eq!(
        runtime.eval_to_string("globalThis.log.join('|')").unwrap(),
        "obj:1|attr:2|prop:3"
    );

    // Inline `onclick="return false"` calls preventDefault() and blocks anchor navigation.
    runtime.dispatch_click(&blocked_link, 1.0, 1.0);
    assert_eq!(runtime.take_pending_navigation(), None);

    // Clicking & typing in <textarea> edits .value without breaking defaultValue, and submits cleanly.
    runtime.dispatch_click(&ta, 1.0, 1.0);
    runtime.dispatch_key(&KeyInput { key: "!".into(), text: Some("!".into()), ..KeyInput::default() });
    assert_eq!(
        runtime.eval_to_string(
            "(() => { const t = document.getElementById('ta'); return [t.value, t.defaultValue].join('|'); })()"
        ).unwrap(),
        "hi!|hi"
    );
    runtime.dispatch_click(&sub, 1.0, 1.0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/post?msg=hi%21")
    );

    // Web Animations API constructors + ShadowRoot `.Y()` compatibility.
    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                const host = document.createElement('div');
                const frag = document.createDocumentFragment();
                frag.innerHTML = '<span>in</span>';
                const adoptedGone = typeof host.__aurora_adoptShadowRoot === 'undefined';
                frag.Y();
                const nativeRoot = document.createElement('div').attachShadow({ mode: 'open' });
                nativeRoot.Y();
                const anim = new Animation(new KeyframeEffect(host, [{ opacity: 0 }, { opacity: 1 }], 100), document.timeline);
                anim.play();
                const mouse = new MouseEvent('click', { shiftKey: true });
                return [
                    typeof Event.CAPTURING_PHASE,
                    Event.AT_TARGET,
                    Event.BUBBLING_PHASE,
                    mouse.getModifierState('Shift'),
                    mouse.getModifierState('Control'),
                    typeof anim.finished.then,
                    adoptedGone
                ].join('|');
            })()"#
            )
            .unwrap(),
        "number|2|3|true|false|function|true"
    );
    let _ = host;
}

#[test]
fn v8_location_and_history_are_native_interfaces() {
    let dom = Parser::new("<html><body><a id='frag' href='#sec'>s</a><p id='sec'>x</p></body></html>").parse_document();
    let frag = super::selectors::query::find_by_id(&dom, "frag").unwrap();
    let mut runtime = V8Runtime::new(dom);
    runtime.set_document_url("https://example.com/a/b?q=1#h");
    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                const own = Object.getOwnPropertyDescriptor(location, 'href');
                const shape = [
                    Object.prototype.toString.call(location), Object.prototype.toString.call(history),
                    location instanceof Location, history instanceof History,
                    document.location === location, window.location === location,
                    typeof own.get, own.configurable, String(location),
                    [location.protocol, location.host, location.pathname, location.search, location.hash, location.origin].join(' '),
                    document.URL, document.documentURI, document.domain, self.origin,
                ].join('|');
                const errors = [];
                try { new Location(); } catch (e) { errors.push(e.constructor.name); }
                try { Object.getOwnPropertyDescriptor(location, 'href').get.call({}); } catch (e) { errors.push(e.constructor.name); }
                try { location.assign('http://[x'); } catch (e) { errors.push(e.name); }
                try { history.pushState(null, '', 'https://other.example/'); } catch (e) { errors.push(e.name); }
                try { history.pushState(() => {}, ''); } catch (e) { errors.push(e.name); }
                try { history.pushState(null); } catch (e) { errors.push(e.constructor.name); }
                try { document.domain = 'other.example'; } catch (e) { errors.push(e.name); }
                document.domain = 'example.com';
                const state = { d: new Date(3) };
                history.pushState(state, '', '/c');
                const pushed = [history.length, history.state !== state, history.state.d.getTime(),
                    history.state === history.state, location.pathname, document.URL].join(' ');
                history.replaceState(null, '', '?r');
                history.scrollRestoration = 'manual';
                history.scrollRestoration = 'bogus';
                location.hash = 'x';
                const after = [history.length, history.state, location.href, history.scrollRestoration].join(' ');
                return [shape, errors.join(','), pushed, after].join(' :: ');
            })()"#,
            )
            .unwrap(),
        [
            "[object Location]|[object History]|true|true|true|true|function|false|https://example.com/a/b?q=1#h|https: example.com /a/b ?q=1 #h https://example.com|https://example.com/a/b?q=1#h|https://example.com/a/b?q=1#h|example.com|https://example.com",
            "TypeError,TypeError,SyntaxError,SecurityError,DataCloneError,TypeError,SecurityError",
            "2 true 3 true /c https://example.com/c",
            // The fragment navigation added an entry, which restores scroll.
            "3  https://example.com/c?r#x auto",
        ]
        .join(" :: ")
    );
    assert_eq!(runtime.take_pending_navigation(), None);

    runtime.dispatch_mouse_down(&frag, 4.0, 4.0, 0);
    runtime.dispatch_mouse_up_and_click(&frag, Some(&frag), 4.0, 4.0, 0);
    assert_eq!(runtime.take_pending_navigation(), None);
    assert_eq!(runtime.eval_to_string("location.href").unwrap(), "https://example.com/c?r#sec");
    runtime.eval_to_string("location.pathname = '/d'; ''").unwrap();
    assert_eq!(runtime.take_pending_navigation().as_deref(), Some("https://example.com/d?r#sec"));
    runtime.eval_to_string("location = '/e'; ''").unwrap();
    assert_eq!(runtime.take_pending_navigation().as_deref(), Some("https://example.com/e"));
}

#[test]
fn v8_session_history_traverses_same_document_entries() {
    let dom = Parser::new(
        "<html><body><a id='frag' href='#sec'>Section</a><div id='sec'>x</div></body></html>",
    )
    .parse_document();
    let frag = super::selectors::query::find_by_id(&dom, "frag").unwrap();
    let mut runtime = V8Runtime::new(dom);
    runtime.set_document_url("https://example.com/a");
    let mut now = std::time::Instant::now();
    let mut run = |runtime: &mut V8Runtime, script: &str| {
        runtime.execute(script).unwrap();
        now += std::time::Duration::from_millis(5);
        runtime.tick(now);
    };

    run(
        &mut runtime,
        r#"
        globalThis.log = [];
        const where = () => location.pathname + location.hash;
        addEventListener('popstate', e => log.push('pop ' + JSON.stringify(e.state) + ' ' + where()));
        onhashchange = e => log.push('hash ' + new URL(e.oldURL).hash + '>' + new URL(e.newURL).hash);
        const state = { n: 1 };
        history.pushState(state, '', '/b');
        state.n = 99;
        history.pushState({ n: 2 }, '', 'c');
        log.push('len ' + history.length + ' ' + history.state.n);
        history.back();
        log.push('queued ' + where());
        "#,
    );
    run(&mut runtime, "history.go(-1);");
    run(&mut runtime, "history.forward(); history.go(5);");
    run(
        &mut runtime,
        r#"
        history.pushState(null, '', '/d');
        log.push('truncated ' + history.length);
        location.hash = 'x';
        log.push('fragment ' + where() + ' ' + history.length);
        "#,
    );
    runtime.dispatch_mouse_down(&frag, 4.0, 4.0, 0);
    runtime.dispatch_mouse_up_and_click(&frag, Some(&frag), 4.0, 4.0, 0);
    assert_eq!(runtime.take_pending_navigation(), None);
    run(&mut runtime, "log.push('anchor ' + where() + ' ' + history.length); history.back();");
    run(
        &mut runtime,
        r#"
        location.replace('#y');
        log.push('replaced ' + where() + ' ' + history.length);
        const errors = [];
        try { history.pushState(() => {}, ''); } catch (e) { errors.push(e.name); }
        try { history.pushState(null, '', 'https://other.example/'); } catch (e) { errors.push(e.name); }
        log.push('errors ' + errors.join(','));
        log.push('brand ' + (history instanceof History) + ' ' + Object.prototype.toString.call(history));
        "#,
    );

    assert_eq!(
        runtime.eval_to_string("log.join('\\n')").unwrap(),
        [
            "len 3 2",
            "queued /c",
            "pop {\"n\":1} /b",
            "pop null /a",
            "pop {\"n\":1} /b",
            "truncated 3",
            "fragment /d#x 4",
            "hash >#x",
            "anchor /d#sec 5",
            "hash #x>#sec",
            "pop null /d#x",
            "replaced /d#y 5",
            "errors DataCloneError,SecurityError",
            "brand true [object History]",
            "hash #sec>#x",
            "hash #x>#y",
        ]
        .join("\n")
    );
}

#[test]
fn v8_session_history_hands_traversal_past_the_document_to_the_window() {
    let mut runtime = V8Runtime::new(blank_dom());
    let now = std::cell::Cell::new(std::time::Instant::now());
    let tick = |runtime: &mut V8Runtime| {
        now.set(now.get() + std::time::Duration::from_millis(5));
        runtime.tick(now.get());
    };
    let go = |runtime: &mut V8Runtime, delta: i32| {
        assert!(runtime.history_go(delta));
        tick(runtime);
        runtime.take_pending_traversal()
    };
    runtime.set_document_url("https://example.com/a");
    runtime.set_session_history_around(2, 1);
    assert_eq!(runtime.eval_to_string("history.length").unwrap(), "4");
    runtime.execute("history.pushState(null, '', '/a2'); history.back();").unwrap();
    assert_eq!(runtime.document_url().as_deref(), Some("https://example.com/a2"));
    // pushState dropped the entry after this document's.
    assert_eq!(
        runtime.session_history_position(),
        Some(("https://example.com/a2".to_string(), 0))
    );

    tick(&mut runtime);
    assert_eq!(runtime.eval_to_string("location.pathname + ' ' + history.length").unwrap(), "/a 4");
    assert_eq!(go(&mut runtime, -2), Some(-2));
    assert_eq!(go(&mut runtime, -3), None);
    assert_eq!(go(&mut runtime, 1), None);
    assert_eq!(runtime.eval_to_string("location.pathname").unwrap(), "/a2");
    assert_eq!(go(&mut runtime, 1), None);
}

#[test]
fn v8_history_state_window_open_and_relative_anchor_clicks() {
    let dom = Parser::new(
        "<html><body>\
         <a id='rel' href='next'><span id='rel-child'>Next</span></a>\
         </body></html>",
    )
    .parse_document();
    let rel_child = super::selectors::query::find_by_id(&dom, "rel-child").unwrap();
    let mut runtime = V8Runtime::new(dom);
    runtime.set_document_url("https://example.com/start");

    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                history.pushState({ page: 1 }, '', '/docs/guide');
                const afterPush = [location.href, location.pathname, document.URL, history.state.page].join('|');
                history.replaceState({ page: 2 }, '', '/docs/intro?v=2#sec');
                const afterReplace = [location.href, location.pathname, location.search, location.hash, history.state.page].join('|');
                return afterPush + ' :: ' + afterReplace;
            })()"#,
            )
            .unwrap(),
        "https://example.com/docs/guide|/docs/guide|https://example.com/docs/guide|1 :: https://example.com/docs/intro?v=2#sec|/docs/intro|?v=2|#sec|2"
    );

    runtime.dispatch_mouse_down(&rel_child, 4.0, 4.0, 0);
    runtime.dispatch_mouse_up_and_click(&rel_child, Some(&rel_child), 4.0, 4.0, 0);
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/docs/next")
    );

    runtime
        .eval_to_string("(() => { window.open('/popup?id=7'); return 'ok'; })()")
        .unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/popup?id=7")
    );
}

#[test]
fn v8_audio_factory_creates_audio_elements() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const a = new Audio('clip.ogg'), b = new Audio();
        const d = Object.getOwnPropertyDescriptor(Audio, 'prototype');
        const out = [a instanceof HTMLAudioElement, a.localName, a.getAttribute('src'),
            a.getAttribute('preload'), b.hasAttribute('src'), Audio.prototype === HTMLAudioElement.prototype,
            d.writable, d.configurable, Audio.name, Audio.length];
        try { Audio(); } catch (e) { out.push(e.constructor.name); }
        return out.join();
    })()"#
        ),
        Ok("true,audio,clip.ogg,auto,false,true,false,false,Audio,0,TypeError".into())
    );
}

#[test]
fn v8_ytd_app_with_disable_upgrade_stamps_when_attribute_is_removed() {
    let dom = Parser::new("<html><body><ytd-app disable-upgrade='true'></ytd-app></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                class PolymerBase extends HTMLElement {
                    constructor() {
                        super();
                        this.__dataEnabled = false;
                        this.__dataReady = false;
                        this.readyCount = 0;
                        this.connectedBodyCount = 0;
                        this.$ = {};
                        this._initializeProperties();
                    }
                    _initializeProperties() {}
                    _enableProperties() {
                        if (this.__dataEnabled) return;
                        this.__dataEnabled = true;
                        this.ready();
                    }
                    _attachDom() {
                        const pm = document.createElement('div');
                        pm.id = 'page-manager';
                        this.appendChild(pm);
                        this.$['page-manager'] = pm;
                    }
                    ready() {
                        this.readyCount++;
                        this.__dataReady = true;
                        this._attachDom();
                    }
                    connectedCallback() {
                        this._enableProperties();
                        if (this.$['page-manager']) this.connectedBodyCount++;
                    }
                }
                class YtdApp extends PolymerBase {
                    static get observedAttributes() { return ['disable-upgrade']; }
                    _initializeProperties() {
                        if (this.hasAttribute('disable-upgrade')) {
                            this.__isUpgradeDisabled = true;
                        } else {
                            super._initializeProperties();
                        }
                    }
                    _enableProperties() {
                        if (!this.__isUpgradeDisabled) super._enableProperties();
                    }
                    attributeChangedCallback(name, _oldValue, newValue) {
                        if (name === 'disable-upgrade' && this.__isUpgradeDisabled && newValue === null) {
                            super._initializeProperties();
                            this.__isUpgradeDisabled = false;
                            if (this.isConnected) super.connectedCallback();
                        }
                    }
                    connectedCallback() {
                        if (!this.__isUpgradeDisabled) super.connectedCallback();
                    }
                }
                customElements.define('ytd-app', YtdApp);
                const app = document.querySelector('ytd-app');
                const before = [
                    !!app.__isUpgradeDisabled,
                    app.__dataEnabled,
                    app.readyCount,
                    app.connectedBodyCount,
                    !!app.$['page-manager'],
                ].join(',');
                app.removeAttribute('disable-upgrade');
                const after = [
                    !!app.__isUpgradeDisabled,
                    app.__dataEnabled,
                    app.__dataReady,
                    app.readyCount,
                    app.connectedBodyCount,
                    app.$['page-manager'] ? app.$['page-manager'].id : 'missing',
                ].join(',');
                return before + ' -> ' + after;
            })()"#,
            )
            .unwrap(),
        "true,false,0,0,false -> false,true,true,1,1,page-manager"
    );
}

#[test]
fn v8_document_cookie_reads_and_writes_the_cookie_jar() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://cookie-binding.test/page");

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const before = document.cookie;
            document.cookie = 'a=1; Path=/';
            document.cookie = 'b=2';
            document.cookie = 'hidden=1; HttpOnly';
            const both = document.cookie.split('; ').sort().join(',');
            document.cookie = 'a=; Max-Age=0';
            return [JSON.stringify(before), both, document.cookie,
                Object.getOwnPropertyNames(document).indexOf('cookie'),
                typeof Object.getOwnPropertyDescriptor(Document.prototype, 'cookie').set].join('|');
            })()
            "#
        ),
        Ok("\"\"|a=1,b=2|b=2|-1|function".to_string())
    );
    let sent = crate::fetch::cookies::JAR
        .header_for(&url::Url::parse("https://cookie-binding.test/other").unwrap())
        .unwrap_or_default();
    assert_eq!(sent, "b=2");
}

#[test]
fn v8_media_source_extensions_lifecycle_and_capabilities() {
    let dom = Parser::new("<html><body><video id='v'></video></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            (function() {
                function u32be(v) { return [(v >>> 24) & 255, (v >>> 16) & 255, (v >>> 8) & 255, v & 255]; }
                function box(type, payload) {
                    var len = 8 + payload.length;
                    var out = new Uint8Array(len);
                    out.set(u32be(len), 0);
                    for (var i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
                    out.set(payload, 8);
                    return out;
                }
                function concat(arrs) {
                    var total = 0;
                    for (var i = 0; i < arrs.length; i++) total += arrs[i].length;
                    var out = new Uint8Array(total);
                    var off = 0;
                    for (var j = 0; j < arrs.length; j++) { out.set(arrs[j], off); off += arrs[j].length; }
                    return out;
                }
                // Build spec-valid ISO BMFF init segment (ftyp + moov with mvhd, trak, mvex/trex)
                var ftyp = box('ftyp', new Uint8Array([0x69,0x73,0x6f,0x35,0,0,0,0,0x69,0x73,0x6f,0x35]));
                var mvhd = new Uint8Array(20);
                mvhd.set(u32be(1000), 12);
                mvhd.set(u32be(19000), 16);
                var tkhd = new Uint8Array(24);
                tkhd.set(u32be(1), 12);
                var mdhd = new Uint8Array(20);
                mdhd.set(u32be(90000), 12);
                var hdlr = new Uint8Array(20);
                hdlr.set([0x76,0x69,0x64,0x65], 8); // 'vide'
                var avc1Body = new Uint8Array(78);
                avc1Body[24] = 2; avc1Body[25] = 128; // 640
                avc1Body[26] = 1; avc1Body[27] = 104; // 360
                var avc1 = box('avc1', concat([avc1Body, box('avcC', new Uint8Array([1, 0x4d, 0x40, 0x1f]))]));
                var stsdHdr = new Uint8Array(8);
                stsdHdr.set(u32be(1), 4);
                var stsd = box('stsd', concat([stsdHdr, avc1]));
                var stsz = box('stsz', new Uint8Array(12));
                var minf = box('minf', box('stbl', concat([stsd, stsz])));
                var mdia = box('mdia', concat([box('mdhd', mdhd), box('hdlr', hdlr), minf]));
                var trak = box('trak', concat([box('tkhd', tkhd), mdia]));
                var trex = new Uint8Array(24);
                trex.set(u32be(1), 4);
                trex.set(u32be(3000), 12);
                var moov = concat([ftyp, box('moov', concat([box('mvhd', mvhd), trak, box('mvex', box('trex', trex))]))]);

                function makeMoof(baseTime, sampleCount, sampleDur) {
                    var mfhd = new Uint8Array(8);
                    mfhd.set(u32be(1), 4);
                    var tfhd = new Uint8Array(8);
                    tfhd.set([0, 2, 0, 0], 0); // default-base-is-moof
                    tfhd.set(u32be(1), 4);
                    var tfdt = new Uint8Array(8);
                    tfdt.set(u32be(baseTime), 4);
                    // trun: flags = data_offset(1) | sample_duration(0x100) | sample_size(0x200) | sample_flags(0x400)
                    var trun = new Uint8Array(12 + sampleCount * 12);
                    trun.set([0, 0, 7, 1], 0);
                    trun.set(u32be(sampleCount), 4);
                    for (var i = 0; i < sampleCount; i++) {
                        trun.set(u32be(sampleDur), 12 + i * 12);
                        trun.set(u32be(4), 16 + i * 12);
                        // Mark every 30th frame (1s GOP) as keyframe so remove(1, 2) preserves [2, 3]
                        trun.set(u32be((i % 30 === 0) ? 0 : 0x00010000), 20 + i * 12);
                    }
                    var traf = box('traf', concat([box('tfhd', tfhd), box('tfdt', tfdt), box('trun', trun)]));
                    var moof = box('moof', concat([box('mfhd', mfhd), traf]));
                    // Patch trun data_offset = moof.length + 8 (mdat header)
                    var dataOffsetPos = 8 + 16 + 8 + 16 + 16 + 8 + 8;
                    moof.set(u32be(moof.length + 8), dataOffsetPos);
                    var mdat = box('mdat', new Uint8Array(sampleCount * 4));
                    return concat([moof, mdat]);
                }

                globalThis.__mseLog = [];
                globalThis.__mseDone = false;

                var v = document.getElementById('v');
                var ms = new MediaSource();
                var url = URL.createObjectURL(ms);
                __mseLog.push('url:' + (url.indexOf('blob:aurora/') === 0));
                __mseLog.push('sup_h264:' + MediaSource.isTypeSupported('video/mp4; codecs="avc1.4d401f"'));
                __mseLog.push('sup_hevc:' + MediaSource.isTypeSupported('video/mp4; codecs="hev1.1.6.L93.B0"'));
                __mseLog.push('closed:' + ms.readyState);

                ms.addEventListener('sourceopen', function() {
                    __mseLog.push('open:' + ms.readyState);
                    var sb = ms.addSourceBuffer('video/mp4; codecs="avc1.4d401f"');
                    __mseLog.push('sblen:' + ms.sourceBuffers.length);

                    var step = 0;
                    sb.addEventListener('updateend', function() {
                        step++;
                        if (step === 1) {
                            __mseLog.push('meta:' + v.duration + ':' + v.readyState);
                            sb.appendBuffer(makeMoof(0, 30, 3000)); // [0, 1]
                        } else if (step === 2) {
                            sb.appendBuffer(makeMoof(90000, 60, 3000)); // [1, 3]
                        } else if (step === 3) {
                            __mseLog.push('buf:' + sb.buffered.length + ':' + sb.buffered.start(0) + ':' + sb.buffered.end(0) + ':' + v.buffered.end(0) + ':' + v.readyState);
                            sb.remove(1, 2);
                        } else if (step === 4) {
                            __mseLog.push('rem:' + sb.buffered.length + ':' + sb.buffered.start(0) + '-' + sb.buffered.end(0) + ',' + sb.buffered.start(1) + '-' + sb.buffered.end(1));
                            sb.changeType('video/webm; codecs="vp9"');
                            var badTypeErr = '';
                            try { sb.changeType('video/mp4; codecs="hev1.1.6.L93.B0"'); } catch (e) { badTypeErr = e.name; }
                            __mseLog.push('bad:' + badTypeErr);
                            ms.addEventListener('sourceended', function() {
                                __mseLog.push('ended:' + ms.readyState);
                                URL.revokeObjectURL(url);
                                v.src = '';
                                __mseLog.push('detached:' + ms.readyState);
                                globalThis.__mseDone = true;
                            });
                            ms.endOfStream();
                        }
                    });
                    sb.appendBuffer(moov);
                    __mseLog.push('updating:' + sb.updating);
                });

                v.src = url;
            })();
            "#,
        )
        .unwrap();

    for _ in 0..16 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(runtime.eval_to_string("String(__mseDone)"), Ok("true".into()));
    assert_eq!(
        runtime.eval_to_string("__mseLog.join('|')"),
        Ok(
            "url:true|sup_h264:true|sup_hevc:false|closed:closed|open:open|sblen:1|updating:true|meta:19:1|buf:1:0:3:3:3|rem:2:0-1,2-3|bad:NotSupportedError|ended:ended|detached:closed"
                .into()
        )
    );

    // MediaCapabilities.decodingInfo
    runtime
        .execute(
            r#"
            globalThis.__capResult = '';
            Promise.all([
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="avc1.4d401f"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 },
                    audio: { contentType: 'audio/mp4; codecs="mp4a.40.2"', channels: '2', bitrate: 128000, samplerate: 44100 }
                }),
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="hev1.1.6.L93.B0"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 }
                }),
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="avc1.4d401f"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 },
                    keySystemConfiguration: { keySystem: 'com.widevine.alpha' }
                })
            ]).then(function(res) {
                globalThis.__capResult = res.map(function(r) { return r.supported + ':' + r.smooth; }).join('|');
            });
            "#,
        )
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__capResult"),
        Ok("true:true|false:false|false:false".into())
    );
}

#[test]
fn v8_media_source_abort_order_and_live_seekable() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
        var video = document.createElement('video');
        var ms = new MediaSource();
        var events = [], sb;
        ms.addEventListener('sourceopen', () => {
            sb = ms.addSourceBuffer('video/webm; codecs="vp8"');
            for (const name of ['updatestart', 'update', 'abort', 'updateend']) {
                sb.addEventListener(name, () => events.push(name));
            }
            sb.appendBuffer(new Uint8Array(0));
            sb.abort();
            Promise.resolve().then(() => events.push('microtask'));
        });
        video.src = URL.createObjectURL(ms);
    "#,
        )
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("events.join(',')").unwrap(),
        "microtask,updatestart,abort,updateend"
    );
    let bytes = include_bytes!("../../tests/media/two-frames.webm");
    runtime
        .execute(&format!(
            "sb.timestampOffset = 6; sb.appendBuffer(new Uint8Array({bytes:?}));"
        ))
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime
            .eval_to_string(
                r#"
            function range() {
                const r = video.seekable;
                return r.length ? [r.start(0), r.end(0)].join('-') : 'empty';
            }
            ms.setLiveSeekableRange(7, 12);
            const finite = range();
            ms.duration = Infinity;
            const live = range();
            ms.clearLiveSeekableRange();
            [finite, live, range()].join('|');
        "#
            )
            .unwrap(),
        "0-8|6-12|0-8"
    );
}

#[test]
fn v8_media_playback_clock_seeking_and_ended_events() {
    let dom = Parser::new("<html><body><video id='v'></video></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    // Two 1 fps VP8 frames. EOS derives duration from buffered media.
    let bytes = include_bytes!("../../tests/media/two-frames.webm");
    runtime
        .execute(&format!("var clip = new Uint8Array({bytes:?})"))
        .unwrap();

    runtime
        .execute(
            r#"
            globalThis.__events = [];
            var v = document.getElementById('v');
            ['play', 'pause', 'seeking', 'seeked', 'timeupdate', 'ratechange', 'ended'].forEach(function(t) {
                v.addEventListener(t, function() { __events.push(t); });
            });
            var ms = new MediaSource();
            ms.addEventListener('sourceopen', function() {
                var sb = ms.addSourceBuffer('video/webm; codecs="vp8"');
                sb.addEventListener('updateend', function() {
                    ms.endOfStream();
                    v.playbackRate = 2.0;
                    v.play();
                });
                sb.appendBuffer(clip);
            });
            v.src = URL.createObjectURL(ms);
            "#,
        )
        .unwrap();

    for _ in 0..6 {
        runtime.tick(std::time::Instant::now());
    }
    let t0 = std::time::Instant::now();
    assert!(runtime.has_active_media());

    // Advance clock 250ms at 2x speed -> +0.5s (clamped per-tick step 0.25s * 2.0 = 0.5s).
    let _ = runtime.advance_media(t0 + std::time::Duration::from_millis(250));
    let t_after = runtime
        .eval_to_string("document.getElementById('v').currentTime.toFixed(2)")
        .unwrap();
    assert!(
        t_after.parse::<f64>().unwrap() >= 0.45,
        "expected currentTime to advance, got {t_after}"
    );

    // Seek near the end and let playback finish.
    runtime
        .execute("document.getElementById('v').currentTime = 1.9;")
        .unwrap();
    runtime.tick(t0 + std::time::Duration::from_millis(260));
    let _ = runtime.advance_media(t0 + std::time::Duration::from_millis(450));
    assert_eq!(
        runtime.eval_to_string(
            "var v = document.getElementById('v'); [v.ended, v.paused, v.currentTime].join('|')"
        ),
        Ok("true|true|2".into())
    );
    // Real segments can finish decoding after the playback clock reaches EOS.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while runtime.has_active_media() && std::time::Instant::now() < deadline {
        runtime.advance_media(t0 + std::time::Duration::from_millis(450));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!runtime.has_active_media());
    #[cfg(feature = "media-ffmpeg")]
    assert_eq!(
        runtime.eval_to_string("[v.videoWidth, v.videoHeight].join('x')").unwrap(),
        "16x16"
    );
    let evs = runtime.eval_to_string("__events.join(',')").unwrap();
    for expected in ["ratechange", "play", "seeking", "seeked", "timeupdate", "ended"] {
        assert!(evs.contains(expected), "missing {expected} in events: {evs}");
    }
}

#[test]
fn v8_fullscreen_api_lifecycle_and_window_sync() {
    let dom = Parser::new(
        "<html><body><div id='player' style='color: red;'><video id='v'></video></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            globalThis.__fsLog = [];
            document.addEventListener('fullscreenchange', function() {
                __fsLog.push('change:' + (document.fullscreenElement ? document.fullscreenElement.id : 'null'));
            });
            var player = document.getElementById('player');
            __fsLog.push('enabled:' + document.fullscreenEnabled);
            __fsLog.push('initial:' + document.fullscreenElement);
            var detached = document.createElement('div');
            detached.requestFullscreen().catch(function(e) {
                __fsLog.push('detachedErr:' + e.name);
            });
            player.requestFullscreen().then(function() {
                __fsLog.push('entered:' + (document.fullscreenElement === player) + ':' + (document.webkitFullscreenElement === player) + ':' + player.getAttribute('data-aurora-fullscreen'));
            });
            "#,
        )
        .unwrap();

    // Rust window should see the pending enter-fullscreen request.
    assert_eq!(runtime.take_fullscreen_request(), Some(true));
    assert_eq!(runtime.take_fullscreen_request(), None);

    // Exiting from the window (e.g. Escape / F11) clears fullscreenElement,
    // restores the original inline style, and fires fullscreenchange.
    runtime.exit_fullscreen();
    assert_eq!(runtime.take_fullscreen_request(), None);
    assert_eq!(
        runtime.eval_to_string(
            "[String(document.fullscreenElement), document.fullscreen, document.getElementById('player').getAttribute('style'), String(document.getElementById('player').getAttribute('data-aurora-fullscreen'))].join('|')"
        ),
        Ok("null|false|color: red;|null".into())
    );
    let log = runtime.eval_to_string("__fsLog.join('|')").unwrap();
    for part in [
        "enabled:true",
        "initial:null",
        "detachedErr:TypeError",
        "change:player",
        "entered:true:true:1",
        "change:null",
    ] {
        assert!(log.contains(part), "missing {part} in fullscreen log: {log}");
    }
}

#[test]
fn v8_media_session_and_player_shortcuts() {
    let dom = Parser::new(
        "<html><body><div class='html5-video-player'><video id='v' src='clip.mp4'></video></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            globalThis.__msLog = [];
            var v = document.getElementById('v');
            v.duration = 120;
            v.currentTime = 30;
            v.volume = 0.5;
            navigator.mediaSession.metadata = new MediaMetadata({
                title: 'Stone In Focus',
                artist: 'Aphex Twin',
                artwork: [{ src: 'cover.jpg', sizes: '512x512', type: 'image/jpeg' }]
            });
            navigator.mediaSession.playbackState = 'playing';
            navigator.mediaSession.playbackState = 'invalid-ignored';
            navigator.mediaSession.setPositionState({ duration: 120, playbackRate: 1, position: 30 });
            navigator.mediaSession.setActionHandler('nexttrack', function(d) {
                __msLog.push('session:' + d.action);
            });
            var badAction = '';
            try { navigator.mediaSession.setActionHandler('bogus', function() {}); } catch (e) { badAction = e.name; }
            var badPos = '';
            try { navigator.mediaSession.setPositionState({ duration: 10, position: 20 }); } catch (e) { badPos = e.name; }
            __msLog.push('meta:' + navigator.mediaSession.metadata.title + ':' + navigator.mediaSession.playbackState + ':' + badAction + ':' + badPos);
            "#,
        )
        .unwrap();

    // Hardware nexttrack goes to the Media Session action handler.
    assert!(runtime.trigger_media_action("nexttrack"));
    // Unregistered actions fall back directly to the active <video> element.
    assert!(runtime.trigger_media_action("playpause"));
    assert!(runtime.trigger_media_action("mute"));
    assert!(runtime.trigger_media_action("seekforward10"));
    assert!(runtime.trigger_media_action("seekbackward"));
    assert!(runtime.trigger_media_action("volumeup"));
    assert!(runtime.trigger_media_action("fullscreen"));
    assert_eq!(runtime.take_fullscreen_request(), Some(true));

    assert_eq!(
        runtime.eval_to_string(
            "var v = document.getElementById('v'); [v.paused, v.muted, v.currentTime, v.volume, document.fullscreenElement.className].join('|')"
        ),
        Ok("false|false|35|0.55|html5-video-player".into())
    );
    let log = runtime.eval_to_string("__msLog.join('|')").unwrap();
    assert!(log.contains("meta:Stone In Focus:playing:TypeError:TypeError"), "log={log}");
    assert!(log.contains("session:nexttrack"), "log={log}");
}

#[test]
fn v8_link_attributes_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://www.youtube.com/watch?v=1");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const link = document.createElement('link');
            const out = [
                link.href,
                link.rel,
                link.crossOrigin === null,
                link.disabled,
                'href' in HTMLLinkElement.prototype,
                Object.hasOwn(link, 'href'),
                Object.hasOwn(link, 'type'),
            ];
            link.href = '/s/player/www-player.css';
            link.rel = 'stylesheet';
            link.as = 'style';
            link.media = 'screen';
            link.type = 'text/css';
            link.crossOrigin = 'use-credentials';
            link.integrity = 'sha256-abc';
            link.hreflang = 'en';
            link.referrerPolicy = 'no-referrer';
            link.disabled = true;
            out.push(
                link.getAttribute('href'),
                link.href,
                link.getAttribute('rel'),
                link.rel,
                link.as,
                link.media,
                link.type,
                link.crossOrigin,
                link.integrity,
                link.hreflang,
                link.referrerPolicy,
                link.disabled,
                link.hasAttribute('disabled')
            );
            link.crossOrigin = 'unknown-token';
            link.disabled = false;
            out.push(link.crossOrigin, link.hasAttribute('disabled'));
            link.crossOrigin = null;
            out.push(link.crossOrigin === null, link.hasAttribute('crossorigin'));
            return out.join('|');
        })()"#
        ),
        Ok([
            "",
            "",
            "true",
            "false",
            "true",
            "false",
            "false",
            "/s/player/www-player.css",
            "https://www.youtube.com/s/player/www-player.css",
            "stylesheet",
            "stylesheet",
            "style",
            "screen",
            "text/css",
            "use-credentials",
            "sha256-abc",
            "en",
            "no-referrer",
            "true",
            "true",
            "anonymous",
            "false",
            "true",
            "false",
        ]
        .join("|"))
    );
}

#[test]
fn v8_link_stylesheet_loads_and_fires_events() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            let _ = reader.read_line(&mut request_line);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            if request_line.contains("/ok.css") {
                let css = "#target { width: 123px; }";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/css\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{css}",
                    css.len()
                );
            } else {
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
            }
        }
    });

    let base_url = format!("http://127.0.0.1:{port}/index.html");
    let dom = Parser::new("<html><head></head><body><div id='target'></div></body></html>")
        .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, Some(&base_url), &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(render_doc.clone()));
    runtime.set_document_url(&base_url);
    runtime
        .execute(
            r#"
            globalThis.__events = [];
            const ok = document.createElement('link');
            ok.id = 'ok-css';
            ok.addEventListener('load', e => __events.push('ok:load:' + e.isTrusted));
            ok.addEventListener('error', () => __events.push('ok:error'));
            ok.rel = 'stylesheet';
            ok.href = '/ok.css';
            document.head.appendChild(ok);

            const bad = document.createElement('link');
            bad.id = 'bad-css';
            bad.addEventListener('load', () => __events.push('bad:load'));
            bad.addEventListener('error', e => __events.push('bad:error:' + e.isTrusted));
            bad.rel = 'stylesheet';
            bad.href = '/missing.css';
            document.head.appendChild(bad);
            "#,
        )
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (runtime.has_pending_loads() || render_doc.borrow().has_pending_resources())
        && std::time::Instant::now() < deadline
    {
        runtime.tick(crate::clock::now());
        if render_doc.borrow().has_delivered_resources() {
            render_doc.borrow_mut().perform_layout();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Deliver any events whose fetches completed on the final iteration.
    runtime.tick(crate::clock::now());
    render_doc.borrow_mut().perform_layout();

    let mut events: Vec<String> = runtime
        .eval_to_string("__events.join(',')")
        .unwrap()
        .split(',')
        .map(String::from)
        .collect();
    events.sort();
    assert_eq!(events, vec!["bad:error:true", "ok:load:true"]);
    assert_eq!(
        runtime.eval_to_string("getComputedStyle(document.getElementById('target')).width"),
        Ok("123px".into())
    );
}

#[test]
fn v8_atob_and_btoa_preserve_latin1_bytes_and_throw_on_invalid() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            // Full 0x00..=0xFF binary Latin-1 roundtrip (must NOT UTF-8 encode >= 0x80).
            let raw = '';
            for (let i = 0; i < 256; i++) raw += String.fromCharCode(i);
            const encoded = btoa(raw);
            const decoded = atob(encoded);
            let roundtripOk = decoded.length === 256;
            for (let i = 0; i < 256 && roundtripOk; i++) {
                if (decoded.charCodeAt(i) !== i) roundtripOk = false;
            }
            // High byte 0xA7 must encode as single byte 0xA7 ("pw=="), NOT UTF-8 [0xC2, 0xA7] ("wqc=").
            const highByte = btoa(String.fromCharCode(0xA7));
            // Forgiving-base64 decode: strips ASCII whitespace and accepts unpadded input.
            const unpadded = atob(' \t\n\f\r aGVsbG8 ');
            let btoaErr = '';
            try { btoa('\u0100'); } catch (e) { btoaErr = e.name; }
            let atobErr = '';
            try { atob('a'); } catch (e) { atobErr = e.name; }
            return [roundtripOk, highByte, unpadded, btoaErr, atobErr].join('|');
        })()"#
        ),
        Ok("true|pw==|hello|InvalidCharacterError|InvalidCharacterError".into())
    );
}

#[test]
fn v8_postmessage_empty_post_length_origin_referer_and_stream_body() {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_bg = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            let mut cl = String::new();
            let mut origin = String::new();
            let mut referer = String::new();
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let v = v.trim();
                    if k.eq_ignore_ascii_case("content-length") {
                        cl = v.to_string();
                        content_len = v.parse().unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("origin") {
                        origin = v.to_string();
                    } else if k.eq_ignore_ascii_case("referer") {
                        referer = v.to_string();
                    }
                }
            }
            let mut body = vec![0u8; content_len];
            if content_len > 0 {
                let _ = reader.read_exact(&mut body);
            }
            let path = req_line.split_whitespace().nth(1).unwrap_or("").to_string();
            seen_bg.lock().unwrap().push(format!(
                "{path}|cl={cl}|origin={origin}|referer={referer}|body={}",
                String::from_utf8_lossy(&body)
            ));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
            );
        }
    });

    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/watch?v=1"));
    runtime
        .execute(&format!(
            r#"
            globalThis.__msgs = [];
            window.addEventListener('message', e => __msgs.push(e.data + '@' + e.origin + ':' + (e.source === window)));
            window.postMessage('hi', '*');
            window.postMessage('blocked', 'https://other.example');
            globalThis.__done = 0;
            fetch('http://127.0.0.1:{port}/empty', {{ method: 'POST' }}).then(() => __done++);
            const stream = new ReadableStream({{
                start(ctrl) {{
                    ctrl.enqueue(new TextEncoder().encode('{{"ok":true}}'));
                    ctrl.close();
                }}
            }});
            fetch('http://127.0.0.1:{port}/stream', {{ method: 'POST', body: stream }}).then(() => __done++);
            "#
        ))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        if runtime.eval_to_string("__done").ok().as_deref() == Some("2")
            && runtime.eval_to_string("__msgs.length").ok().as_deref() == Some("1")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert_eq!(
        runtime.eval_to_string("__msgs.join(',')"),
        Ok(format!("hi@http://127.0.0.1:{port}:true"))
    );
    assert!(
        runtime
            .eval_to_string("navigator.appVersion.indexOf('Chrome/') >= 0")
            .unwrap()
            == "true"
    );
    let mut records = seen.lock().unwrap().clone();
    records.sort();
    assert_eq!(
        records,
        vec![
            format!("/empty|cl=0|origin=http://127.0.0.1:{port}|referer=http://127.0.0.1:{port}/watch?v=1|body="),
            format!("/stream|cl=11|origin=http://127.0.0.1:{port}|referer=http://127.0.0.1:{port}/watch?v=1|body={{\"ok\":true}}"),
        ]
    );
}
