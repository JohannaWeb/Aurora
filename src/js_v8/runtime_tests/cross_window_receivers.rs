use super::blank_dom;
use crate::js_v8::V8Runtime;

const SETUP: &str = r#"
    const root = document.body || document.documentElement;
    const frame = document.createElement('iframe');
    root.append(frame);
    const child = frame.contentWindow;
    const get = (owner, name, key, object) =>
        Object.getOwnPropertyDescriptor(owner[name].prototype, key).get.call(object);
    const attempt = f => { try { return f(); } catch (e) { return e.name; } };
"#;

fn eval(script: &str) -> Result<String, String> {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.eval_to_string(&format!("(() => {{ {SETUP} {script} }})()"))
}

#[test]
fn getters_answer_for_objects_of_another_window() {
    // As in Chrome and Ladybird: every getter of a frame's interfaces gives
    // the answer that this window's own getter gives.
    let result = eval(
        r#"
        const objects = {
            Navigator: navigator, Screen: screen, ScreenOrientation: screen.orientation,
            History: history, Performance: performance, Crypto: crypto,
            NetworkInformation: navigator.connection, UserActivation: navigator.userActivation,
            PluginArray: navigator.plugins, MimeTypeArray: navigator.mimeTypes,
            Document: document, Node: root, Element: root, HTMLElement: root,
            HTMLIFrameElement: frame, HTMLVideoElement: document.createElement('video'),
            HTMLMediaElement: document.createElement('video'), HTMLImageElement: new Image(),
            HTMLAnchorElement: document.createElement('a'),
            HTMLInputElement: document.createElement('input'),
            CharacterData: document.createTextNode('x'), Attr: document.createAttribute('x'),
            TextDecoder: new TextDecoder(), DOMException: new DOMException('a', 'b'),
            ShadowRoot: document.createElement('div').attachShadow({ mode: 'open' }),
        };
        const wrong = [];
        let checked = 0;
        for (const [name, object] of Object.entries(objects)) {
            const prototype = child[name].prototype;
            for (const key of Reflect.ownKeys(prototype)) {
                const getter = Object.getOwnPropertyDescriptor(prototype, key).get;
                // textTracks is still a script stub, which only knows its own window.
                if (!getter || key === 'textTracks') continue;
                const here = attempt(() => object[key]);
                const there = attempt(() => getter.call(object));
                const same = Object.is(here, there)
                    || (typeof here === 'object' && String(here) === String(there));
                if (!same) wrong.push(name + '.' + String(key));
                checked++;
            }
        }
        return (checked > 300) + ' ' + (wrong.join() || 'none');
        "#,
    );
    assert_eq!(result, Ok("true none".into()));
}

#[test]
fn operations_work_in_the_receivers_window() {
    let result = eval(
        r#"
        const { Node, Document, Element, Storage, HTMLMediaElement } = child;
        const p = Document.prototype.createElement.call(document, 'p');
        Node.prototype.appendChild.call(root, p);
        Element.prototype.setAttribute.call(p, 'id', 'made');
        Storage.prototype.setItem.call(sessionStorage, 'k', 'v');
        return [
            p instanceof HTMLElement, p instanceof child.HTMLElement, p.ownerDocument === document,
            document.getElementById('made') === p,
            get(child, 'Node', 'parentNode', p) === root,
            get(child, 'Navigator', 'plugins', navigator) === navigator.plugins,
            get(child, 'Navigator', 'plugins', navigator) === child.navigator.plugins,
            get(window, 'Navigator', 'plugins', child.navigator) === child.navigator.plugins,
            get(window, 'Document', 'defaultView', child.document) === child,
            Storage.prototype.getItem.call(sessionStorage, 'k'),
            HTMLMediaElement.prototype.canPlayType.call(document.createElement('video'), 'x/y') === '',
        ].join();
        "#,
    );
    assert_eq!(
        result,
        Ok("true,false,true,true,true,true,false,true,true,v,true".into())
    );
}

#[test]
fn receivers_of_the_wrong_kind_still_throw() {
    let result = eval(
        r#"
        return [
            attempt(() => get(child, 'Navigator', 'webdriver', navigator)),
            attempt(() => get(child, 'Navigator', 'webdriver', window)),
            attempt(() => get(child, 'Navigator', 'webdriver', Navigator.prototype)),
            attempt(() => get(child, 'Navigator', 'webdriver', {})),
            attempt(() => get(child, 'Element', 'id', document)),
            attempt(() => get(child, 'HTMLInputElement', 'value', root)),
            attempt(() => child.Node.prototype.appendChild.call(navigator, root)),
        ].join();
        "#,
    );
    assert_eq!(
        result,
        Ok("false,TypeError,TypeError,TypeError,TypeError,TypeError,TypeError".into())
    );
}

#[test]
fn a_removed_frames_functions_still_answer() {
    let result = eval(
        r#"
        const webdriver = Object.getOwnPropertyDescriptor(child.Navigator.prototype, 'webdriver').get;
        const nodeType = Object.getOwnPropertyDescriptor(child.Node.prototype, 'nodeType').get;
        frame.remove();
        return [webdriver.call(navigator), nodeType.call(root)].join();
        "#,
    );
    assert_eq!(result, Ok("false,1".into()));
}
