//! `HTMLMediaElement` events while separate audio and video source buffers
//! run dry, refill and get replaced.

use super::runtime_with_render_doc;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use std::time::{Duration, Instant};

struct Page {
    runtime: V8Runtime,
    now: Instant,
}

impl Page {
    fn turn(&mut self, by: Duration) {
        self.now += by;
        self.runtime.tick(crate::clock::now().max(self.now));
        self.runtime.advance_media(self.now);
        std::thread::sleep(Duration::from_millis(2));
    }

    /// Run until `condition` holds, with `step` of media time per turn.
    fn wait_for(&mut self, step: Duration, condition: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.runtime.eval_to_string(condition) != Ok("true".into()) {
            assert!(
                Instant::now() < deadline,
                "never: {condition}\n{}",
                self.log()
            );
            self.turn(step);
        }
    }

    fn log(&mut self) -> String {
        self.runtime.eval_to_string("log.splice(0).join()").unwrap()
    }
}

#[test]
fn delayed_audio_and_a_replaced_video_buffer() {
    let video = include_bytes!("../../../tests/media/segmented-video.webm");
    let audio = include_bytes!("../../../tests/media/segmented-audio.webm");
    let dom = Parser::new("<video id='v'></video>").parse_document();
    let mut page = Page {
        runtime: runtime_with_render_doc(dom),
        now: crate::clock::now(),
    };
    page.runtime
        .execute(&format!(
            "const VIDEO = new Uint8Array({video:?}), AUDIO = new Uint8Array({audio:?});"
        ))
        .unwrap();
    page.runtime
        .execute(
            r#"
            // Segment 0 is the init segment, segment n is second n - 1.
            function segments(webm, from, to) {
                const starts = [0];
                for (let i = 0; i < webm.length; i++)
                    if (webm[i] === 0x1f && webm[i + 1] === 0x43 && webm[i + 2] === 0xb6 && webm[i + 3] === 0x75)
                        starts.push(i);
                starts.push(webm.length);
                return webm.subarray(starts[from], starts[to]);
            }
            const v = document.getElementById('v'), log = [], ms = new MediaSource();
            for (const type of ['play', 'loadedmetadata', 'loadeddata', 'canplay', 'playing', 'waiting', 'seeking', 'seeked'])
                v.addEventListener(type, () => log.push(type));
            let videoBuffer, audioBuffer;
            function addVideo() { return ms.addSourceBuffer('video/webm; codecs="vp8"'); }
            ms.addEventListener('sourceopen', () => {
                videoBuffer = addVideo();
                audioBuffer = ms.addSourceBuffer('audio/webm; codecs="opus"');
                videoBuffer.appendBuffer(segments(VIDEO, 0, 5));
            }, { once: true });
            v.src = URL.createObjectURL(ms);
            v.play();
            "#,
        )
        .unwrap();

    let frame = Duration::from_millis(10);
    page.wait_for(frame, "!!videoBuffer && !videoBuffer.updating");
    for _ in 0..20 {
        page.turn(frame);
    }
    assert_eq!(
        page.log(),
        "play,waiting",
        "no metadata without the audio init segment"
    );
    assert_eq!(page.runtime.eval_to_string("v.currentTime"), Ok("0".into()));

    let append_audio = "audioBuffer.appendBuffer(segments(AUDIO, 0, 3))";
    page.runtime.execute(append_audio).unwrap();
    page.wait_for(frame, "log.includes('playing')");
    assert_eq!(page.log(), "loadedmetadata,loadeddata,canplay,playing");

    // Script sees every step of the clock, not only those with a `timeupdate`.
    page.runtime
        .execute("const times = new Set([v.currentTime]);")
        .unwrap();
    for _ in 0..10 {
        page.turn(frame);
        page.runtime.execute("times.add(v.currentTime)").unwrap();
    }
    assert_eq!(page.runtime.eval_to_string("times.size"), Ok("11".into()));

    // Audio stops just before 2 while video runs to 4.
    page.wait_for(frame, "v.currentTime > 1.9 && log.at(-1) === 'waiting'");
    page.log();
    assert_eq!(
        page.runtime
            .eval_to_string("[v.readyState, v.buffered.end(0).toFixed(1), v.paused].join()"),
        Ok("2,2.0,false".into())
    );
    let refill = "audioBuffer.appendBuffer(segments(AUDIO, 3, 8))";
    page.runtime.execute(refill).unwrap();
    page.wait_for(frame, "log.includes('playing')");
    assert_eq!(page.log(), "canplay,playing");

    // Swap in a video buffer that starts at 4, and go there. Playback waits
    // from the moment there is a video track without media.
    page.runtime
        .execute(
            r#"
            const shown = [];
            ms.removeSourceBuffer(videoBuffer);
            videoBuffer = addVideo();
            v.requestVideoFrameCallback((now, metadata) => shown.push(metadata.mediaTime));
            videoBuffer.appendBuffer(segments(VIDEO, 0, 1));
            videoBuffer.addEventListener('updateend', () => {
                videoBuffer.appendBuffer(segments(VIDEO, 5, 7));
                v.currentTime = 4;
            }, { once: true });
            "#,
        )
        .unwrap();
    page.wait_for(frame, "log.includes('playing')");
    let log = page.log();
    assert!(
        log.ends_with("waiting,seeking,seeked,canplay,playing"),
        "{log}"
    );
    assert_eq!(page.runtime.eval_to_string("shown.join()"), Ok("4".into()));
}
