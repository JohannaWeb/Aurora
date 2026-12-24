use super::blank_dom;
use crate::js_v8::V8Runtime;

#[test]
fn engine_functions_report_native_source_and_page_functions_keep_theirs() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const show = f => Function.prototype.toString.call(f);
        let constructed = 'no';
        try { new Function.prototype.toString(); } catch (e) { constructed = e.name; }
        [
            show(fetch),
            String(XMLHttpRequest),
            show(Function.prototype.toString),
            Function.prototype.toString.length,
            constructed,
            show(function page(a) { return a; }),
            show(Math.max),
        ].join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok([
            "function fetch() { [native code] }",
            "function XMLHttpRequest() { [native code] }",
            "function toString() { [native code] }",
            "0",
            "TypeError",
            "function page(a) { return a; }",
            "function max() { [native code] }",
        ]
        .join("|"))
    );
    let err = runtime
        .eval_to_string("Function.prototype.toString.call({})")
        .unwrap_err();
    assert!(err.contains("TypeError"), "{err}");
}

#[test]
fn platform_members_are_unconstructible_named_functions() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const shape = (f, name) => {
            let constructs = true;
            try { new f(); } catch (e) { constructs = false; }
            return f.name === name && !Object.prototype.hasOwnProperty.call(f, 'prototype')
                && !constructs && Function.prototype.toString.call(f).includes('[native code]');
        };
        const get = (proto, key) => Object.getOwnPropertyDescriptor(proto, key).get;
        const shapes = [
            shape(Document.prototype.createElement, 'createElement'),
            shape(EventTarget.prototype.addEventListener, 'addEventListener'),
            shape(URLSearchParams.prototype.append, 'append'),
            shape(get(Navigator.prototype, 'appName'), 'get appName'),
            shape(atob, 'atob'),
        ].every(Boolean);
        const params = new URLSearchParams('a=1');
        params.append('b', '2');
        let receiverError = '';
        try { URLSearchParams.prototype.get.call({}, 'a'); } catch (e) { receiverError = e.name; }
        let hits = 0;
        document.addEventListener('x', () => hits++);
        document.dispatchEvent(new Event('x'));
        [
            shapes,
            params.toString(),
            atob(btoa('hi')),
            document.createElement('p').localName,
            hits,
            receiverError,
            new XMLHttpRequest() instanceof XMLHttpRequest,
            new Blob(['ab']).size,
            new URLSearchParams() instanceof URLSearchParams,
        ].join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok("true|a=1&b=2|hi|p|1|TypeError|true|2|true".to_string())
    );
}

#[test]
fn engine_functions_report_native_source_to_other_frames() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const frame = document.createElement('iframe');
        (document.body || document.documentElement).append(frame);
        const child = frame.contentWindow;
        // Every function `owner` offers, as `reader`'s toString shows it.
        function visible(reader, owner) {
            const show = reader.Function.prototype.toString, found = [];
            const check = (path, object) => {
                for (const key of Reflect.ownKeys(object)) {
                    const member = Object.getOwnPropertyDescriptor(object, key);
                    for (const part of ['value', 'get', 'set']) {
                        const f = member[part];
                        if (typeof f === 'function' && !show.call(f).endsWith('{ [native code] }'))
                            found.push(path + String(key));
                    }
                }
            };
            for (const key of Object.getOwnPropertyNames(owner)) {
                const value = Object.getOwnPropertyDescriptor(owner, key).value;
                if (!/^[A-Z]/.test(key) || typeof value !== 'function') continue;
                if (!show.call(value).endsWith('{ [native code] }')) found.push(key);
                check(key + '.', value);
                if (value.prototype) check(key + '#', value.prototype);
            }
            return found.join() || 'none';
        }
        const page = function page(a) { return a; };
        [
            visible(window, window), visible(child, window), visible(window, child),
            child.Function.prototype.toString.call(Event),
            child.Function.prototype.toString.call(page),
        ].join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok([
            "none",
            "none",
            "none",
            "function Event() { [native code] }",
            "function page(a) { return a; }",
        ]
        .join("|"))
    );
}
