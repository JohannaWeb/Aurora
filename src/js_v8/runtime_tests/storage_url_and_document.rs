use super::blank_dom;
use crate::html::Parser;
use crate::identity::Capabilities;
use crate::js_engine::{EngineKind, JsRuntime, NavigationHost, create_runtime};
use crate::js_v8::V8Runtime;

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
        Ok(
            "true|true|true|[object Storage]|alpha,beta|true|2|alpha|true|1|true|function"
                .to_string()
        )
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
        rt_b.eval_to_string(
            "[localStorage.getItem('alpha') === null, localStorage.length].join('|')"
        ),
        Ok("true|0".to_string())
    );

    rt_a2.execute("localStorage.clear();").unwrap();
    assert_eq!(
        rt_a1.eval_to_string("localStorage.length"),
        Ok("0".to_string())
    );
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

    // The screen is a 1920x1080 display, not the window.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                let constructs = 'no';
                try { new Screen(); } catch (e) { constructs = e.name; }
                const o = screen.orientation;
                return [
                    screen instanceof Screen, screen === window.screen,
                    Object.prototype.toString.call(screen),
                    screen.width, screen.height, screen.availWidth, screen.availHeight,
                    screen.availLeft, screen.availTop, screen.colorDepth, screen.pixelDepth,
                    screen.isExtended, Object.keys(screen).length, constructs,
                    o === screen.orientation, o instanceof ScreenOrientation, o.type, o.angle,
                ].join('|');
            })()"#
        ),
        Ok("true|true|[object Screen]|1920|1080|1920|1080|0|0|24|24|false|0|TypeError|true|true|landscape-primary|0".to_string())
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
fn replay_date_pinning_shifts_the_clock_and_keeps_native_dates() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .eval_with_internals(&super::super::determinism::pin_date_script(
            1_794_595_964_000.0,
        ))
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
        Ok(
            "true|true|true|true|string|1970-01-01T00:00:00.000Z|1|1|1577923200000|1577923200000"
                .to_string()
        )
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
