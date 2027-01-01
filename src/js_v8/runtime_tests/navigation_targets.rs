use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, InputDispatcher, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;
use crate::js_v8::selectors::query::find_by_id;

/// Every way a page has to go to `target`, and where each leads.
fn ways_to(page: &str, target: &str) -> Vec<Option<String>> {
    let html = format!(
        "<a id='link' href='{target}'>x</a>\
         <form id='form' action='{target}'><button id='send'>x</button></form>"
    );
    let dom = Parser::new(&html).parse_document();
    let clicked = ["link", "send"].map(|id| find_by_id(&dom, id).expect(id));
    let mut runtime = V8Runtime::new(dom);
    runtime.set_document_url(page);
    let mut led = Vec::new();
    for script in [
        format!("location = '{target}'"),
        format!("location.href = '{target}'"),
        format!("location.assign('{target}')"),
        format!("location.replace('{target}')"),
        format!("document.location = '{target}'"),
        format!("window.open('{target}')"),
        "document.getElementById('link').click()".to_string(),
        "document.getElementById('form').submit()".to_string(),
        "document.getElementById('form').requestSubmit()".to_string(),
    ] {
        runtime.execute(&script).expect("script runs");
        runtime.tick(crate::clock::now());
        led.push(runtime.take_pending_navigation());
    }
    for node in clicked {
        runtime.dispatch_mouse_down(&node, 4.0, 4.0, 0, 1);
        runtime.dispatch_mouse_up_and_click(&node, Some(&node), 4.0, 4.0, 0, 1);
        led.push(runtime.take_pending_navigation());
    }
    led
}

#[test]
fn no_page_sends_the_tab_to_a_document_it_made_or_to_a_file() {
    let site = "https://example.com/";
    for (page, target) in [
        (site, "data:text/html,<script>1</script>"),
        (site, "DATA:text/html,x"),
        (site, " data:text/html,x"),
        // URLs are read without their tabs.
        (site, "da\tta:text/html,x"),
        (site, "file:///etc/passwd"),
        (site, "FILE:///etc/passwd"),
        (site, "blob:https://example.com/1"),
        (site, "about:blank"),
        ("data:text/html,x", "file:///etc/passwd"),
        ("data:text/html,x", "data:text/html,y"),
        ("file:///home/me/a.html", "data:text/html,y"),
    ] {
        for (way, led) in ways_to(page, target).into_iter().enumerate() {
            assert_eq!(led, None, "way {way} from {page} to {target}");
        }
    }
}

#[test]
fn pages_go_to_sites_and_files_to_files() {
    for (page, target) in [
        ("https://example.com/", "https://other.example/"),
        ("https://example.com/", "http://other.example/"),
        ("data:text/html,x", "https://other.example/"),
        ("file:///home/me/a.html", "https://other.example/"),
        ("file:///home/me/a.html", "file:///home/me/b.html"),
    ] {
        for (way, led) in ways_to(page, target).into_iter().enumerate() {
            let led = led.expect("a navigation");
            // A form adds its fields, of which it has none.
            let led = led.trim_end_matches('?');
            assert_eq!(led, target, "way {way} from {page}");
        }
    }
}

#[test]
fn a_page_that_the_user_opened_can_be_loaded_again() {
    for page in ["data:text/html,x", "file:///home/me/a.html"] {
        let mut runtime = V8Runtime::new(super::blank_dom());
        runtime.set_document_url(page);
        for script in ["location.reload()", "history.go(0)"] {
            runtime.execute(script).expect("script runs");
            let led = runtime.take_pending_navigation();
            assert_eq!(led.as_deref(), Some(page), "{script}");
        }
    }
}
