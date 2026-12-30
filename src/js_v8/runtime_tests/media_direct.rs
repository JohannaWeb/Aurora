//! Media elements that play a file by URL, `<source>` or `Blob`.

use crate::html::Parser;
use crate::identity::Capabilities;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MP4: &[u8] = include_bytes!("../../../tests/media/index-at-end.mp4");
const OGG: &[u8] = include_bytes!("../../../tests/media/long-audio.ogg");

/// The `Range` header (or an empty string) of each request, by path.
pub(super) type Requests = Arc<Mutex<Vec<(String, String)>>>;

/// Serves the fixtures with range support; other paths are not found. A path
/// that starts with `/live-` gets a response without a length, which for
/// `/live-radio.ogg` never ends. `/cut.ogg` never gets more than 20 kB sent.
pub(super) fn serve() -> (String, Requests) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("addr"));
    let requests = Requests::default();
    let log = Arc::clone(&requests);
    let playlist = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n{origin}/secret.ts\n#EXT-X-ENDLIST\n"
    );
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let request = lines.next().unwrap_or_default();
            let path = request.split(' ').nth(1).unwrap_or_default().to_string();
            let range = lines
                .take_while(|line| !line.is_empty())
                .find_map(|line| {
                    Some(
                        line.to_ascii_lowercase()
                            .strip_prefix("range: ")?
                            .to_string(),
                    )
                })
                .unwrap_or_default();
            log.lock().unwrap().push((path.clone(), range.clone()));
            let body: &[u8] = match path.as_str() {
                "/clip.mp4" | "/live-clip.mp4" => MP4,
                "/long.ogg" | "/live-long.ogg" | "/cut.ogg" => OGG,
                "/live-radio.ogg" => &OGG[..OGG.len() / 2],
                "/evil.mp4" => playlist.as_bytes(),
                _ => &[],
            };
            if path.starts_with("/live-") {
                let _ = write!(&stream, "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n");
                let _ = (&stream).write_all(body);
                if path == "/live-radio.ogg" {
                    std::mem::forget(stream);
                }
                continue;
            }
            let bounds = range.strip_prefix("bytes=").and_then(|r| r.split_once('-'));
            let (head, body) = match bounds {
                _ if body.is_empty() => ("404 Not Found".to_string(), body),
                Some((first, last)) => {
                    let first: usize = first.parse().unwrap();
                    assert_eq!(
                        last, "",
                        "radio stations make up an answer to a range with an end"
                    );
                    let end = body.len();
                    let total = body.len();
                    let head = format!(
                        "206 Partial Content\r\ncontent-range: bytes {first}-{}/{total}",
                        end - 1
                    );
                    (head, &body[first..end])
                }
                None => ("200 OK".to_string(), body),
            };
            let length = body.len();
            let _ = write!(
                &stream,
                "HTTP/1.1 {head}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
            );
            let sent = if path == "/cut.ogg" { 20_000 } else { length };
            let _ = (&stream).write_all(&body[..sent.min(length)]);
        }
    });
    (origin, requests)
}

pub(super) struct Page {
    pub(super) runtime: V8Runtime,
    now: Instant,
}

impl Page {
    /// Set up a document in the same order as the page pipeline does.
    pub(super) fn open(origin: &str, html: &str, capabilities: Capabilities) -> Self {
        let dom = Parser::new(html).parse_document();
        let mut runtime = V8Runtime::with_capabilities(dom, None, capabilities);
        runtime.set_document_url(&format!("{origin}/page.html"));
        runtime.fire_dom_content_loaded();
        Self {
            runtime,
            now: crate::clock::now(),
        }
    }

    pub(super) fn eval(&mut self, script: &str) -> String {
        self.runtime.eval_to_string(script).unwrap()
    }

    /// Run until `condition` holds, with 20 ms of media time per turn.
    pub(super) fn wait_for(&mut self, condition: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.eval(condition) != "true" {
            if Instant::now() > deadline {
                let state = self.eval(
                    "[v.readyState, v.networkState, v.currentTime, v.error?.message, log].join()",
                );
                panic!("never: {condition}: {state}");
            }
            self.now += Duration::from_millis(20);
            self.runtime.tick(crate::clock::now().max(self.now));
            if self.runtime.has_active_media() {
                self.runtime.advance_media(self.now);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

const LOG_EVENTS: &str = r#"
    const v = document.querySelector('video, audio'), log = [];
    for (const type of ['loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough', 'play', 'playing',
                        'waiting', 'seeking', 'seeked', 'ended', 'error'])
        v.addEventListener(type, () => log.push(type));
"#;

#[test]
fn a_file_with_its_index_at_the_end_plays_seeks_and_ends() {
    let (origin, requests) = serve();
    let html = "<video src='clip.mp4'></video>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.wait_for("v.readyState === 4 && log.includes('canplaythrough')");
    assert_eq!(
        page.eval("log.splice(0).join()"),
        "loadedmetadata,loadeddata,canplay,canplaythrough"
    );
    assert_eq!(
        page.eval("[v.videoWidth, v.videoHeight, v.duration.toFixed(1), v.currentTime, v.paused, v.seekable.end(0).toFixed(1)].join()"),
        "64,48,6.0,0,true,6.0"
    );
    assert_eq!(page.eval("v.currentSrc"), format!("{origin}/clip.mp4"));
    let ranges = requests.lock().unwrap().clone();
    assert!(ranges.iter().all(|(_, range)| range.starts_with("bytes=")));

    page.runtime.execute("v.play()").unwrap();
    page.wait_for("v.currentTime > 0.5");
    page.runtime.execute("v.currentTime = 5").unwrap();
    page.wait_for("log.at(-1) === 'ended'");
    assert_eq!(
        page.eval("log.splice(0).join().replace('canplaythrough,', '')"),
        "play,playing,seeking,waiting,seeked,canplay,playing,ended"
    );
    assert_eq!(
        page.eval("[v.ended, v.paused, v.currentTime === v.duration].join()"),
        "true,true,true"
    );

    page.runtime.execute("v.loop = true; v.play()").unwrap();
    page.wait_for("v.currentTime > 0.2 && v.currentTime < 1");
    page.runtime
        .execute("log.length = 0; v.currentTime = 5.8")
        .unwrap();
    page.wait_for("v.currentTime > 0.2 && v.currentTime < 1");
    assert_eq!(
        page.eval("[log.includes('ended'), v.paused].join()"),
        "false,false"
    );
}

#[test]
fn the_first_source_that_works_is_played() {
    let (origin, requests) = serve();
    let html = "<div id='host'></div>\
        <template><video><source src='/never.mp4'></video></template>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    let markup = format!(
        "<video muted autoplay><source src='{origin}/clip.ogv' type='video/ogg; codecs=\"theora\"'>\
         <source src='missing.mp4'><source src='{origin}/clip.mp4' type='video/mp4'></video>"
    );
    page.runtime
        .execute(&format!(
            "document.getElementById('host').innerHTML = {markup:?};"
        ))
        .unwrap();
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.wait_for("log.includes('playing') && v.currentTime > 0.1");
    assert_eq!(page.eval("v.currentSrc"), format!("{origin}/clip.mp4"));
    assert_eq!(page.eval("log.includes('error')"), "false");
    let requests = requests.lock().unwrap();
    assert_eq!(requests[0].0, "/missing.mp4");
    assert!(requests[1..].iter().all(|(path, _)| path == "/clip.mp4"));
}

#[test]
fn a_blob_plays_and_a_failed_load_reports_an_error() {
    let mut page = Page::open("http://127.0.0.1:1", "<video></video>", Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.runtime
        .execute(&format!(
            "v.src = URL.createObjectURL(new Blob([new Uint8Array({MP4:?})])); v.play();"
        ))
        .unwrap();
    page.wait_for("v.currentTime > 0.1");
    assert_eq!(page.eval("v.currentSrc === v.src"), "true");

    let (origin, requests) = serve();
    // A playlist could make FFmpeg open URLs the page may not.
    for (path, capabilities, fetched) in [
        ("missing.mp4", Capabilities::all(), 1),
        ("evil.mp4", Capabilities::all(), 1),
        ("clip.mp4", Capabilities::sandboxed(), 0),
    ] {
        requests.lock().unwrap().clear();
        let html = format!("<video src='{path}'></video>");
        let mut page = Page::open(&origin, &html, capabilities);
        page.runtime.execute(LOG_EVENTS).unwrap();
        page.runtime
            .execute("let result = ''; v.play().catch(e => { result = e.name; });")
            .unwrap();
        page.wait_for("log.includes('error') && result !== ''");
        assert_eq!(
            page.eval("[v.error.code, v.networkState, v.readyState, result].join()"),
            "4,3,0,NotSupportedError",
            "{path}"
        );
        assert_eq!(requests.lock().unwrap().len(), fetched, "{path}");
    }
}

#[test]
fn loading_waits_for_play_and_stays_near_the_playhead() {
    let (origin, requests) = serve();
    let html = "<audio preload='none' src='long.ogg'></audio>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    for _ in 0..20 {
        page.now += Duration::from_millis(20);
        page.runtime.tick(page.now);
        page.runtime.advance_media(page.now);
    }
    assert_eq!(
        page.eval("[v.networkState, v.readyState, log.length].join()"),
        "1,0,0"
    );
    assert!(requests.lock().unwrap().is_empty());

    page.runtime.execute("v.play()").unwrap();
    page.wait_for("v.currentTime > 0.5");
    page.runtime.execute("v.pause()").unwrap();
    page.wait_for("v.buffered.length === 1 && v.buffered.end(0) > 30");
    let end: f64 = page.eval("v.buffered.end(0)").parse().unwrap();
    assert!(end < 40.0, "buffered up to {end} of 90 s");

    // Media far from the new position is dropped.
    page.runtime
        .execute("v.currentTime = 80; v.play()")
        .unwrap();
    page.wait_for("!v.seeking && v.currentTime > 80.5");
    assert_eq!(
        page.eval("[v.buffered.length, v.buffered.start(0) > 70, v.buffered.end(0) > 89].join()"),
        "1,true,true"
    );
}

/// A radio station sends the response for as long as one listens.
#[test]
fn a_response_that_never_ends_plays() {
    let (origin, requests) = serve();
    let html = "<audio src='live-radio.ogg'></audio>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.wait_for("log.includes('canplaythrough')");
    assert_eq!(
        page.eval("[v.duration, v.seekable.length, v.networkState < 3].join()"),
        "Infinity,0,true"
    );
    page.runtime.execute("v.play()").unwrap();
    page.wait_for("v.currentTime > 0.5");
    // There is no going to where the stream isn't yet.
    page.runtime.execute("v.currentTime = 1e6").unwrap();
    page.wait_for("!v.seeking || v.currentTime < 1000");
    page.runtime.execute("v.currentTime = 0").unwrap();
    page.wait_for("!v.seeking && v.currentTime > 0.5 && v.currentTime < 10");
    assert_eq!(
        page.eval("[v.error, log.includes('ended')].join()"),
        ",false"
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[test]
fn a_response_without_a_length_plays_to_its_end() {
    let (origin, requests) = serve();
    for (path, end) in [("live-clip.mp4", "6.0"), ("live-long.ogg", "90.0")] {
        let html = format!("<video src='{path}'></video>");
        let mut page = Page::open(&origin, &html, Capabilities::all());
        page.runtime.execute(LOG_EVENTS).unwrap();
        page.runtime.execute("v.play()").unwrap();
        page.wait_for("v.currentTime > 0.5");
        page.wait_for("Number.isFinite(v.duration) || (v.currentTime = 1e6, false)");
        page.runtime
            .execute("log.length = 0; v.currentTime = v.duration - 3; v.play()")
            .unwrap();
        page.wait_for("log.at(-1) === 'ended'");
        assert_eq!(page.eval("v.duration.toFixed(1)"), end, "{path}");
    }
    assert_eq!(requests.lock().unwrap().len(), 2);
}

#[test]
fn a_seek_into_the_last_page_of_an_ogg_file_reaches_the_end() {
    let (origin, _) = serve();
    let html = "<audio src='long.ogg'></audio>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.runtime.execute("v.play()").unwrap();
    page.wait_for("v.currentTime > 0.5");
    page.runtime
        .execute("v.currentTime = v.duration - 0.5")
        .unwrap();
    page.wait_for("log.at(-1) === 'ended'");
}

#[test]
fn loading_goes_on_after_a_lost_connection() {
    let (origin, requests) = serve();
    let html = "<audio src='cut.ogg'></audio>";
    let mut page = Page::open(&origin, html, Capabilities::all());
    page.runtime.execute(LOG_EVENTS).unwrap();
    page.runtime.execute("v.play()").unwrap();
    page.wait_for("v.currentTime > 0.5");
    page.runtime.execute("v.currentTime = 80").unwrap();
    page.wait_for("log.at(-1) === 'ended'");
    assert_eq!(
        page.eval("[v.error, v.duration.toFixed(1)].join()"),
        ",90.0"
    );
    let ranges = requests.lock().unwrap().clone();
    assert!(ranges.len() > 2, "{ranges:?}");
}
