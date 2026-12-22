use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_media_playback_clock_seeking_and_ended_events() {
    let dom = Parser::new("<html><body><video id='v'></video></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    // Two 1 fps VP8 frames. EOS derives duration from buffered media.
    let bytes = include_bytes!("../../../tests/media/two-frames.webm");
    runtime
        .execute(&format!("var clip = new Uint8Array({bytes:?})"))
        .unwrap();

    runtime
        .execute(
            r#"
            globalThis.__events = [];
            var v = document.getElementById('v');
            ['play', 'pause', 'seeking', 'seeked', 'timeupdate', 'ratechange', 'ended'].forEach(function(t) {
                v.addEventListener(t, function() { __events.push(t); });
            });
            var ms = new MediaSource();
            ms.addEventListener('sourceopen', function() {
                var sb = ms.addSourceBuffer('video/webm; codecs="vp8"');
                sb.addEventListener('updateend', function() {
                    ms.endOfStream();
                    v.playbackRate = 2.0;
                    v.play();
                });
                sb.appendBuffer(clip);
            });
            v.src = URL.createObjectURL(ms);
            "#,
        )
        .unwrap();

    for _ in 0..6 {
        runtime.tick(std::time::Instant::now());
    }
    let t0 = std::time::Instant::now();
    assert!(runtime.has_active_media());

    // Advance clock 250ms at 2x speed -> +0.5s (clamped per-tick step 0.25s * 2.0 = 0.5s).
    let _ = runtime.advance_media(t0 + std::time::Duration::from_millis(250));
    let t_after = runtime
        .eval_to_string("document.getElementById('v').currentTime.toFixed(2)")
        .unwrap();
    assert!(
        t_after.parse::<f64>().unwrap() >= 0.45,
        "expected currentTime to advance, got {t_after}"
    );

    // Seek near the end and let playback finish.
    runtime
        .execute("document.getElementById('v').currentTime = 1.9;")
        .unwrap();
    runtime.tick(t0 + std::time::Duration::from_millis(260));
    let _ = runtime.advance_media(t0 + std::time::Duration::from_millis(450));
    assert_eq!(
        runtime.eval_to_string(
            "var v = document.getElementById('v'); [v.ended, v.paused, v.currentTime].join('|')"
        ),
        Ok("true|true|2".into())
    );
    // Real segments can finish decoding after the playback clock reaches EOS.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while runtime.has_active_media() && std::time::Instant::now() < deadline {
        runtime.advance_media(t0 + std::time::Duration::from_millis(450));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!runtime.has_active_media());
    #[cfg(feature = "media-ffmpeg")]
    assert_eq!(
        runtime
            .eval_to_string("[v.videoWidth, v.videoHeight].join('x')")
            .unwrap(),
        "16x16"
    );
    let evs = runtime.eval_to_string("__events.join(',')").unwrap();
    for expected in [
        "ratechange",
        "play",
        "seeking",
        "seeked",
        "timeupdate",
        "ended",
    ] {
        assert!(
            evs.contains(expected),
            "missing {expected} in events: {evs}"
        );
    }
}

#[test]
fn v8_fullscreen_api_lifecycle_and_window_sync() {
    let dom = Parser::new(
        "<html><body><div id='player' style='color: red;'><video id='v'></video></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            globalThis.__fsLog = [];
            document.addEventListener('fullscreenchange', function() {
                __fsLog.push('change:' + (document.fullscreenElement ? document.fullscreenElement.id : 'null'));
            });
            var player = document.getElementById('player');
            __fsLog.push('enabled:' + document.fullscreenEnabled);
            __fsLog.push('initial:' + document.fullscreenElement);
            var detached = document.createElement('div');
            detached.requestFullscreen().catch(function(e) {
                __fsLog.push('detachedErr:' + e.name);
            });
            player.requestFullscreen().then(function() {
                __fsLog.push('entered:' + (document.fullscreenElement === player) + ':' + (document.webkitFullscreenElement === player) + ':' + player.getAttribute('data-aurora-fullscreen'));
            });
            "#,
        )
        .unwrap();

    // Rust window should see the pending enter-fullscreen request.
    assert_eq!(runtime.take_fullscreen_request(), Some(true));
    assert_eq!(runtime.take_fullscreen_request(), None);

    // Exiting from the window (e.g. Escape / F11) clears fullscreenElement,
    // restores the original inline style, and fires fullscreenchange.
    runtime.exit_fullscreen();
    assert_eq!(runtime.take_fullscreen_request(), None);
    assert_eq!(
        runtime.eval_to_string(
            "[String(document.fullscreenElement), document.fullscreen, document.getElementById('player').getAttribute('style'), String(document.getElementById('player').getAttribute('data-aurora-fullscreen'))].join('|')"
        ),
        Ok("null|false|color: red;|null".into())
    );
    let log = runtime.eval_to_string("__fsLog.join('|')").unwrap();
    for part in [
        "enabled:true",
        "initial:null",
        "detachedErr:TypeError",
        "change:player",
        "entered:true:true:1",
        "change:null",
    ] {
        assert!(
            log.contains(part),
            "missing {part} in fullscreen log: {log}"
        );
    }
}

#[test]
fn v8_media_session_and_player_shortcuts() {
    let dom = Parser::new(
        "<html><body><div class='html5-video-player'><video id='v'></video></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            globalThis.__msLog = [];
            var v = document.getElementById('v');
            v.currentTime = 30;
            v.volume = 0.5;
            navigator.mediaSession.metadata = new MediaMetadata({
                title: 'Stone In Focus',
                artist: 'Aphex Twin',
                artwork: [{ src: 'cover.jpg', sizes: '512x512', type: 'image/jpeg' }]
            });
            navigator.mediaSession.playbackState = 'playing';
            navigator.mediaSession.playbackState = 'invalid-ignored';
            navigator.mediaSession.setPositionState({ duration: 120, playbackRate: 1, position: 30 });
            navigator.mediaSession.setActionHandler('nexttrack', function(d) {
                __msLog.push('session:' + d.action);
            });
            var badAction = '';
            try { navigator.mediaSession.setActionHandler('bogus', function() {}); } catch (e) { badAction = e.name; }
            var badPos = '';
            try { navigator.mediaSession.setPositionState({ duration: 10, position: 20 }); } catch (e) { badPos = e.name; }
            __msLog.push('meta:' + navigator.mediaSession.metadata.title + ':' + navigator.mediaSession.playbackState + ':' + badAction + ':' + badPos);
            "#,
        )
        .unwrap();

    // Hardware nexttrack goes to the Media Session action handler.
    assert!(runtime.trigger_media_action("nexttrack"));
    // Unregistered actions fall back directly to the active <video> element.
    assert!(runtime.trigger_media_action("playpause"));
    assert!(runtime.trigger_media_action("mute"));
    assert!(runtime.trigger_media_action("seekforward10"));
    assert!(runtime.trigger_media_action("seekbackward"));
    assert!(runtime.trigger_media_action("volumeup"));
    assert!(runtime.trigger_media_action("fullscreen"));
    assert_eq!(runtime.take_fullscreen_request(), Some(true));

    assert_eq!(
        runtime.eval_to_string(
            "var v = document.getElementById('v'); [v.paused, v.muted, v.currentTime, v.volume, document.fullscreenElement.className].join('|')"
        ),
        Ok("false|false|35|0.55|html5-video-player".into())
    );
    let log = runtime.eval_to_string("__msLog.join('|')").unwrap();
    assert!(
        log.contains("meta:Stone In Focus:playing:TypeError:TypeError"),
        "log={log}"
    );
    assert!(log.contains("session:nexttrack"), "log={log}");
}

#[test]
fn media_members_live_on_the_prototypes() {
    let dom = Parser::new("<html><body><video id='v'></video><audio id='a'></audio></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const v = document.getElementById('v');
                const a = document.getElementById('a');
                const proto = HTMLMediaElement.prototype;
                const mediaOwn = el => Object.getOwnPropertyNames(el).filter(n => n in proto).length;
                const desc = Object.getOwnPropertyDescriptor(proto, 'currentTime');
                v.currentTime = 4;
                let illegal = '';
                try { desc.get.call({}); } catch (e) { illegal = e.name; }
                return [mediaOwn(v), mediaOwn(a),
                    typeof desc.get, typeof desc.set, v.currentTime, 'videoWidth' in a,
                    HTMLMediaElement.HAVE_ENOUGH_DATA, v.NETWORK_NO_SOURCE, proto.play.name,
                    illegal].join('|');
            })()"#
        ),
        Ok("0|0|function|function|4|false|4|3|play|TypeError".to_string())
    );
}

#[cfg(feature = "media-ffmpeg")]
#[test]
fn video_frame_callbacks_run_once_per_submitted_frame_and_can_cancel() {
    use std::time::{Duration, Instant};

    let dom = Parser::new("<video id='v'></video>").parse_document();
    let mut runtime = super::runtime_with_render_doc(dom);
    let bytes = include_bytes!("../../../tests/media/two-frames.webm");
    runtime
        .execute(&format!("const clip = new Uint8Array({bytes:?})"))
        .unwrap();
    runtime
        .execute(
            r#"
            const video = document.getElementById('v');
            const frames = [];
            const media = new MediaSource();
            media.addEventListener('sourceopen', () => {
                const buffer = media.addSourceBuffer('video/webm; codecs="vp8"');
                buffer.addEventListener('updateend', () => media.endOfStream());
                buffer.appendBuffer(clip);
            }, { once: true });
            video.src = URL.createObjectURL(media);
            let cancelled = 0;
            let pending;
            function capture(time, metadata) {
                frames.push([metadata.presentedFrames, metadata.mediaTime,
                    metadata.width, metadata.height,
                    time >= metadata.presentationTime &&
                    metadata.expectedDisplayTime >= metadata.presentationTime]);
                video.cancelVideoFrameCallback(pending);
                if (frames.length === 1) video.requestVideoFrameCallback(capture);
            }
            video.requestVideoFrameCallback(capture);
            pending = video.requestVideoFrameCallback(() => cancelled++);
        "#,
        )
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let now = crate::clock::now();
        runtime.tick(now);
        runtime.advance_media(now);
        if runtime.eval_to_string("frames.length").unwrap() == "1" {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string("JSON.stringify([frames, cancelled])"),
        Ok("[[[1,0,16,16,true]],0]".into())
    );

    // A render tick with no new frame must leave the re-registered callback pending.
    let now = crate::clock::now();
    runtime.advance_media(now);
    assert_eq!(runtime.eval_to_string("frames.length"), Ok("1".into()));

    runtime.execute("video.play()").unwrap();
    let t0 = crate::clock::now();
    for step in 1..=16 {
        let tick = t0 + Duration::from_millis(step * 100);
        runtime.tick(tick);
        runtime.advance_media(tick);
        if runtime.eval_to_string("frames.length").unwrap() == "2" {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string("JSON.stringify([frames, cancelled])"),
        Ok("[[[1,0,16,16,true],[2,1,16,16,true]],0]".into())
    );
}

#[test]
fn video_frame_callback_methods_check_receiver_and_arguments() {
    let mut runtime = V8Runtime::new(Parser::new("<video id='v'></video>").parse_document());
    assert_eq!(
        runtime.eval_to_string(r#"
            const video = document.getElementById('v');
            const proto = HTMLVideoElement.prototype;
            let errors = 0;
            for (const invoke of [
                () => video.requestVideoFrameCallback(),
                () => video.cancelVideoFrameCallback(),
                () => proto.requestVideoFrameCallback.call(document.createElement('audio'), () => {})
            ]) {
                try { invoke(); } catch (e) { if (e instanceof TypeError) errors++; }
            }
            [errors, proto.requestVideoFrameCallback.length, proto.cancelVideoFrameCallback.length,
                Object.hasOwn(video, 'requestVideoFrameCallback')].join('|');
        "#),
        Ok("3|1|1|false".into())
    );
}
