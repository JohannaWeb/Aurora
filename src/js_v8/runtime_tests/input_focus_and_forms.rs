use crate::html::Parser;
use crate::js_engine::{InputDispatcher, NavigationHost};
use crate::js_v8::V8Runtime;

#[test]
fn v8_window_clicks_dispatch_the_pointer_and_mouse_sequence() {
    let dom = Parser::new(
        "<html><body><div id='outer'><button id='button'>Press</button></div><p id='host'></p></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::super::selectors::query::find_by_id(&dom, id).unwrap();
    let (button, _host) = (find("button"), find("host"));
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
        .eval_with_internals(
            "__aurora.__aurora_node_id__.call(document.getElementById('host').shadowRoot.firstChild)",
        )
        .unwrap();
    let inner = runtime
        .registry
        .lookup(shadow_child.parse().unwrap())
        .unwrap();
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
            "document:click:host:true:true:1,2",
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
    let find = |id: &str| super::super::selectors::query::find_by_id(&dom, id).unwrap();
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

    let active = |runtime: &mut V8Runtime| {
        runtime
            .eval_to_string("document.activeElement.id || document.activeElement.localName")
            .unwrap()
    };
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
    let find = |id: &str| super::super::selectors::query::find_by_id(&dom, id).unwrap();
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
        key_code: key
            .chars()
            .next()
            .map_or(0, |c| c.to_ascii_uppercase() as u32),
        text: text.map(Into::into),
        ..KeyInput::default()
    };

    let unfocused = runtime.dispatch_key(&press("q", Some("q")));
    assert!(!unfocused.editable_target && !unfocused.default_prevented);
    runtime.dispatch_click(&search, 1.0, 1.0);
    for (key, text) in [("h", Some("h")), ("i", Some("i")), ("x", Some("x"))] {
        runtime.dispatch_key(&press(key, text));
    }
    let backspace = runtime.dispatch_key(&KeyInput {
        key: "Backspace".into(),
        key_code: 8,
        ..KeyInput::default()
    });
    let enter = runtime.dispatch_key(&KeyInput {
        key: "Enter".into(),
        key_code: 13,
        text: Some("\r".into()),
        ..KeyInput::default()
    });
    let release = runtime.dispatch_key(&KeyInput {
        key: "Enter".into(),
        released: true,
        ..KeyInput::default()
    });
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
    let find = |id: &str| super::super::selectors::query::find_by_id(&dom, id).unwrap();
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
            runtime.dispatch_key(&KeyInput {
                key: s.clone(),
                text: Some(s),
                ..KeyInput::default()
            });
        }
        runtime.dispatch_key(&KeyInput {
            key: "Enter".into(),
            key_code: 13,
            text: Some("\r".into()),
            ..KeyInput::default()
        });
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

    runtime
        .eval_to_string("location.assign('/feed/trending'); ''")
        .unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/feed/trending")
    );
    runtime
        .eval_to_string("location.href = '#top'; ''")
        .unwrap();
    assert_eq!(runtime.take_pending_navigation(), None);
    runtime
        .eval_to_string("location.href = 'https://example.org/'; location.reload(); ''")
        .unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://www.youtube.com/#top")
    );

    assert_eq!(
        runtime.eval_to_string("[location.href, seen.join(' ')].join(' | ')"),
        Ok("https://www.youtube.com/#top | search:true:- spa:true:- buttons:true:go".into())
    );
}

#[test]
fn the_page_knows_when_it_has_the_keyboard() {
    use crate::js_engine::JsRuntime;
    let dom = Parser::new("<html><body><input id='field'></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.seen = [];
            const field = document.getElementById('field');
            field.focus();
            for (const type of ['focus', 'focusin', 'blur', 'focusout']) {
                const log = (where) => (e) => seen.push([where, type, e.isTrusted, e.constructor.name].join(':'));
                field.addEventListener(type, log('field'));
                window.addEventListener(type, (e) => { if (e.target === window) log('window')(e); });
            }
            return 'ok';
        })()"#,
        )
        .unwrap();
    let state = "[document.hasFocus(), document.hasFocus.length, document.activeElement.id, \
                 seen.splice(0).join(' ')].join('|')";
    let check = |runtime: &mut V8Runtime, expected: &str| {
        assert_eq!(runtime.eval_to_string(state).unwrap(), expected);
    };
    // No window yet.
    check(&mut runtime, "false|0|field|");
    runtime.set_system_focus(true);
    check(
        &mut runtime,
        "true|0|field|window:focus:true:FocusEvent field:focus:true:FocusEvent \
         field:focusin:true:FocusEvent",
    );
    runtime.set_system_focus(true);
    check(&mut runtime, "true|0|field|");
    runtime.set_system_focus(false);
    check(
        &mut runtime,
        "false|0|field|field:blur:true:FocusEvent field:focusout:true:FocusEvent \
         window:blur:true:FocusEvent",
    );
}

#[test]
fn a_focused_element_that_leaves_the_page_loses_the_focus() {
    let dom = Parser::new(
        "<!doctype html><body><p id=a><input id=b></p><p id=c></p><div id=host></div></body>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    let script = "(() => {
        const [a, b, c, host] = ['a', 'b', 'c', 'host'].map((id) => document.getElementById(id));
        const seen = [];
        const look = () => seen.push(`${document.querySelectorAll(':focus-within').length}`
            + b.matches(':focus') + document.activeElement.localName);
        b.addEventListener('blur', () => seen.push('blur'));
        b.focus(); look();
        c.remove(); look();
        a.remove(); look();
        b.focus(); look();
        document.body.append(a); b.focus(); look();
        document.body.append(b); look();
        host.attachShadow({ mode: 'open' }).append(b); b.focus(); look();
        host.remove(); look();
        return seen.join(' ');
    })()";
    assert_eq!(
        runtime.eval_to_string(script).unwrap(),
        "4trueinput 4trueinput 0falsebody 0falsebody 4trueinput 0falsebody 3trueinput 0falsebody"
    );
}
