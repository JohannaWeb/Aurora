//! A frame in the page's markup starts after the scripts before it.
use super::V8Runtime;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::runner::scripts::{ScriptSource, extract_scripts};

/// Runs a page's inline scripts the way the pipeline does.
fn load(markup: &str) -> V8Runtime {
    let dom = Parser::new(markup).parse_document();
    let scripts = extract_scripts(&dom);
    let mut runtime = V8Runtime::new(dom);
    for script in scripts {
        let ScriptSource::Inline(source) = script.source else {
            continue;
        };
        runtime.set_current_script(Some(&script.node));
        runtime.execute(&source).unwrap();
        runtime.set_current_script(None);
        runtime.tick(crate::clock::now());
    }
    runtime.fire_dom_content_loaded();
    for _ in 0..4 {
        runtime.tick(crate::clock::now());
    }
    runtime
}

#[test]
fn frames_wait_for_the_scripts_before_them() {
    let mut runtime = load(
        r#"<html><body>
        <iframe></iframe>
        <script>var counts = [window.length], seen = [];</script>
        <iframe srcdoc="<script>parent.seen.push(typeof parent.counts)</script>"></iframe>
        <script>counts.push(window.length); function done() {}</script>
        <iframe srcdoc="<script>parent.seen.push(typeof parent.done)</script>"></iframe>
        </body></html>"#,
    );
    assert_eq!(
        runtime.eval_to_string("[...counts, window.length, ...seen].join('|')"),
        Ok("1|2|3|object|function".into())
    );
}

#[test]
fn frames_exist_when_the_document_is_parsed_and_load_once() {
    let mut runtime = load(
        r#"<html><body>
        <script>
            var loads = 0, windows = null;
            addEventListener('DOMContentLoaded', () => { windows = window.length; });
        </script>
        <iframe srcdoc="<p>one</p>" onload="loads++"></iframe>
        <iframe onload="loads++"></iframe>
        </body></html>"#,
    );
    assert_eq!(
        runtime.eval_to_string("[windows, window.length, loads].join('|')"),
        Ok("2|2|2".into())
    );
}

#[test]
fn a_held_frame_that_script_changes_starts_once() {
    let mut runtime = load(
        r#"<html><body>
        <script>
            var runs = 0;
            document.querySelector('iframe').srcdoc = '<script>parent.runs++<\/script>';
        </script>
        <iframe srcdoc="<script>parent.runs += 100</script>"></iframe>
        </body></html>"#,
    );
    assert_eq!(runtime.eval_to_string("String(runs)"), Ok("1".into()));
}
