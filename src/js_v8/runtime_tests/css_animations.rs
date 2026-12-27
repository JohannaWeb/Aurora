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
