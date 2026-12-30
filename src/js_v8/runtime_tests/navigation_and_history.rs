use super::blank_dom;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, InputDispatcher, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

#[test]
fn v8_location_and_history_are_native_interfaces() {
    let dom =
        Parser::new("<html><body><a id='frag' href='#sec'>s</a><p id='sec'>x</p></body></html>")
            .parse_document();
    let frag = super::super::selectors::query::find_by_id(&dom, "frag").unwrap();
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

    runtime.dispatch_mouse_down(&frag, 4.0, 4.0, 0, 1);
    runtime.dispatch_mouse_up_and_click(&frag, Some(&frag), 4.0, 4.0, 0, 1);
    assert_eq!(runtime.take_pending_navigation(), None);
    assert_eq!(
        runtime.eval_to_string("location.href").unwrap(),
        "https://example.com/c?r#sec"
    );
    runtime
        .eval_to_string("location.pathname = '/d'; ''")
        .unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/d?r#sec")
    );
    runtime.eval_to_string("location = '/e'; ''").unwrap();
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/e")
    );
}

#[test]
fn v8_session_history_traverses_same_document_entries() {
    let dom = Parser::new(
        "<html><body><a id='frag' href='#sec'>Section</a><div id='sec'>x</div></body></html>",
    )
    .parse_document();
    let frag = super::super::selectors::query::find_by_id(&dom, "frag").unwrap();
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
    runtime.dispatch_mouse_down(&frag, 4.0, 4.0, 0, 1);
    runtime.dispatch_mouse_up_and_click(&frag, Some(&frag), 4.0, 4.0, 0, 1);
    assert_eq!(runtime.take_pending_navigation(), None);
    run(
        &mut runtime,
        "log.push('anchor ' + where() + ' ' + history.length); history.back();",
    );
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
    runtime
        .execute("history.pushState(null, '', '/a2'); history.back();")
        .unwrap();
    assert_eq!(
        runtime.document_url().as_deref(),
        Some("https://example.com/a2")
    );
    // pushState dropped the entry after this document's.
    assert_eq!(
        runtime.session_history_position(),
        Some(("https://example.com/a2".to_string(), 0))
    );

    tick(&mut runtime);
    assert_eq!(
        runtime
            .eval_to_string("location.pathname + ' ' + history.length")
            .unwrap(),
        "/a 4"
    );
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
    let rel_child = super::super::selectors::query::find_by_id(&dom, "rel-child").unwrap();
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

    runtime.dispatch_mouse_down(&rel_child, 4.0, 4.0, 0, 1);
    runtime.dispatch_mouse_up_and_click(&rel_child, Some(&rel_child), 4.0, 4.0, 0, 1);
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
