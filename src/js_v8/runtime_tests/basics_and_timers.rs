use super::blank_dom;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_executes_javascript_and_reports_exceptions() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string("[1, 2, 3].map(x => x * 2).join('-')"),
        Ok("2-4-6".to_string())
    );

    let err = runtime
        .eval_to_string("throw new TypeError('boom')")
        .unwrap_err();
    assert!(err.contains("boom"), "{err}");

    // State persists across execute calls within the same context.
    runtime.eval_to_string("globalThis.counter = 41").unwrap();
    assert_eq!(
        runtime.eval_to_string("++globalThis.counter"),
        Ok("42".to_string())
    );
}

#[test]
fn v8_supports_basic_globals_and_console() {
    let mut runtime = V8Runtime::new(blank_dom());

    // window and self should be aliases for globalThis
    assert_eq!(
        runtime.eval_to_string("window === globalThis"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("self === globalThis"),
        Ok("true".to_string())
    );

    // console.log should be defined (it prints to stdout, so we just check it doesn't throw)
    assert_eq!(
        runtime.eval_to_string("typeof console.log"),
        Ok("function".to_string())
    );
    runtime
        .execute("console.log('Hello from V8!', {a: 1})")
        .unwrap();
}

#[test]
fn v8_structured_clone_follows_html_structured_serialize() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                const source = { date: new Date(5), map: new Map([[1, 'a']]), set: new Set([2]),
                    re: /x/g, bytes: new Uint8Array([7, 8]), big: 3n, undef: undefined, nested: {} };
                source.self = source;
                source.list = [source.nested, source.nested];
                const c = structuredClone(source);
                const shape = [
                    c !== source, c.self === c, c.date instanceof Date && c.date.getTime(),
                    c.map.get(1), c.set.has(2), String(c.re), c.bytes[1], typeof c.big,
                    'undef' in c, c.list[0] === c.list[1], c.nested !== source.nested,
                ].join('|');
                const errors = [() => {}, Symbol('s'), document.body, { f() {} }].map(value => {
                    try { structuredClone(value); return 'cloned'; }
                    catch (e) { return e instanceof DOMException && e.name; }
                });
                return shape + ' :: ' + errors.join(',') + ' :: ' + structuredClone(4) + structuredClone('s');
            })()"#,
            )
            .unwrap(),
        "true|true|5|a|true|/x/g|8|bigint|true|true|true :: DataCloneError,DataCloneError,DataCloneError,DataCloneError :: 4s"
    );
}

#[test]
fn v8_supports_timers_and_raf() {
    let mut runtime = V8Runtime::new(blank_dom());
    let now = std::time::Instant::now();

    // setTimeout
    runtime.execute("globalThis.timeoutFired = false; setTimeout(() => { globalThis.timeoutFired = true; }, 10)").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("false".to_string())
    );

    // Tick with immediate 'now' shouldn't fire it (delay is 10ms)
    runtime.tick(now);
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("false".to_string())
    );

    // Tick after delay should fire it
    runtime.tick(now + std::time::Duration::from_millis(20));
    assert_eq!(
        runtime.eval_to_string("globalThis.timeoutFired"),
        Ok("true".to_string())
    );

    // requestAnimationFrame
    runtime.execute("globalThis.rafFired = false; requestAnimationFrame((ts) => { globalThis.rafFired = true; globalThis.rafTs = ts; })").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.rafFired"),
        Ok("false".to_string())
    );

    runtime.drain_animation_frame_callbacks(now);
    assert_eq!(
        runtime.eval_to_string("globalThis.rafFired"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("typeof globalThis.rafTs"),
        Ok("number".to_string())
    );
}

#[test]
fn v8_timers_pass_arguments_and_respect_cancellation_during_dispatch() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
        const calls = [], payload = { count: 0 };
        const id = setInterval(function(value, obj) {
            "use strict";
            calls.push([this === window, value, obj === payload].join(':'));
            if (++payload.count === 2) clearTimeout(id);
        }, 0, 42, payload);
        setTimeout((a,b,c) => {
            calls.push([a, b === undefined, c === payload].join(':'));
            clearInterval(later);
            setTimeout(() => calls.push('next'));
        }, 0, "ok", undefined, payload);
        const later = setTimeout(() => calls.push('cancelled'));
    "#,
        )
        .unwrap();
    assert!(runtime.tick(crate::clock::now()));
    assert_eq!(
        runtime.eval_to_string("calls.join(',')").unwrap(),
        "true:42:true,ok:true:true"
    );
    assert!(runtime.tick(crate::clock::now()));
    assert_eq!(
        runtime.eval_to_string("calls.join(',')").unwrap(),
        "true:42:true,ok:true:true,true:42:true,next"
    );
    assert!(runtime.next_deadline().is_none());
}

/// The text is a script, not the body of a function: its variables are global.
#[test]
fn v8_timers_run_script_text() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
        const errors = [];
        window.addEventListener('error', e => errors.push(e.error.name));
        globalThis.ticks = 0;
        const interval = setInterval('ticks++; var made = this === window', 0);
        const broken = setTimeout('(', 0);
        const object = setTimeout({ toString: () => 'ticks += 10' }, 0);
    "#,
        )
        .unwrap();
    let now = crate::clock::now();
    assert!(runtime.tick(now));
    assert!(runtime.tick(now + std::time::Duration::from_millis(50)));
    assert_eq!(
        runtime.eval_to_string(
            "[ticks, made, errors, [interval, broken, object].every(id => id > 0)].join('|')"
        ),
        Ok("12|true|SyntaxError|true".to_string())
    );
}

#[test]
fn v8_animation_frames_are_cancellable_until_invocation() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
        const frames = [];
        requestAnimationFrame(function(ts) {
            "use strict";
            frames.push(this === undefined && typeof ts === 'number');
            cancelAnimationFrame(laterFrame);
            requestAnimationFrame(() => frames.push('next'));
        });
        const laterFrame = requestAnimationFrame(() => frames.push('cancelled'));
    "#,
        )
        .unwrap();
    assert!(runtime.drain_animation_frame_callbacks(crate::clock::now()));
    assert_eq!(runtime.eval_to_string("frames.join(',')").unwrap(), "true");
    assert!(runtime.drain_animation_frame_callbacks(crate::clock::now()));
    assert_eq!(
        runtime.eval_to_string("frames.join(',')").unwrap(),
        "true,next"
    );
    assert!(!runtime.has_animation_frame_callbacks());
}

#[test]
fn v8_timer_operations_follow_web_idl_signatures() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime
            .eval_to_string(
                r#"
            const names = ['setTimeout', 'setInterval', 'clearTimeout', 'clearInterval',
                           'requestAnimationFrame', 'cancelAnimationFrame'];
            names.every((name, i) => {
                const fn = window[name];
                if (fn.name !== name || fn.length !== (i === 2 || i === 3 ? 0 : 1)) return false;
                try { new fn(() => {}); } catch (e) { return e instanceof TypeError; }
            }) && clearTimeout !== clearInterval &&
            [() => setTimeout(), () => setInterval(), () => requestAnimationFrame(0),
             () => cancelAnimationFrame(), () => setTimeout(() => {}, Symbol())].every(call => {
                try { call(); } catch (e) { return e instanceof TypeError; }
            });
        "#
            )
            .unwrap(),
        "true"
    );
    assert!(runtime.next_deadline().is_none());
}

#[test]
fn v8_drains_raf_scheduled_from_timer_then_zero_timer() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(
            r#"
            globalThis.chain = [];
            setTimeout(() => {
                chain.push('timer1');
                try {
                    requestAnimationFrame(() => {
                        chain.push('raf');
                        setTimeout(() => chain.push('timer2'));
                    });
                    chain.push('scheduled');
                } catch (e) {
                    chain.push('error:' + e.message);
                }
            });
            "#,
        )
        .unwrap();

    let now = std::time::Instant::now();
    let mut scheduler = crate::runner::event_loop::FrameScheduler::new(now);
    scheduler.run_turn(
        now + std::time::Duration::from_millis(1),
        &mut runtime,
        false,
        |rt| rt.perform_style_and_layout(),
        |_| false,
    );
    // The frame callback schedules timer2 using the live clock. The first
    // turn can itself take longer than 2 ms on a busy machine.
    let second_turn = crate::clock::now().max(now + std::time::Duration::from_millis(2));
    scheduler.run_turn(
        second_turn,
        &mut runtime,
        false,
        |rt| rt.perform_style_and_layout(),
        |_| false,
    );

    assert_eq!(
        runtime.eval_to_string("chain.join('|')"),
        Ok("timer1|scheduled|raf|timer2".to_string())
    );
}

#[test]
fn zero_delay_timer_chain_runs_within_one_turn() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            globalThis.steps = 0;
            new MutationObserver(() => { globalThis.observed = steps; })
                .observe(document.documentElement, { attributes: true });
            (function step() {
                steps++;
                if (steps === 3) document.documentElement.setAttribute('data-x', '1');
                if (steps < 10) setTimeout(step, 0);
            })();
            "#,
        )
        .unwrap();
    let now = crate::clock::now();
    let mut scheduler = crate::runner::event_loop::FrameScheduler::new(now);
    scheduler.run_turn(now, &mut runtime, false, |_| false, |_| false);
    assert_eq!(
        runtime.eval_to_string("steps + ',' + observed"),
        Ok("10,3".to_string())
    );
}

#[test]
fn v8_supports_event_listeners() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime.execute("globalThis.eventFired = false; window.addEventListener('test', () => { globalThis.eventFired = true; })").unwrap();
    runtime.fire_dom_content_loaded(); // This fires 'DOMContentLoaded' but not 'test'
    assert_eq!(
        runtime.eval_to_string("globalThis.eventFired"),
        Ok("false".to_string())
    );

    runtime
        .execute(
            "window.addEventListener('DOMContentLoaded', () => { globalThis.eventFired = true; })",
        )
        .unwrap();
    runtime.fire_dom_content_loaded();
    assert_eq!(
        runtime.eval_to_string("globalThis.eventFired"),
        Ok("true".to_string())
    );
}

#[test]
fn v8_lifecycle_events_reach_window_once() {
    let mut runtime = V8Runtime::new(blank_dom());

    runtime
        .execute(
            r#"
            globalThis.dclWindowCount = 0;
            globalThis.dclDocumentCount = 0;
            window.addEventListener('DOMContentLoaded', () => { globalThis.dclWindowCount++; });
            document.addEventListener('DOMContentLoaded', () => { globalThis.dclDocumentCount++; });
            "#,
        )
        .unwrap();

    runtime.fire_dom_content_loaded();

    assert_eq!(
        runtime.eval_to_string("globalThis.dclWindowCount + '|' + globalThis.dclDocumentCount"),
        Ok("1|1".to_string())
    );
}

#[test]
fn v8_document_ready_state_follows_lifecycle() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            globalThis.states = [document.readyState];
            document.addEventListener('DOMContentLoaded', () => states.push(document.readyState));
            window.addEventListener('load', () => states.push(document.readyState));
            "#,
        )
        .unwrap();
    runtime.fire_dom_content_loaded();
    runtime.fire_load();
    assert_eq!(
        runtime.eval_to_string("states.join('|')"),
        Ok("loading|interactive|complete".to_string())
    );
}
