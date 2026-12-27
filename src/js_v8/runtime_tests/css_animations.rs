use super::runtime_with_render_doc;
use crate::html::Parser;
use crate::js_v8::V8Runtime;
use crate::runner::event_loop::FrameScheduler;
use std::time::{Duration, Instant};

const PAGE: &str = "<style>
    @keyframes grow { from { width: 0px } to { width: 100px } }
    div { width: 100px; height: 10px; }
    #moving { transition: width 100ms linear; }
    #moving.wide { width: 200px; }
    #growing { animation: grow 100ms linear forwards; }
</style><div id=moving></div><div id=growing></div>";

fn width(runtime: &mut V8Runtime, id: &str) -> f64 {
    let script = format!("document.getElementById('{id}').getBoundingClientRect().width");
    runtime.eval_to_string(&script).unwrap().parse().unwrap()
}

fn frame(scheduler: &mut FrameScheduler, runtime: &mut V8Runtime, at: Instant) {
    use crate::js_engine::EventLoopScheduler;
    scheduler.run_turn(
        at,
        runtime,
        false,
        |runtime: &mut dyn EventLoopScheduler| runtime.perform_style_and_layout(),
        |_| false,
    );
}

#[test]
fn css_animations_and_transitions_follow_the_frames() {
    use crate::js_engine::EventLoopScheduler;
    let start = crate::clock::now();
    let mut runtime = runtime_with_render_doc(Parser::new(PAGE).parse_document());
    let mut scheduler = FrameScheduler::new(start);
    // Long after the page was built: a transition starts with the frame, not then.
    let begin = start + Duration::from_secs(5);
    frame(&mut scheduler, &mut runtime, begin);
    assert_eq!(width(&mut runtime, "moving"), 100.0);
    assert_eq!(width(&mut runtime, "growing"), 100.0);
    assert!(!runtime.is_animating());

    runtime
        .eval_to_string("document.getElementById('moving').className = 'wide'")
        .unwrap();
    assert_eq!(width(&mut runtime, "moving"), 100.0);
    assert!(runtime.is_animating());
    assert!(
        scheduler
            .next_deadline(begin, &runtime, Duration::ZERO)
            .is_some()
    );

    frame(
        &mut scheduler,
        &mut runtime,
        begin + Duration::from_millis(50),
    );
    let halfway = width(&mut runtime, "moving");
    assert!((149.0..151.0).contains(&halfway), "{halfway}");

    frame(
        &mut scheduler,
        &mut runtime,
        begin + Duration::from_millis(101),
    );
    assert_eq!(width(&mut runtime, "moving"), 200.0);
    assert!(!runtime.is_animating());
}

const LOG: &str = "globalThis.seen = [];
    for (const kind of ['run', 'start', 'end', 'cancel'])
        document.addEventListener('transition' + kind, log);
    for (const kind of ['start', 'iteration', 'end', 'cancel'])
        document.addEventListener('animation' + kind, log);
    function log(event) {
        const { constructor, type, target, propertyName, animationName, elapsedTime } = event;
        const name = propertyName || animationName;
        const about = [type, target.id + event.pseudoElement, name, +elapsedTime.toFixed(3)];
        if (constructor.name.toLowerCase() !== type.replace(/(ion).*/, '$1event')) about.push(constructor.name);
        if (!event.isTrusted || !event.bubbles || event.cancelable) about.push('wrong flags');
        seen.push(about.join(' '));
    }";

const TAKE: &str = "seen.splice(0).join(', ')";

#[test]
fn css_animations_and_transitions_fire_events() {
    let page = "<style>
        @keyframes blink { to { opacity: 0 } }
        #a { transition: width 100ms linear, --size 1s; width: 10px; }
        #a.wide { width: 20px; }
        #a::before { content: 'x'; }
        #a.blinking::before { animation: blink 40ms 2; }
    </style><div id=a></div>";
    let start = crate::clock::now();
    let mut runtime = runtime_with_render_doc(Parser::new(page).parse_document());
    let mut scheduler = FrameScheduler::new(start);
    let mut frame = |runtime: &mut V8Runtime, ms: u64, script: &str| {
        super::css_animations::frame(&mut scheduler, runtime, start + Duration::from_millis(ms));
        let seen = runtime.eval_to_string(TAKE).unwrap();
        runtime.eval_to_string(script).unwrap();
        seen
    };
    runtime.eval_to_string(LOG).unwrap();
    let (wide, narrow) = ("a.className = 'wide'", "a.className = ''");

    assert_eq!(frame(&mut runtime, 1000, wide), "");
    assert_eq!(frame(&mut runtime, 1020, ""), "");
    assert_eq!(
        frame(&mut runtime, 1040, ""),
        "transitionrun a width 0, transitionstart a width 0"
    );
    assert_eq!(frame(&mut runtime, 1060, narrow), "");
    assert_eq!(frame(&mut runtime, 1080, ""), "");
    assert_eq!(
        frame(&mut runtime, 1100, ""),
        "transitioncancel a width 0.06, transitionrun a width 0, transitionstart a width 0"
    );
    assert_eq!(
        frame(&mut runtime, 1300, "a.className = 'blinking'"),
        "transitionend a width 0.06"
    );
    frame(&mut runtime, 1320, "");
    assert_eq!(
        frame(&mut runtime, 1340, ""),
        "animationstart a::before blink 0"
    );
    assert_eq!(
        frame(&mut runtime, 1370, ""),
        "animationiteration a::before blink 0.04"
    );
    assert_eq!(
        frame(&mut runtime, 1410, ""),
        "animationend a::before blink 0.08"
    );
}
