use super::*;
use crate::js_engine::JsRuntime;

/// Evaluates each expression in a page with two frames, whose windows are
/// `F` and `G`; the answers are Chrome's.
fn check(cases: &[(&str, &str)]) {
    let html =
        "<html><body><iframe id=f></iframe><iframe id=g></iframe><div id=h></div></body></html>";
    let mut rt = V8Runtime::new(Parser::new(html).parse_document());
    rt.execute(
        "const [f, g, h] = ['f', 'g', 'h'].map(id => document.getElementById(id));
         const F = f.contentWindow, G = g.contentWindow;
         const shape = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k);
             return d && [d.get?.name, d.set?.name, d.enumerable, d.configurable].join() };",
    )
    .unwrap();
    for (expression, expected) in cases {
        let source = format!("try {{ String({expression}) }} catch (e) {{ String(e) }}");
        assert_eq!(
            rt.eval_to_string(&source).as_deref(),
            Ok(*expected),
            "{expression}"
        );
    }
}

#[test]
fn window_attributes_are_accessors() {
    let readonly = |names: &str| {
        let shapes = names
            .split(' ')
            .map(|name| format!("get {name},,true,true"));
        shapes.collect::<Vec<_>>().join("|")
    };
    let writable = |names: &str| {
        let shapes = names
            .split(' ')
            .map(|name| format!("get {name},set {name},true,true"));
        shapes.collect::<Vec<_>>().join("|")
    };
    let b =
        "closed frameElement originAgentCluster crypto localStorage sessionStorage trustedTypes";
    let c = "frames parent event clientInformation status external performance \
        devicePixelRatio visualViewport screen length";
    let shapes = |names: &str| format!("'{names}'.split(' ').map(k => shape(window, k)).join('|')");
    check(&[
        ("shape(window, 'top')", "get top,,true,false"),
        // Plain values in Aurora, but as fixed as Chrome's accessors.
        (
            "['window', 'document'].map(k => { const d = Object.getOwnPropertyDescriptor(window, k); return [d.writable, d.enumerable, d.configurable] })",
            "false,true,false,false,true,false",
        ),
        (&shapes(b), &readonly(b)),
        (&shapes(c), &writable(c)),
        // They still have their values.
        (
            "[clientInformation === navigator, localStorage instanceof Storage, devicePixelRatio]",
            "true,true,1",
        ),
        (
            "[crypto === crypto, performance.now() >= 0, document === h.ownerDocument]",
            "true,true,true",
        ),
        (
            "[window === globalThis, self === window, frames === window, originAgentCluster]",
            "true,true,true,true",
        ),
    ]);
}

#[test]
fn some_can_be_replaced_and_some_can_not() {
    check(&[
        (
            "['self', 'frames', 'parent', 'event', 'external', 'performance', 'screen', 'clientInformation']
                .map(k => { G[k] = 5; const d = Object.getOwnPropertyDescriptor(G, k); return [G[k], d.value, d.writable] }).join('|')",
            "5,5,true|5,5,true|5,5,true|5,5,true|5,5,true|5,5,true|5,5,true|5,5,true",
        ),
        (
            "['window', 'document', 'top', 'closed', 'frameElement', 'crypto'].map(k => { const old = F[k]; F[k] = 5; return F[k] === old })",
            "true,true,true,true,true,true",
        ),
        ("['window', 'document', 'top', 'closed', 'crypto'].map(k => delete F[k])", "false,false,false,true,true"),
        ("Object.defineProperty(F, 'document', { value: 1 })", "TypeError: Cannot redefine property: document"),
        ("(() => { 'use strict'; window.top = 5 })()", "TypeError: Cannot set property top of #<Window> which has only a getter"),
    ]);
}

#[test]
fn a_removed_frame_is_closed_and_has_no_relatives() {
    let state =
        "[F.closed, F.parent === window, F.top === window, F.frameElement === f, F.self === F]";
    check(&[
        ("[closed, parent === window, top === window, frameElement]", "false,true,true,"),
        (state, "false,true,true,true,true"),
        // The innermost of nested frames sees the outermost window.
        (
            "(() => { const inner = F.document.createElement('iframe'); F.document.body.append(inner);
                const w = inner.contentWindow; return [w.parent === F, w.top === window, w.frameElement === inner] })()",
            "true,true,true",
        ),
        ("(f.remove(), [F.closed, F.parent, F.top, F.frameElement, F.self === F, F.document.nodeType])", "true,,,,true,9"),
    ]);
}

#[test]
fn event_is_the_one_being_dispatched() {
    check(&[
        ("event", "undefined"),
        (
            "(() => { const seen = [], e = new Event('x', { bubbles: true }), inner = new Event('y');
                h.addEventListener('y', () => seen.push(event === inner));
                h.addEventListener('x', () => { seen.push(event === e); h.dispatchEvent(inner); seen.push(event === e) });
                document.addEventListener('x', { handleEvent() { seen.push(event === e) } });
                h.onx = 1; h.dispatchEvent(e); return [seen, event] })()",
            "true,true,true,true,",
        ),
        ("(() => { let r; h.onclick = () => r = event.type; h.click(); return r })()", "click"),
        ("(() => { let r; const t = new EventTarget, e = new Event('k'); t.addEventListener('k', () => r = event === e); t.dispatchEvent(e); return r })()", "true"),
        // A window doesn't learn about events in shadow trees.
        (
            "(() => { const seen = [], root = h.attachShadow({ mode: 'open' }); root.innerHTML = '<b></b>';
                const note = () => seen.push(typeof event), e = new Event('z', { bubbles: true, composed: true });
                for (const target of [root.firstChild, root, h]) target.addEventListener('z', note);
                root.firstChild.dispatchEvent(e); return seen })()",
            "undefined,undefined,object",
        ),
        // Each window has its own.
        (
            "(() => { const seen = [], b = G.document.body, e = new G.Event('q');
                b.addEventListener('q', () => seen.push(event === e, G.event === undefined));
                b.addEventListener('q', G.eval('(() => parent.inner = event?.type)'));
                b.dispatchEvent(e); return [seen, inner] })()",
            "true,true,q",
        ),
        ("(event = 7, h.addEventListener('w', () => globalThis.last = event), h.dispatchEvent(new Event('w')), last)", "7"),
    ]);
}

#[test]
fn members_that_ask_something_of_the_browser() {
    let missing = |name: &str, given: u32| {
        format!(
            "TypeError: Failed to execute '{name}' on 'Window': 2 arguments required, but only {given} present."
        )
    };
    check(&[
        (
            "[status, status = 5, typeof status, (status = null, status)]",
            ",5,string,null",
        ),
        (
            "['stop', 'print', 'captureEvents', 'releaseEvents', 'moveTo', 'resizeBy'].map(k => [window[k].name, window[k].length, window[k](1, 2)])",
            "stop,0,,print,0,,captureEvents,0,,releaseEvents,0,,moveTo,2,,resizeBy,2,",
        ),
        ("moveTo()", &missing("moveTo", 0)),
        ("resizeBy(1)", &missing("resizeBy", 1)),
        (
            "moveTo(0, { valueOf() { throw new RangeError('mine') } })",
            "RangeError: mine",
        ),
        (
            "[external, external === external, external.AddSearchProvider(), external.IsSearchProviderInstalled()]",
            "[object External],true,,",
        ),
        (
            "new External",
            "TypeError: Failed to construct 'External': Illegal constructor",
        ),
    ]);
}
