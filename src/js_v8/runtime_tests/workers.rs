use std::io::{Read, Write};
use std::time::{Duration, Instant};

use super::blank_dom;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

/// `start(source)` runs a worker and logs what it says.
const HELPERS: &str = "const log = [];
    function blobUrl(source) { return URL.createObjectURL(new Blob([source])); }
    function start(source, options) {
        const worker = new Worker(blobUrl(source), options);
        worker.onmessage = e => log.push(e.data);
        return worker;
    }";

fn page(script: &str) -> V8Runtime {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.execute(HELPERS).unwrap();
    runtime.execute(script).unwrap();
    runtime
}

/// Runs the page's tasks until `done` is true, and returns what it logged.
fn log_when(runtime: &mut V8Runtime, done: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    while runtime.eval_to_string(done).unwrap() != "true" {
        let log = runtime.eval_to_string("log.join(' | ')").unwrap();
        assert!(Instant::now() < deadline, "got only: {log}");
        runtime.tick(crate::clock::now());
        std::thread::sleep(Duration::from_millis(1));
    }
    runtime.eval_to_string("log.join(' | ')").unwrap()
}

fn log(script: &str, count: usize) -> String {
    log_when(&mut page(script), &format!("log.length >= {count}"))
}

#[test]
fn messages_go_both_ways() {
    let log = log(
        "const worker = start(`
             onmessage = e => {
                 const {name, bytes} = e.data;
                 postMessage([name, new Uint8Array(bytes).join(), e.ports.length, e.origin,
                     e.target === self, e instanceof MessageEvent].join());
                 postMessage(bytes, [bytes]);
                 postMessage(String(bytes.byteLength));
             };
             addEventListener('message', () => postMessage('listener'));`);
         const bytes = new Uint8Array([1, 2, 3]).buffer;
         worker.postMessage({name: 'a', bytes}, [bytes]);
         log.push(bytes.byteLength);
         worker.onmessage = e => log.push(
             e.data instanceof ArrayBuffer ? 'buffer ' + e.data.byteLength : e.data);",
        5,
    );
    assert_eq!(log, "0 | listener | a,1,2,3,0,,true,true | buffer 3 | 0");
}

#[test]
fn what_cannot_be_sent_throws() {
    let log = log(
        "const worker = start('onmessage = e => { try { postMessage(self) } catch (e) { postMessage(e.name) } }');
         const names = [() => worker.postMessage(document), () => worker.postMessage(),
             () => worker.postMessage(1, [new MessageChannel().port1]),
             () => Worker.prototype.postMessage.call({}, 1), () => Worker(''),
             () => new Worker(), () => new Worker('https://example.com/a.js')];
         for (const act of names) try { act(); log.push('no'); } catch (e) { log.push(e.name); }
         worker.postMessage(1);",
        8,
    );
    assert_eq!(
        log,
        "DataCloneError | TypeError | DataCloneError | TypeError | TypeError | TypeError \
         | SecurityError | DataCloneError"
    );
}

#[test]
fn the_global_object_is_a_workers() {
    let log = log(
        "start(`
             const window_only = ['window', 'document', 'Node', 'HTMLElement', 'MediaSource', 'alert',
                 'localStorage', 'parent', 'frames', 'history', 'requestAnimationFrame', 'Window', 'Navigator'];
             postMessage(window_only.filter(name => name in self).join());
             postMessage([self === globalThis, String(self), self instanceof DedicatedWorkerGlobalScope,
                 self instanceof WorkerGlobalScope, self instanceof EventTarget, this === self].join());
             postMessage([name, String(location), location.protocol, typeof importScripts, origin].join());
             postMessage([String(navigator), navigator.userAgent.length > 9, navigator.plugins,
                 navigator.serviceWorker, 'vendor' in navigator].join());
             try { new DedicatedWorkerGlobalScope() } catch (e) { postMessage(e.name) }
             postMessage(Object.keys(self).filter(key => key.includes('aurora')).join());
         `, {name: 'player'});",
        6,
    );
    assert_eq!(
        log,
        " | true,[object DedicatedWorkerGlobalScope],true,true,true,true \
         | player,blob:aurora/1,blob:,function,null \
         | [object WorkerNavigator],true,,,false | TypeError | "
    );
}

#[test]
fn a_worker_has_the_platform() {
    let log = log(
        "start(`
             (async () => {
                 const add = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127, 1,
                     127, 3, 2, 1, 0, 7, 7, 1, 3, 97, 100, 100, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11]);
                 postMessage((await WebAssembly.instantiate(add)).instance.exports.add(2, 3));
                 await new Promise(done => setTimeout(done, 5));
                 postMessage(await new Response(new Blob(['text'])).text());
                 const controller = new AbortController();
                 controller.signal.addEventListener('abort', () => postMessage('aborted'));
                 controller.abort();
                 const {port1, port2} = new MessageChannel();
                 port2.onmessage = e => postMessage(e.data);
                 port1.postMessage('port');
                 const id = crypto.getRandomValues(new Uint8Array(4)).length;
                 postMessage([id, performance.now() > 0, new URL('b', 'https://a.example/').href,
                     structuredClone({a: 1}).a, typeof XMLHttpRequest].join());
             })().catch(e => postMessage(e.stack));`);",
        5,
    );
    assert_eq!(
        log,
        "5 | text | aborted | 4,true,https://a.example/b,1,function | port"
    );
}

#[test]
fn the_page_hears_about_uncaught_exceptions() {
    let log = log(
        "window.onerror = (...args) => { log.push('window ' + args.slice(0, 1)); return true; };
         const loud = start('\\n throw new Error(1)');
         loud.onerror = e => log.push([e.type, e.message, e.lineno, e.filename, e.error].join());
         const handled = start('onmessage = () => { throw 2 }');
         handled.onerror = e => { e.preventDefault(); log.push(e.message); };
         const quiet = start(`onerror = text => { postMessage('own ' + text); return true; };
             setTimeout(() => { throw 3 })`);
         quiet.onerror = () => log.push('no');
         const broken = start('1 +');
         broken.onerror = e => { e.preventDefault(); log.push(e.message) };
         const rejected = start(`onunhandledrejection = e => { postMessage('reason ' + e.reason) };
             Promise.reject(4)`);
         // It goes on after an exception.
         handled.postMessage(1);
         handled.postMessage(1);",
        7,
    );
    let mut heard: Vec<_> = log.split(" | ").collect();
    heard.sort_unstable();
    assert_eq!(
        heard,
        [
            "Uncaught 2",
            "Uncaught 2",
            "Uncaught SyntaxError: Unexpected end of input",
            "error,Uncaught Error: 1,2,blob:aurora/1,",
            "own Uncaught 3",
            "reason 4",
            "window Uncaught Error: 1",
        ]
    );
}

#[test]
fn workers_end() {
    let mut runtime = page(
        "const spins = start('postMessage(1); for (;;);');
         spins.onmessage = () => { spins.terminate(); spins.postMessage(1); log.push('stopped'); };
         const closes = start(`close(); postMessage('last'); setTimeout(() => postMessage('no'));
             onmessage = () => postMessage('no')`);
         closes.postMessage(1);",
    );
    let log = log_when(&mut runtime, "log.length >= 2");
    assert!(log.contains("stopped") && log.contains("last"), "{log}");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !runtime.registry.workers.borrow().is_empty() {
        assert!(Instant::now() < deadline, "a worker is still there");
        runtime.tick(crate::clock::now());
    }
    assert_eq!(runtime.eval_to_string("log.length"), Ok("2".into()));
    assert!(!runtime.has_busy_workers());
}

#[test]
fn a_page_can_go_away_while_its_workers_run() {
    for wait in [0, 5, 40] {
        let mut runtime = page(
            "start('for (;;);'); start('setInterval(() => postMessage(1))');
             start(`new Worker(URL.createObjectURL(new Blob(['for (;;);'])))`); start('postMessage(1)');",
        );
        assert!(runtime.has_busy_workers());
        std::thread::sleep(Duration::from_millis(wait));
        runtime.tick(crate::clock::now());
    }
}

#[test]
fn workers_make_workers() {
    let log = log(
        "start(`
             const url = URL.createObjectURL(new Blob(['onmessage = e => postMessage(e.data + 1)']));
             const inner = new Worker(url);
             inner.onmessage = e => { postMessage(e.data); inner.terminate(); };
             inner.postMessage(1);`);",
        1,
    );
    assert_eq!(log, "2");
}

/// Serves scripts: `/worker.js` and `/lib.js`, and says no to the rest.
fn serve() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]).to_lowercase();
            let path = request.split(' ').nth(1).unwrap_or_default();
            let (status, body) = match path {
                "/worker.js" => (
                    "200 OK",
                    "importScripts('lib.js', '/lib.js');
                     try { importScripts('missing.js') } catch (e) { postMessage(e.name) }
                     try { importScripts('throws.js') } catch (e) { postMessage(e.message) }
                     postMessage([count, location.pathname, self.origin === location.origin].join());
                     fetch('data').then(r => r.text()).then(postMessage)",
                ),
                "/lib.js" => ("200 OK", "var count = (self.count || 0) + 1;"),
                "/throws.js" => ("200 OK", "throw new Error('from the script')"),
                "/data" if request.contains("referer: ") => ("200 OK", "with a referrer"),
                _ => ("404 Not Found", ""),
            };
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/javascript\r\n\
                 Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            );
        }
    });
    port
}

#[test]
fn scripts_are_loaded_from_the_worker_s_url() {
    let port = serve();
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/page/index.html"));
    runtime.execute(HELPERS).unwrap();
    runtime
        .execute(
            "const worker = new Worker('../worker.js');
             worker.onmessage = e => log.push(e.data);
             new Worker('/missing.js').onerror = e =>
                 missing = [e.type, e instanceof ErrorEvent, e.message].join();
             var missing;",
        )
        .unwrap();
    let log = log_when(&mut runtime, "log.length >= 4 && missing != null");
    assert_eq!(
        log,
        "NetworkError | from the script | 2,/worker.js,true | with a referrer"
    );
    assert_eq!(runtime.eval_to_string("missing"), Ok("error,false,".into()));
}
