use super::*;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};

const PAGE: &str = "https://page.example/index.html";

/// A page that writes what its window hears about errors into `seen`.
fn page() -> V8Runtime {
    let mut rt = V8Runtime::new(blank_dom());
    rt.set_document_url(PAGE);
    rt.execute_script_at(
        "globalThis.seen = [];
         addEventListener('error', e => seen.push([e.message, e.filename.split('/').pop(), e.lineno,
             e.colno, e.error && e.error.name || e.error, e.constructor.name, e.isTrusted, e.cancelable].join()));",
        PAGE,
    )
    .unwrap();
    rt
}

fn seen(rt: &mut V8Runtime) -> String {
    for _ in 0..5 {
        let now = crate::clock::now() + std::time::Duration::from_millis(50);
        rt.tick(now);
        rt.drain_animation_frame_callbacks(now);
        rt.deliver_mutation_records();
    }
    rt.eval_to_string("seen.splice(0).join('|')").unwrap()
}

/// What the window hears when `script`, loaded from `url`, runs.
fn heard(script: &str, url: &str) -> String {
    let mut rt = page();
    let _ = rt.execute_script_at(script, url);
    seen(&mut rt)
}

/// The messages and positions are Chrome's.
#[test]
fn the_window_hears_about_uncaught_exceptions() {
    for (script, expected) in [
        ("throw new TypeError('script')", "TypeError: script,index.html,1,1,TypeError"),
        ("\n  syntax error", "SyntaxError: Unexpected identifier 'error',index.html,2,10,SyntaxError"),
        ("eval('throw new Error(`eval`)')", "Error: eval,index.html,1,1,Error"),
        ("throw 'text'", "text,index.html,1,1,text"),
        ("throw { a: 1 }", "[object Object],index.html,1,1,[object Object]"),
        ("throw new DOMException('dom', 'AbortError')", "AbortError: dom,index.html,1,1,AbortError"),
        ("setTimeout(() => { throw new RangeError('timer') })", "RangeError: timer,index.html,1,20,RangeError"),
        ("requestAnimationFrame(() => { throw new Error('frame') })", "Error: frame,index.html,1,31,Error"),
        ("queueMicrotask(() => { throw new Error('microtask') })", "Error: microtask,index.html,1,24,Error"),
        (
            "new MutationObserver(() => { throw new Error('observer') }).observe(document, { childList: true, subtree: true });
             document.body.append('x')",
            "Error: observer,index.html,1,30,Error",
        ),
        ("reportError(new Error('reported'))", "Error: reported,index.html,1,13,Error"),
        ("reportError('text')", "text,index.html,1,1,text"),
        (
            "customElements.define('x-bad', class extends HTMLElement { constructor() { super(); throw new Error('ctor') } });
             document.body.innerHTML = '<x-bad></x-bad>'",
            "Error: ctor,index.html,1,85,Error",
        ),
    ] {
        assert_eq!(
            heard(script, PAGE),
            format!("Uncaught {expected},ErrorEvent,true,true"),
            "{script}"
        );
    }
}

#[test]
fn a_listeners_exception_is_reported_before_dispatch_returns() {
    assert_eq!(
        heard(
            "document.addEventListener('x', () => { throw new Error('one') });
             document.addEventListener('x', { handleEvent() { throw new Error('two') } });
             document.addEventListener('x', { handleEvent: 1 });
             document.addEventListener('x', () => seen.push('last'));
             document.dispatchEvent(new Event('x'));
             seen = seen.map(entry => entry.split(',')[0]);
             seen.push('dispatched')",
            PAGE
        ),
        "Uncaught Error: one|Uncaught Error: two|last|dispatched"
    );
}

#[test]
fn a_cross_origin_script_does_not_tell_its_errors() {
    let muted = "Script error.,,0,0,,ErrorEvent,true,true";
    let other = "https://other.example/script.js";
    assert_eq!(heard("throw new Error('secret')", other), muted);
    assert_eq!(heard("setTimeout(() => { throw 'secret' })", other), muted);
    assert_eq!(heard("eval('throw new Error(`secret`)')", other), muted);
    // Nor when one of the engine's own functions threw for it.
    assert_eq!(heard("document.querySelector('[[')", other), muted);
}

#[test]
fn the_windows_onerror_takes_the_event_apart() {
    let mut rt = V8Runtime::new(blank_dom());
    rt.set_document_url(PAGE);
    rt.execute_script_at(
        "globalThis.calls = [];
         onerror = (...a) => { calls.push([a.length, a[0], a[2], a[3], a[4]?.name].join()); return true };
         const image = document.createElement('img');
         image.onerror = (...a) => { calls.push([a.length, a[0].type].join()) };
         image.dispatchEvent(new Event('error'));
         dispatchEvent(new Event('error', { cancelable: true }));
         calls.push(dispatchEvent(new ErrorEvent('error', { cancelable: true, message: 'mine' })));",
        PAGE,
    )
    .unwrap();
    let _ = rt.execute_script_at("throw new Error('e')", PAGE);
    assert_eq!(
        rt.eval_to_string("calls.join('|')").unwrap(),
        "1,error|1,[object Event],,,|5,mine,0,0,|false|5,Uncaught Error: e,1,1,Error"
    );
}

#[test]
fn an_exception_in_an_error_listener_is_not_reported_again() {
    let mut rt = page();
    let _ = rt.execute_script_at(
        "let count = 0;
         addEventListener('error', () => { count++; throw new Error('again') });
         reportError(1);",
        PAGE,
    );
    assert_eq!(rt.eval_to_string("count").unwrap(), "1");
    // But the next exception is.
    let _ = rt.execute_script_at("throw 1", PAGE);
    assert_eq!(rt.eval_to_string("count").unwrap(), "2");
}

#[test]
fn queue_microtask_and_report_error_check_their_argument() {
    let mut rt = page();
    for (script, expected) in [
        (
            "queueMicrotask()",
            "TypeError: Failed to execute 'queueMicrotask' on 'Window': 1 argument required, but only 0 present.",
        ),
        (
            "queueMicrotask({})",
            "TypeError: Failed to execute 'queueMicrotask' on 'Window': parameter 1 is not of type 'Function'.",
        ),
        (
            "reportError()",
            "TypeError: Failed to execute 'reportError' on 'Window': 1 argument required, but only 0 present.",
        ),
    ] {
        let script = format!("try {{ {script} }} catch (e) {{ String(e) }}");
        assert_eq!(rt.eval_to_string(&script).unwrap(), expected);
    }
}
