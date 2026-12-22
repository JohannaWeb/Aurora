use super::{V8Runtime, blank_dom};

fn eval(source: &str) -> String {
    V8Runtime::new(blank_dom())
        .eval_to_string(source)
        .expect("the script runs")
}

#[test]
fn v8_init_mouse_event_sets_every_field() {
    assert_eq!(
        eval(
            r#"(() => {
            const e = document.createEvent('MouseEvents');
            const result = e.initMouseEvent('click', true, 1, window, 2, 10.9, '20', 30, 40,
                true, false, 1, 0, 65537, document.body);
            const defaults = document.createEvent('MouseEvent');
            defaults.initMouseEvent('move');
            return [result, e.type, e.bubbles, e.cancelable, e.view === window, e.detail, e.screenX,
                e.screenY, e.clientX, e.clientY, e.x, e.pageY, e.ctrlKey, e.altKey, e.shiftKey,
                e.metaKey, e.button, e.which, e.relatedTarget === document.body, e.isTrusted,
                defaults.type, defaults.bubbles, defaults.view, defaults.clientX,
                defaults.relatedTarget, defaults.which].map(String).join();
        })()"#
        ),
        "undefined,click,true,true,true,2,10,20,30,40,30,40,true,false,true,false,1,2,true,false,\
         move,false,null,0,null,1"
    );
}

#[test]
fn v8_init_methods_of_the_other_events() {
    assert_eq!(
        eval(
            r#"(() => {
            const make = (kind, ...args) => {
                const e = document.createEvent(kind);
                e['init' + kind](...args);
                return e;
            };
            const ui = make('UIEvent', 'a', true, false, window, 3);
            const key = make('KeyboardEvent', 'b', false, true, null, 'Enter', 1, true, false, true);
            const text = make('CompositionEvent', 'c', false, false, null, 'abc');
            const custom = make('CustomEvent', 'd', false, false, { n: 7 });
            const port = new MessageChannel().port1;
            const message = make('MessageEvent', 'e', false, false, 5, 'o\ud800', 'id', window, new Set([port]));
            const storage = make('StorageEvent', 'f', false, false, 'k', null, 'new', 'u', localStorage);
            return [ui.view === window, ui.detail, key.key, key.location, key.ctrlKey, key.altKey,
                key.shiftKey, key.cancelable, text.data, custom.detail.n, make('CustomEvent', 'g').detail,
                message.data, message.origin === 'o\ufffd', message.lastEventId, message.source === window,
                message.ports[0] === port, Object.isFrozen(message.ports), storage.key, storage.oldValue,
                storage.newValue, storage.url, storage.storageArea === localStorage].map(String).join();
        })()"#
        ),
        "true,3,Enter,1,true,false,true,true,abc,7,null,5,true,id,true,true,true,k,null,new,u,true"
    );
}

#[test]
fn v8_init_methods_check_receiver_and_arguments() {
    assert_eq!(
        eval(
            r#"(() => {
            const attempt = f => { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } };
            const e = document.createEvent('MouseEvent');
            const init = MouseEvent.prototype.initMouseEvent;
            return [
                attempt(() => init.call(new Event('x'), 'y')),
                attempt(() => init.call({}, 'y')),
                attempt(() => e.initMouseEvent()),
                attempt(() => e.initMouseEvent('x', 0, 0, {})),
                attempt(() => e.initMouseEvent('x', 0, 0, null, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, {})),
                attempt(() => e.initMouseEvent('x', 0, 0, undefined, Symbol())).split(':')[0],
                attempt(() => new MessageEvent('x').initMessageEvent('y', 0, 0, 0, '', '', null, 5)),
                JSON.stringify(e.type), init.name, init.length, 'prototype' in init,
                attempt(() => new init('x')).split(':')[0],
            ].join('\n');
        })()"#
        ),
        "TypeError: Illegal invocation\n\
         TypeError: Illegal invocation\n\
         TypeError: Failed to execute 'initMouseEvent' on 'MouseEvent': 1 argument required, but only 0 present.\n\
         TypeError: Failed to execute 'initMouseEvent' on 'MouseEvent': parameter 4 is not of type 'Window'.\n\
         TypeError: Failed to execute 'initMouseEvent' on 'MouseEvent': parameter 15 is not of type 'EventTarget'.\n\
         TypeError\n\
         TypeError: Failed to execute 'initMessageEvent' on 'MessageEvent': parameter 8 is not iterable.\n\
         \"\"\ninitMouseEvent\n1\nfalse\nTypeError"
    );
}

#[test]
fn v8_init_methods_leave_a_dispatching_event_alone_and_reset_a_used_one() {
    assert_eq!(
        eval(
            r#"(() => {
            const e = new MouseEvent('first', { cancelable: true, clientX: 4 });
            const seen = [];
            document.body.addEventListener('first', event => {
                event.preventDefault();
                event.initMouseEvent('second', true, false, null, 0, 0, 0, 9);
                seen.push(event.type, event.bubbles, event.clientX);
            });
            document.body.dispatchEvent(e);
            seen.push(e.defaultPrevented, e.target === document.body);
            e.stopPropagation();
            e.initMouseEvent('second', true, true, null, 0, 0, 0, 9);
            seen.push(e.type, e.clientX, e.defaultPrevented, e.target, e.cancelBubble);
            return seen.map(String).join();
        })()"#
        ),
        "first,false,4,true,true,second,9,false,null,false"
    );
}
