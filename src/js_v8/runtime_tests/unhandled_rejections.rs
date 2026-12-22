use super::*;
use crate::js_engine::{EventLoopScheduler, JsRuntime};

/// Runs `script` and the tasks after it, and returns its `seen` array.
fn seen(script: &str) -> String {
    let mut rt = V8Runtime::new(blank_dom());
    rt.execute(
        "globalThis.seen = [];
         for (const type of ['unhandledrejection', 'rejectionhandled'])
             addEventListener(type, e => seen.push([type, e.reason, e.isTrusted, e.cancelable,
                 e.promise === globalThis.p, e.constructor.name].join()));",
    )
    .unwrap();
    rt.execute(script).unwrap();
    for _ in 0..10 {
        rt.tick(crate::clock::now() + std::time::Duration::from_millis(50));
    }
    rt.eval_to_string("seen.join('|')").unwrap()
}

#[test]
fn the_window_hears_about_unhandled_rejections() {
    let reported = "unhandledrejection,why,true,true,true,PromiseRejectionEvent";
    assert_eq!(seen("globalThis.p = Promise.reject('why');"), reported);
    // A handler in the same task, or in its microtasks, is soon enough.
    assert_eq!(seen("Promise.reject(1).catch(() => {});"), "");
    assert_eq!(
        seen("{ const p = Promise.reject(1); Promise.resolve().then(() => p.catch(() => {})); }"),
        ""
    );
    // One that comes later is announced too.
    assert_eq!(
        seen(
            "globalThis.p = Promise.reject('why');
             addEventListener('unhandledrejection', () => setTimeout(() => p.catch(() => {})));"
        ),
        format!("{reported}|rejectionhandled,why,true,false,true,PromiseRejectionEvent")
    );
    assert_eq!(
        seen(
            "onunhandledrejection = e => seen.push('handler ' + e.reason);
             (async () => { throw 'async' })();"
        ),
        "unhandledrejection,async,true,true,false,PromiseRejectionEvent|handler async"
    );
}

#[test]
fn a_streams_closed_promise_is_not_an_unhandled_rejection() {
    assert_eq!(
        seen(
            "const reader = new ReadableStream({ start(c) { c.error('broken'); } }).getReader();
             reader.read().catch(e => seen.push('read ' + e));"
        ),
        "read broken"
    );
}
