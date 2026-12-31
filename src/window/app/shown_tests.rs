//! What makes the window draw again.

use super::AuroraApp;
use super::render::paint_content_layer;
use super::tests::test_input;
use crate::js_engine::JsRuntime;
use std::time::{Duration, Instant};
use vello::Scene;

const PAGE: &str = "<!DOCTYPE html><title>Old</title><body><p id=text>one</p>\
    <p id=hidden style='display: none'>one</p>";

fn app() -> AuroraApp {
    let mut app = AuroraApp::new(test_input());
    let insets = app.insets();
    app.input_mut()
        .commit_html("https://page.test/", PAGE, insets);
    app.reflow(800, 600);
    draw(&mut app);
    app
}

/// What a frame does, without a graphics card.
fn draw(app: &mut AuroraApp) {
    app.chrome_props();
    paint_content_layer(app, &mut Scene::new(), 800, 600);
}

fn runtime(app: &mut AuroraApp) -> &mut dyn JsRuntime {
    app.input_mut().runtime.as_mut().unwrap().as_mut()
}

/// Runs `script` from a timer. Returns whether that calls for a new frame, and
/// draws it.
fn redraws(app: &mut AuroraApp, script: &str) -> bool {
    let source = format!("setTimeout(() => {{ globalThis.ran = 1; {script} }})");
    runtime(app).execute(&source).unwrap();
    let is_due = app.run_frame_tasks();
    runtime(app).execute("if (!ran) throw 0; ran = 0").unwrap();
    draw(app);
    assert!(!app.run_frame_tasks(), "again after: {script}");
    is_due
}

#[test]
fn only_what_is_to_be_seen_is_drawn() {
    let mut app = app();
    assert!(!redraws(&mut app, ""));
    assert!(!redraws(&mut app, "document.body.offsetWidth"));
    assert!(!redraws(&mut app, "text.style.color = ''"));
    assert!(!redraws(&mut app, "document.createElement('p').id = 'x'"));

    assert!(redraws(&mut app, "text.textContent = 'two'"));
    assert!(redraws(&mut app, "text.style.color = 'red'"));
    assert!(redraws(&mut app, "history.pushState(null, '', '/next')"));
}

#[test]
fn the_bar_follows_the_page_when_it_changes_and_not_every_frame() {
    let mut app = app();
    let now = Instant::now();
    assert_eq!(app.bar_deadline(now), None);
    redraws(&mut app, "");
    assert_eq!(app.bar_deadline(now), None);

    let source = "setTimeout(() => { document.title = 'New' })";
    runtime(&mut app).execute(source).unwrap();
    app.run_frame_tasks();
    let due = app.bar_deadline(now).expect("the title is new");
    assert!(due > now && due <= Instant::now() + Duration::from_millis(500));
    // There is no bar in fullscreen.
    app.fullscreen = true;
    assert_eq!(app.bar_deadline(now), None);
}
