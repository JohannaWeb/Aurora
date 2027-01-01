//! Pages and workers without a web origin of their own are strangers to every
//! site: <https://html.spec.whatwg.org/multipage/browsers.html#concept-origin-opaque>.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::fetch::profile::ProfileContext;
use crate::html::Parser;
use crate::identity::Capabilities;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

/// What `read(url)` says of an answer, with `fetch()` and both kinds of
/// `XMLHttpRequest`; `done` is called with all of it.
const READ: &str = "
    const byFetch = (url, init) => fetch(url, init).then(
        async r => [r.type, r.headers.get('x-secret'), await r.text()].join(), e => e.name);
    const byXhr = (url, isAsync) => new Promise(done => {
        const xhr = new XMLHttpRequest();
        xhr.open('GET', url, isAsync);
        xhr.withCredentials = true;
        xhr.onload = () => done(xhr.responseText + xhr.getResponseHeader('x-secret'));
        xhr.onerror = () => done('error');
        try { xhr.send(); } catch (e) { done(e.name); }
    });
    const read = async (site, done) => done([
        await byFetch(site + '/closed', { credentials: 'include' }),
        await byFetch(site + '/closed'),
        await byFetch(site + '/closed', { mode: 'same-origin' }),
        await byFetch(site + '/closed', { mode: 'no-cors' }),
        await byXhr(site + '/closed', true),
        await byXhr(site + '/closed', false),
        await byFetch(site + '/open'),
        await byFetch(site + '/open', { credentials: 'include' }),
        await byFetch(site + '/for-null', { credentials: 'include' }),
    ].join(' | '));";

/// Only what the site opened to everyone, or to pages without an origin.
const STRANGER: &str = "TypeError | TypeError | TypeError | opaque,, | error | error \
     | cors,,secret | TypeError | cors,,secret";

/// A site with a secret, and the `Origin` of each request it got.
fn site() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    let origins = Arc::new(Mutex::new(Vec::new()));
    let seen = origins.clone();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            let origin = lines
                .take_while(|line| !line.is_empty())
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("origin: ")?
                        .to_string()
                        .into()
                })
                .unwrap_or_else(|| "none".to_string());
            seen.lock().expect("log").push(origin);
            let cors = match first.split(' ').nth(1) {
                Some("/open") => "Access-Control-Allow-Origin: *\r\n",
                Some("/for-null") => {
                    "Access-Control-Allow-Origin: null\r\n\
                     Access-Control-Allow-Credentials: true\r\n"
                }
                _ => "",
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\n{cors}X-Secret: header\r\nCache-Control: no-store\r\n\
                 Connection: close\r\nContent-Length: 6\r\n\r\nsecret"
            );
        }
    });
    (address, origins)
}

/// What the page at `url` logs in the end, if it runs `script`.
fn logged(url: &str, script: &str) -> String {
    let dom = Parser::new("<body></body>").parse_document();
    let profile = ProfileContext::ephemeral();
    let mut page = V8Runtime::with_profile(dom, None, Capabilities::all(), profile);
    page.set_document_url(url);
    page.execute("let result = '';").expect("script runs");
    page.execute(READ).expect("script runs");
    page.execute(script).expect("script runs");
    let deadline = Instant::now() + Duration::from_secs(20);
    while page.eval_to_string("result").as_deref() == Ok("") {
        assert!(Instant::now() < deadline, "{url} never finished");
        page.tick(crate::clock::now());
        thread::sleep(Duration::from_millis(1));
    }
    page.eval_to_string("result").expect("result")
}

#[test]
fn pages_without_an_origin_cannot_read_a_site() {
    let (site, origins) = site();
    let read = format!("read('{site}', all => {{ result = all; }});");
    for page in [
        "data:text/html,<p>",
        "file:///home/someone/page.html",
        "about:blank",
    ] {
        assert_eq!(logged(page, &read), STRANGER, "{page}");
    }
    let origins = origins.lock().expect("log");
    assert!(origins.contains(&"null".to_string()));
    // A `no-cors` GET doesn't say who asks.
    let is_silent = |origin: &String| origin == "null" || origin == "none";
    assert!(origins.iter().all(is_silent), "{origins:?}");
}

#[test]
fn a_worker_made_of_a_data_url_is_a_stranger_to_its_page() {
    let (site, _) = site();
    let script = format!(
        "const source = `{}; read('{site}', postMessage);`;
         const worker = new Worker('data:text/javascript,' + encodeURIComponent(source));
         worker.onmessage = e => {{ result = e.data; }};
         worker.onerror = e => {{ result = 'failed: ' + e.message; }};",
        READ
    );
    assert_eq!(logged(&format!("{site}/page"), &script), STRANGER);
}
