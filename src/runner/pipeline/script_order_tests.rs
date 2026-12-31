//! When the scripts of a page's markup run.

use super::BootPump;
use super::scripts::run_scripts;
use super::tests::headless_identity;
use crate::dom::NodePtr;
use crate::html::Parser;
use crate::js_engine::JsRuntime;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// Answers `/name?ms` after that time, with a script that logs its name, or
/// with a 404 for `/missing`.
fn answer(mut stream: TcpStream) -> Option<()> {
    let mut request = String::new();
    let mut lines = BufReader::new(stream.try_clone().ok()?);
    lines.read_line(&mut request).ok()?;
    while lines.read_line(&mut String::new()).ok()? > 2 {}
    let (name, wait) = request.split(' ').nth(1)?.split_once('?')?;
    std::thread::sleep(Duration::from_millis(wait.parse().ok()?));
    let status = if name == "/missing" {
        "404 Not Found"
    } else {
        "200 OK"
    };
    let body = format!("log('{}')", &name[1..]);
    let length = body.len();
    let head = format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close");
    write!(stream, "{head}\r\n\r\n{body}").ok()
}

/// A page with every kind of script, the slowest first.
fn boot(pump: BootPump) -> (NodePtr, Box<dyn JsRuntime>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    let dom = Parser::new(
        r#"<!DOCTYPE html><body><script>
            const log = it => {
                document.body.dataset.log = [document.body.dataset.log ?? '', it].join(' ');
            };
            document.addEventListener('DOMContentLoaded', () => log('ready'));
            addEventListener('load', () => log('load:' + document.readyState));
            log('first');
        </script>
        <script async src="/late?1200"></script>
        <script async src="/missing?0"></script>
        <script defer src="/deferred-1?100"></script>
        <script defer src="/deferred-2?0"></script>
        <script async src="/early?0"></script>
        <script src="/blocking?400"></script>
        <script>log('inline')</script>
        <script async src="/async?0"></script>
        <script src="/last?800"></script></body>"#,
    )
    .parse_document();
    let runtime = run_scripts(&dom, Some(&url), &headless_identity(), None, pump);
    (dom, runtime)
}

fn log(dom: &NodePtr) -> String {
    let body = dom.subtree().find(|node| node.is_tag("body")).unwrap();
    body.attribute("data-log").unwrap_or_default()
}

const IN_TURN: &str = " first early blocking inline async last deferred-1 deferred-2 ready";

#[test]
fn a_slow_async_script_holds_up_the_load_event_only() {
    let (dom, mut runtime) = boot(BootPump::Drain);
    assert_eq!(log(&dom), IN_TURN);
    assert!(runtime.awaits_load() && runtime.has_pending_loads());

    let deadline = Instant::now() + Duration::from_secs(10);
    while runtime.awaits_load() && Instant::now() < deadline {
        runtime.run_tasks(Instant::now(), None);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(log(&dom), format!("{IN_TURN} late load:complete"));
    assert!(!runtime.has_pending_loads());
}

#[test]
fn a_run_without_a_window_waits_for_all_scripts() {
    let (dom, runtime) = boot(BootPump::Settle);
    assert_eq!(log(&dom), format!("{IN_TURN} late load:complete"));
    assert!(!runtime.awaits_load());
}
