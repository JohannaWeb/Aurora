//! Long queues of due timers leave room for a frame.

use std::time::{Duration, Instant};

use super::{V8Runtime, blank_dom};
use crate::js_engine::{EventLoopScheduler, JsRuntime};

#[test]
fn timers_past_the_budget_wait_and_keep_their_order() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            const ran = [];
            const busy = ms => { const from = Date.now(); while (Date.now() - from < ms); };
            const child = document.body.appendChild(document.createElement('iframe'));
            child.contentWindow.setTimeout(() => ran.push('child'));
            for (let i = 0; i < 4; i++) setTimeout(() => { busy(20); ran.push(i); });
            setTimeout(() => clearTimeout(cancelled));
            const cancelled = setTimeout(() => ran.push('cancelled'));
            "#,
        )
        .unwrap();
    let mut turn = || {
        let now = Instant::now();
        let active = runtime.run_tasks(now, Some(now + Duration::from_millis(10)));
        (active, runtime.eval_to_string("ran.join()").unwrap())
    };
    // The first is over the budget by itself. The other window gets its turn.
    assert_eq!(turn(), (true, "0,child".into()));
    assert_eq!(turn(), (true, "0,child,1".into()));
    assert_eq!(turn(), (true, "0,child,1,2".into()));
    turn();
    assert_eq!(turn().1, "0,child,1,2,3");
    assert!(runtime.next_deadline().is_none());
}
