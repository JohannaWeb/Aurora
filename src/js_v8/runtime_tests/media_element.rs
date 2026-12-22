//! What script sees of a media element's state: the order of its events, and
//! what becomes of `play()` promises.

use super::media_direct::{Page, serve};
use crate::identity::Capabilities;
use crate::js_engine::JsRuntime;

/// `v` is the media element and `log` its events; `play(name)` also logs what
/// becomes of the promise.
const SETUP: &str = r#"
    const v = document.querySelector('video'), log = [];
    for (const type of ['loadstart', 'abort', 'emptied', 'loadedmetadata', 'canplaythrough', 'play',
                        'playing', 'pause', 'waiting', 'timeupdate', 'seeking', 'seeked', 'ended', 'error'])
        v.addEventListener(type, () => log.push(type));
    function play(name) {
        v.play().then(() => log.push(name + ':ok'), e => log.push(name + ':' + e.name));
    }
"#;

fn open(origin: &str, html: &str) -> Page {
    let mut page = Page::open(origin, html, Capabilities::all());
    page.runtime.execute(SETUP).unwrap();
    page
}

impl Page {
    /// Run `script`, then until `condition` holds; returns what was logged.
    fn log_of(&mut self, script: &str, condition: &str) -> String {
        self.runtime.execute("log.length = 0").unwrap();
        self.runtime.execute(script).unwrap();
        self.wait_for(condition);
        self.eval("log.join()")
    }
}

#[test]
fn pausing_or_loading_something_else_rejects_play() {
    let (origin, _) = serve();
    let mut page = open(&origin, "<video></video>");
    assert_eq!(
        page.log_of(
            "v.src = 'clip.mp4'; play(1); v.pause(); log.push(v.paused, v.networkState)",
            "log.includes('canplaythrough')"
        ),
        "true,3,play,waiting,timeupdate,pause,1:AbortError,loadstart,loadedmetadata,canplaythrough"
    );
    page.log_of("play(2)", "v.currentTime > 0.2");
    assert_eq!(
        page.log_of(
            "v.src = 'clip.mp4#again'; log.push(v.paused, v.readyState, v.currentTime)",
            "log.includes('canplaythrough')"
        ),
        "true,0,0,abort,emptied,timeupdate,loadstart,loadedmetadata,canplaythrough"
    );
    // The second load discards what the first had queued, such as `abort`.
    assert_eq!(
        page.log_of(
            "v.src = 'one.mp4'; play(3); v.src = 'two.mp4'; play(4)",
            "log.includes('error')"
        ),
        "3:AbortError,emptied,play,waiting,loadstart,error,4:NotSupportedError"
    );
    assert_eq!(
        page.log_of("play(5)", "log.length > 0"),
        "5:NotSupportedError"
    );
}

#[test]
fn load_starts_over_from_a_task() {
    let (origin, _) = serve();
    let mut page = open(&origin, "<video src='clip.mp4' preload='none'></video>");
    page.wait_for("v.networkState === 1");
    assert_eq!(
        page.log_of(
            "v.load(); log.push('loaded')",
            "log.includes('canplaythrough')"
        ),
        "loaded,abort,emptied,loadstart,loadedmetadata,canplaythrough"
    );
}

#[test]
fn playback_pauses_before_it_ends() {
    let (origin, _) = serve();
    let mut page = open(&origin, "<video src='clip.mp4'></video>");
    page.wait_for("v.readyState === 4");
    page.log_of("play(1)", "log.includes('1:ok')");
    page.log_of("v.currentTime = 5.9", "log.includes('ended')");
    assert_eq!(page.eval("log.slice(-3).join()"), "timeupdate,pause,ended");
    // Asking twice does not start twice.
    let log = page.log_of("play(2); play(3)", "log.includes('3:ok')");
    assert_eq!(log.matches("playing").count(), 1, "{log}");
    assert!(log.starts_with("seeking,play,waiting"), "{log}");
}

#[test]
fn only_a_removed_element_pauses() {
    let (origin, _) = serve();
    let html = "<div id='a'><video src='clip.mp4'></video></div><div id='b'></div>";
    let mut page = open(&origin, html);
    page.log_of("play(1)", "log.includes('1:ok')");
    page.log_of(
        "document.getElementById('b').append(v)",
        "v.currentTime > 0.3",
    );
    assert_eq!(page.eval("log.includes('pause')"), "false");
    let removal = "document.getElementById('b').innerHTML = ''; log.push(v.paused)";
    let log = page.log_of(removal, "log.includes('pause')");
    assert!(log.ends_with("false,timeupdate,pause"), "{log}");

    // Never in the document, so never removed from it.
    let detached =
        "globalThis.song = new Audio('long.ogg'); song.play(); log.push(song.networkState);
        const box = document.createElement('p'); box.append(song); song.remove();";
    let log = page.log_of(detached, "song.currentTime > 0.3");
    assert_eq!(
        (log.as_str(), page.eval("song.paused").as_str()),
        ("3", "false")
    );
}

#[test]
fn a_start_position_survives_until_the_metadata_arrives() {
    let (origin, _) = serve();
    let mut page = open(&origin, "<video></video>");
    let log = page.log_of(
        "v.setAttribute('src', 'clip.mp4'); v.currentTime = 3; log.push(v.currentTime, v.seeking)",
        "log.includes('canplaythrough')",
    );
    assert_eq!(
        log,
        "3,false,loadstart,loadedmetadata,seeking,timeupdate,seeked,canplaythrough"
    );
    assert_eq!(page.eval("v.currentTime"), "3");
}

#[test]
fn every_failing_source_gets_its_error_and_a_later_one_still_loads() {
    let (origin, _) = serve();
    let html = "<video><source src='a.mp4'><source src='b.ogv' type='video/ogg; codecs=\"theora\"'>\
        <source></video>";
    let mut page = open(&origin, html);
    let log = page.log_of(
        r#"
        document.querySelectorAll('source').forEach((source, i) =>
            source.addEventListener('error', () => log.push('source' + i)));
        play(1);
        "#,
        "v.networkState === 3 && log.includes('source2')",
    );
    assert_eq!(
        log.replace("play,waiting,", "").replace("loadstart,", ""),
        "source0,source1,source2"
    );
    assert_eq!(page.eval("String(v.error)"), "null");
    let log = page.log_of(
        "const late = document.createElement('source'); late.src = 'clip.mp4'; v.append(late)",
        "log.includes('1:ok')",
    );
    assert_eq!(
        log.replace(",canplaythrough", ""),
        "loadedmetadata,playing,1:ok"
    );
    assert_eq!(page.eval("v.currentSrc"), format!("{origin}/clip.mp4"));
}

#[test]
fn members_check_their_arguments() {
    let (origin, _) = serve();
    let mut page = open(&origin, "<video src='missing.mp4' muted></video>");
    page.wait_for("log.includes('error')");
    assert_eq!(
        page.eval(
            r#"(() => {
                const name = f => { try { f(); return 'none'; } catch (e) { return e.name; } };
                return [
                    v.error instanceof MediaError, v.error === v.error, v.error.code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED,
                    typeof v.error.message, Object.getOwnPropertyNames(v.error).length, name(() => new MediaError()),
                    name(() => { v.volume = 2; }), name(() => { v.volume = NaN; }),
                    name(() => { v.playbackRate = 100; }), name(() => { v.srcObject = {}; }), v.srcObject,
                    v.muted, v.defaultMuted, (v.muted = false, v.defaultMuted), v.textTracks.length,
                    (u => (u.defaultMuted = true, u.muted))(document.createElement('video')),
                ].join();
            })()"#
        ),
        "true,true,true,string,0,TypeError,IndexSizeError,TypeError,NotSupportedError,TypeError,,true,true,true,0,false"
    );
    assert_eq!(
        page.log_of(
            "HTMLMediaElement.prototype.play.call({}).catch(e => log.push(e.name))",
            "log.length > 0"
        ),
        "TypeError"
    );
}
