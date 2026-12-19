use super::{V8Runtime, blank_dom};

#[test]
fn readonly_dom_accessors_validate_their_receiver() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const frame = document.createElement('iframe');
            const host = document.createElement('div');
            for (const [proto, key, node, other] of [
                [Element.prototype, 'shadowRoot', host, document],
                [HTMLIFrameElement.prototype, 'contentWindow', frame, host],
                [HTMLIFrameElement.prototype, 'contentDocument', frame, host]
            ]) {
                const d = Object.getOwnPropertyDescriptor(proto, key);
                if (!d || d.set || !d.enumerable || !d.configurable ||
                    d.get.length || d.get.call(node) !== null ||
                    Object.hasOwn(node, key) || Reflect.set(node, key, 1)) return key;
                for (const invalid of [{}, other, node.classList]) {
                    try { d.get.call(invalid); return 'receiver ' + key; }
                    catch (e) { if (!(e instanceof TypeError)) throw e; }
                }
            }
            const root = host.attachShadow({mode:'open'});
            if (host.shadowRoot !== root || Object.hasOwn(host,'shadowRoot')) return 'open';
            const closed = document.createElement('div');
            closed.attachShadow({mode:'closed'});
            try { closed.attachShadow({mode:'open'}); return 'reopened'; }
            catch (e) { if (e.name !== 'NotSupportedError') throw e; }
            return closed.shadowRoot === null && !Object.hasOwn(closed,'shadowRoot');
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn blank_frames_have_independent_globals_documents_and_prototypes() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const frame = document.createElement('iframe');
            const sibling = document.createElement('iframe');
            document.body.appendChild(frame);
            document.body.appendChild(sibling);
            const w = frame.contentWindow, d = frame.contentDocument;
            const other = sibling.contentWindow;
            if (w === window || w === other || w.self !== w || w.window !== w ||
                w.parent !== window || w.top !== window || w.frameElement !== frame ||
                w !== frame.contentWindow) return 'window';
            if (d === document || w.document !== d || d.defaultView !== w ||
                d.documentElement.tagName !== 'HTML' || !d.head || !d.body ||
                !(d instanceof w.Document) || d instanceof Document) return 'document';
            w.Array.prototype.frameOnly = 1;
            if (w.Array === Array || w.Object === Object || w.Element === Element ||
                other.Array.prototype.frameOnly || [].frameOnly ||
                w.eval('window === globalThis && [].frameOnly') !== 1) return 'intrinsics';
            const item = d.createElement('div');
            item.id = 'inside';
            d.body.appendChild(item);
            if (item.ownerDocument !== d || !(item instanceof w.HTMLElement) ||
                d.getElementById('inside') !== item || document.getElementById('inside') ||
                other.document.getElementById('inside')) return 'nodes';
            const nested = d.createElement('iframe');
            d.body.appendChild(nested);
            return nested.contentWindow.top === window && nested.contentWindow.parent === w;
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn removing_a_frame_or_ancestor_discards_its_window() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const host = document.createElement('div');
            const f = document.createElement('iframe');
            host.appendChild(f);
            if (f.contentDocument !== null || f.contentWindow !== null) return 'detached';
            document.body.appendChild(host);
            const first = f.contentWindow;
            document.body.removeChild(host);
            document.body.appendChild(host);
            const second = f.contentWindow;
            host.removeChild(f);
            if (f.contentDocument !== null || f.contentWindow !== null) return 'removed';
            host.appendChild(f);
            return first !== second && second !== f.contentWindow;
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn unsupported_frame_origins_do_not_expose_the_parent_document() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"['sandbox','src'].every(key => {
            const f = document.createElement('iframe');
            f.setAttribute(key, key === 'src' ? 'https://other.invalid/' : '');
            document.body.appendChild(f);
            return f.contentDocument === null && f.contentWindow === null;
        })"#
        ),
        Ok("true".into())
    );
}

#[test]
fn window_registry_uses_native_prototype_and_definition_map() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"(() => {
            const r = window.customElements;
            const p = CustomElementRegistry.prototype;
            if (!(r instanceof CustomElementRegistry) || r.constructor !== CustomElementRegistry ||
                Object.prototype.toString.call(r) !== '[object CustomElementRegistry]' ||
                Reflect.set(window, 'customElements', {}) || r !== window.customElements ||
                Object.getOwnPropertyNames(r).length) return 'interface';
            for (const key of ['get', 'define', 'getName', 'upgrade', 'whenDefined']) {
                if (!Object.hasOwn(p, key) || p[key].length !== (key === 'define' ? 2 : 1)) return key;
            }
            try { p.get.call(Object.create(p), 'x-box'); return 'brand'; }
            catch (e) { if (!(e instanceof TypeError)) throw e; }
            class Box extends HTMLElement {}
            const pending = r.whenDefined('x-box');
            if (pending !== r.whenDefined('x-box') || r.getName(Box) !== null) return 'pending';
            pending.then(ctor => globalThis.resolvedBox = ctor);
            r.define('x-box', Box);
            const other = new CustomElementRegistry();
            if (other.get('x-box') !== undefined) return 'shared';
            class Other extends HTMLElement {}
            other.define('x-box', Other);
            return r.get('x-box') === Box && r.getName(Box) === 'x-box' &&
                other.get('x-box') === Other && other.getName(Box) === null;
        })()"#),
        Ok("true".into())
    );
    assert_eq!(
        runtime.eval_to_string("resolvedBox === customElements.get('x-box')"),
        Ok("true".into())
    );
}

#[test]
fn child_registries_and_node_handles_are_realm_local() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const frame = document.createElement('iframe');
            document.body.appendChild(frame);
            const w = frame.contentWindow;
            customElements.define('x-item', class extends HTMLElement {});
            if (w.customElements.get('x-item') !== undefined) return 'shared';
            w.eval("customElements.define('x-item', class extends HTMLElement {})");
            const el = w.document.createElement('x-item');
            if (!(el instanceof w.customElements.get('x-item')) ||
                el instanceof customElements.get('x-item')) return 'constructor';
            // Numeric wrapper IDs overlap. A foreign argument must never
            // substitute an unrelated local node in a mutation.
            const before = document.body.childNodes.length;
            try { document.body.appendChild(el); } catch (e) {}
            return document.body.childNodes.length === before || document.body.lastChild === el;
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn child_frame_tasks_run_in_their_window_and_stop_on_removal() {
    use crate::js_engine::EventLoopScheduler;
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.eval_to_string(r#"
        const f = document.createElement('iframe');
        document.body.appendChild(f);
        const child = f.contentWindow;
        child.eval(`
            window.log = [];
            new MutationObserver(() => log.push('mutation')).observe(document.body, { childList: true });
            document.body.appendChild(document.createElement('p'));
            setTimeout(function() { log.push(this === window ? 'timer' : 'wrong'); }, 0);
            requestAnimationFrame(() => log.push('raf'));
        `);
    "#).unwrap();
    let now = crate::clock::now();
    assert!(runtime.next_deadline().is_some());
    assert!(runtime.deliver_mutation_records());
    assert!(runtime.tick(now));
    assert!(runtime.has_animation_frame_callbacks());
    assert!(runtime.drain_animation_frame_callbacks(now));
    assert_eq!(
        runtime.eval_to_string("child.log.join(',')"),
        Ok("mutation,timer,raf".into())
    );
    runtime
        .eval_to_string("child.setInterval(() => child.log.push('stale'), 0); f.remove()")
        .unwrap();
    runtime.tick(crate::clock::now());
    assert_eq!(runtime.eval_to_string("child.log.length"), Ok("3".into()));
}

#[test]
fn initial_document_inherits_creator_origin_and_base() {
    use crate::js_engine::NavigationHost;
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://frames.test/dir/index.html");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const frame = document.createElement('iframe');
            document.body.appendChild(frame);
            const w = frame.contentWindow;
            w.localStorage.setItem('test-frame', 'ok');
            const value = localStorage.getItem('test-frame');
            localStorage.removeItem('test-frame');
            return w.origin === 'https://frames.test' && w.location.origin === 'null' &&
                w.isSecureContext && w.document.URL === 'about:blank' &&
                w.document.baseURI === document.baseURI && value === 'ok';
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn failed_lifecycle_lookup_does_not_register_a_partial_definition() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            class Bad extends HTMLElement {
                get connectedCallback() { throw new Error('test'); }
            }
            try { customElements.define('x-retry', Bad); return 'no error'; }
            catch (e) { if (e.message !== 'test') throw e; }
            class Good extends HTMLElement {}
            customElements.define('x-retry', Good);
            return customElements.get('x-retry') === Good;
        })()"#
        ),
        Ok("true".into())
    );
}

#[test]
fn frame_insertion_queues_load_and_exposes_a_live_frame_list() {
    use crate::js_engine::{EventLoopScheduler, NavigationHost};
    let dom = crate::html::Parser::new("<iframe name='parsed'></iframe>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime.set_document_url("https://frames.test/index.html");
    assert_eq!(
        runtime.eval_to_string(
            r#"
            const events = [];
            const a = document.querySelector('iframe');
            a.onload = e => events.push(e.isTrusted ? 'a' : 'untrusted');
            const b = document.createElement('iframe');
            b.name = 'second';
            b.onload = () => events.push('b');
            document.body.prepend(b);
            const c = document.createElement('iframe');
            c.onload = () => events.push('removed');
            document.body.append(c);
            c.remove();
            window.length === 2 && window[0] === b.contentWindow && window[1] === window.parsed &&
                frames.second === window[0] && (0 in window) && (1 in window) && !(2 in window) &&
                a.contentWindow.origin === 'https://frames.test' && events.length === 0;
        "#
        ),
        Ok("true".into())
    );
    assert!(runtime.tick(crate::clock::now()));
    assert_eq!(
        runtime.eval_to_string(
            r#"
            const loaded = events.join(',');
            b.name = 'renamed';
            const named = window.second === undefined && window.renamed === window[0];
            b.remove();
            loaded + '|' + named + '|' + (length === 1 && window[0] === window.parsed);
        "#
        ),
        Ok("a,b|true|true".into())
    );
}

#[test]
#[cfg(not(windows))]
fn srcdoc_replaces_the_document_and_keeps_the_window_proxy() {
    use crate::js_engine::{EventLoopScheduler, NavigationHost};
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://frames.test/dir/page");
    assert_eq!(
        runtime.eval_to_string(r#"
            const frame = document.createElement('iframe');
            const loadLog = [];
            frame.onload = () => loadLog.push(frame.contentDocument.URL);
            document.body.append(frame);
            const view = frame.contentWindow;
            const oldDocument = view.document;
            const oldArray = view.Array;
            view.expando = true;
            frame.srcdoc = '<p id="marker">Hello</p><script>window.scriptRan = document.currentScript.tagName;</script>';
            frame.src = 'https://other.invalid';
            view === frame.contentWindow && view.document !== oldDocument && view.Array !== oldArray &&
                view.expando === undefined && view.document.getElementById('marker').textContent === 'Hello' &&
                view.document.baseURI === document.baseURI && view.document.URL === 'about:srcdoc';
        "#),
        Ok("true".into())
    );
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("[view.scriptRan, view.document.readyState, ...loadLog].join('|')"),
        Ok("SCRIPT|complete|about:srcdoc".into())
    );
    assert_eq!(
        runtime.eval_to_string(
            r#"
            frame.removeAttribute('src');
            frame.removeAttribute('srcdoc');
            view === frame.contentWindow && view.document.URL === 'about:blank';
        "#
        ),
        Ok("true".into())
    );
}

#[test]
#[cfg(not(windows))]
fn same_origin_url_frames_commit_the_final_document_and_enforce_embedding_headers() {
    use crate::js_engine::{EventLoopScheduler, NavigationHost};
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(3) {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            BufReader::new(&stream).read_line(&mut request).unwrap();
            let (response, body) = if request.starts_with("GET /start ") {
                ("302 Found\r\nLocation: /dir/final", "")
            } else if request.starts_with("GET /deny ") {
                (
                    "200 OK\r\nX-Frame-Options: DENY",
                    "<script>window.denied = true;</script>",
                )
            } else {
                (
                    "200 OK",
                    "<p>child</p><script>window.ran = document.URL;</script>",
                )
            };
            write!(stream, "HTTP/1.1 {response}\r\nContent-Type: text/html\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/parent"));
    runtime
        .eval_to_string(
            r#"
        const f = document.createElement('iframe');
        f.src = '/start';
        document.body.append(f);
        const initialWindow = f.contentWindow;
        let done = false;
        f.onload = () => done = true;
        const denied = document.createElement('iframe');
        denied.src = '/deny';
        document.body.append(denied);
    "#,
        )
        .unwrap();
    let start = std::time::Instant::now();
    while runtime.has_pending_loads() && start.elapsed() < std::time::Duration::from_secs(5) {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string(r#"
            done && initialWindow === f.contentWindow &&
                f.contentDocument.URL === location.origin + '/dir/final' &&
                f.contentWindow.ran === f.contentDocument.URL &&
                denied.contentDocument.URL === 'about:blank' && denied.contentWindow.denied === undefined;
        "#),
        Ok("true".into())
    );
}
