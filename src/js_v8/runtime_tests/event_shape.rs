use super::blank_dom;
use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn event_members_live_on_the_prototype() {
    let dom = Parser::new("<html><body><div id='p'><span id='c'></span></div></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const p = document.getElementById('p'), c = document.getElementById('c');
                const e = new CustomEvent('x', { bubbles: true, cancelable: true, detail: 7 });
                const seen = [];
                p.addEventListener('x', ev => {
                    seen.push(ev.eventPhase, ev.target === c, ev.currentTarget === p,
                        ev.composedPath().length > 2, ev.detail);
                    ev.returnValue = false;
                    ev.isTrusted = true;
                });
                const first = c.dispatchEvent(e);
                const e2 = new Event('x', { bubbles: true });
                c.addEventListener('x', ev => ev.stopImmediatePropagation());
                c.addEventListener('x', () => seen.push('late'));
                c.dispatchEvent(e2);
                let thrown = '';
                try { c.dispatchEvent({ type: 'x' }); } catch (err) { thrown = err.name; }
                const d = Object.getOwnPropertyDescriptor(Event.prototype, 'type');
                return [Object.getOwnPropertyNames(e).join(','), first, e.defaultPrevented,
                    e.isTrusted, e.eventPhase, e.target === c, e.currentTarget, e.cancelBubble,
                    e.composedPath().length, typeof e.timeStamp, d.get.name, thrown,
                    seen.join(',')].join('|');
            })()"#
        ),
        Ok("isTrusted|false|true|false|0|true||false|0|number|get type|TypeError|3,true,true,true,7".to_string())
    );
}

#[test]
fn event_subclasses_keep_their_fields_on_their_prototypes() {
    let mut runtime = V8Runtime::new(Parser::new("<html><body></body></html>").parse_document());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const m = new MouseEvent('click', { clientX: 5, button: 2, shiftKey: 1 });
                const k = new KeyboardEvent('keydown', { key: 'a', keyCode: 65 });
                const p = new PointerEvent('pointerdown', { pointerType: 'mouse', clientY: 3 });
                const msg = new MessageEvent('message', { data: 1, ports: [] });
                return [Object.getOwnPropertyNames(m).join(','), Object.getOwnPropertyNames(k).join(','),
                    m.clientX, m.x, m.button, m.which, m.shiftKey, m.getModifierState('Shift'),
                    'clientX' in k, k.key, k.which, p.pointerType, p.clientY, p instanceof MouseEvent,
                    Object.getPrototypeOf(PointerEvent) === MouseEvent, MouseEvent.length,
                    'clientX' in MouseEvent.prototype, Object.hasOwn(PointerEvent.prototype, 'clientX'),
                    msg.data, Object.isFrozen(msg.ports), KeyboardEvent.DOM_KEY_LOCATION_LEFT].join('|');
            })()"#
        ),
        Ok("isTrusted|isTrusted|5|5|2|3|true|true|false|a|65|mouse|3|true|true|1|true|false|1|true|1".to_string())
    );
}

#[test]
fn window_reports_its_position_bars_and_security() {
    let mut runtime = V8Runtime::new(Parser::new("<html><body></body></html>").parse_document());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const d = Object.getOwnPropertyDescriptor(window, 'screenX');
                const out = [window.screenX, window.screenTop, window.opener, typeof window.isSecureContext,
                    toolbar.visible, String(menubar), toolbar === window.toolbar, toolbar !== menubar,
                    d.get.name, typeof d.set, Object.getOwnPropertyNames(toolbar).length];
                window.opener = 5;
                let thrown = '';
                try { new BarProp(); } catch (e) { thrown = e.name; }
                out.push(window.opener, typeof Object.getOwnPropertyDescriptor(window, 'opener').value, thrown,
                    typeof SharedArrayBuffer, crossOriginIsolated);
                return out.join('|');
            })()"#
        ),
        Ok("0|0||boolean|true|[object BarProp]|true|true|get screenX|function|0|5|number|TypeError|undefined|false".to_string())
    );
}

#[test]
fn create_event_knows_the_legacy_names_and_rejects_the_rest() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const kind = name => {
                    try {
                        const event = document.createEvent(name);
                        const proto = Object.getPrototypeOf(event);
                        return proto.constructor.name + (event.type === '' ? '' : '?');
                    } catch (e) { return e.name; }
                };
                const none = (() => {
                    try { document.createEvent(); } catch (e) { return e.name; }
                })();
                return [kind('MouseEvents'), kind('mouseevent'), kind('UIEvents'),
                    kind('HTMLEvents'), kind('SVGEvents'), kind('CustomEvent'),
                    kind('PointerEvent'), kind('TouchEvent'), kind('Object'), kind('U\u0130Event'), none,
                    document.createEvent.length,
                    Object.prototype.hasOwnProperty.call(Document.prototype, 'createEvent')
                ].join('|');
            })()"#
        ),
        Ok(
            "MouseEvent|MouseEvent|UIEvent|Event|Event|CustomEvent|NotSupportedError\
            |NotSupportedError|NotSupportedError|NotSupportedError|TypeError|1|true"
                .to_string()
        )
    );
}

#[test]
fn interfaces_have_class_strings_and_webidl_lengths() {
    let mut runtime = V8Runtime::new(blank_dom());
    let mut check = |script: &str, expected: &str| {
        assert_eq!(runtime.eval_to_string(script).as_deref(), Ok(expected));
    };
    check(
        "[performance, new Event('x'), new MouseEvent('x'), new CustomEvent('x'), new Headers(), \
          new AbortController(), new Image(), new Uint8Array(1), new Error('x'), [], {}] \
            .map(o => Object.prototype.toString.call(o).slice(8, -1)).join()",
        "Performance,Event,MouseEvent,CustomEvent,Headers,AbortController,HTMLImageElement,\
         Uint8Array,Error,Array,Object",
    );
    // Typed arrays inherit one shared getter.
    check(
        "[Uint8Array, Error, Array].some(c => Object.hasOwn(c.prototype, Symbol.toStringTag))",
        "false",
    );
    check(
        "const tag = Object.getOwnPropertyDescriptor(MouseEvent.prototype, Symbol.toStringTag); \
         [tag.value, tag.writable, tag.enumerable, tag.configurable].join()",
        "MouseEvent,false,false,true",
    );
    check(
        "[atob, fetch, structuredClone, getComputedStyle, performance.now, performance.mark, \
          document.addEventListener, AbortSignal.abort, Response, Request, XMLHttpRequest.prototype.open] \
            .map(f => f.length).join()",
        "1,1,1,1,0,1,2,0,0,1,2",
    );
    let mut fresh = V8Runtime::new(blank_dom());
    assert_eq!(
        fresh.eval_to_string(
            "[atob('YQ=='), new Response('x').status, String(new Blob(['a']).size)].join()"
        ),
        Ok("a,200,1".to_string())
    );
}
