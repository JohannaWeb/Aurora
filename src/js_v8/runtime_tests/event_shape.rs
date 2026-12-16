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
