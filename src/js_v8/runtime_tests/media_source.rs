use super::blank_dom;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn v8_audio_factory_creates_audio_elements() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const a = new Audio('clip.ogg'), b = new Audio();
        const d = Object.getOwnPropertyDescriptor(Audio, 'prototype');
        const out = [a instanceof HTMLAudioElement, a.localName, a.getAttribute('src'),
            a.getAttribute('preload'), b.hasAttribute('src'), Audio.prototype === HTMLAudioElement.prototype,
            d.writable, d.configurable, Audio.name, Audio.length];
        try { Audio(); } catch (e) { out.push(e.constructor.name); }
        return out.join();
    })()"#
        ),
        Ok("true,audio,clip.ogg,auto,false,true,false,false,Audio,0,TypeError".into())
    );
}

#[test]
fn v8_media_source_extensions_lifecycle_and_capabilities() {
    let dom = Parser::new("<html><body><video id='v'></video></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);

    runtime
        .execute(
            r#"
            (function() {
                function u32be(v) { return [(v >>> 24) & 255, (v >>> 16) & 255, (v >>> 8) & 255, v & 255]; }
                function box(type, payload) {
                    var len = 8 + payload.length;
                    var out = new Uint8Array(len);
                    out.set(u32be(len), 0);
                    for (var i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
                    out.set(payload, 8);
                    return out;
                }
                function concat(arrs) {
                    var total = 0;
                    for (var i = 0; i < arrs.length; i++) total += arrs[i].length;
                    var out = new Uint8Array(total);
                    var off = 0;
                    for (var j = 0; j < arrs.length; j++) { out.set(arrs[j], off); off += arrs[j].length; }
                    return out;
                }
                // Build spec-valid ISO BMFF init segment (ftyp + moov with mvhd, trak, mvex/trex)
                var ftyp = box('ftyp', new Uint8Array([0x69,0x73,0x6f,0x35,0,0,0,0,0x69,0x73,0x6f,0x35]));
                var mvhd = new Uint8Array(20);
                mvhd.set(u32be(1000), 12);
                mvhd.set(u32be(19000), 16);
                var tkhd = new Uint8Array(24);
                tkhd.set(u32be(1), 12);
                var mdhd = new Uint8Array(20);
                mdhd.set(u32be(90000), 12);
                var hdlr = new Uint8Array(20);
                hdlr.set([0x76,0x69,0x64,0x65], 8); // 'vide'
                var avc1Body = new Uint8Array(78);
                avc1Body[24] = 2; avc1Body[25] = 128; // 640
                avc1Body[26] = 1; avc1Body[27] = 104; // 360
                var avc1 = box('avc1', concat([avc1Body, box('avcC', new Uint8Array([1, 0x4d, 0x40, 0x1f]))]));
                var stsdHdr = new Uint8Array(8);
                stsdHdr.set(u32be(1), 4);
                var stsd = box('stsd', concat([stsdHdr, avc1]));
                var stsz = box('stsz', new Uint8Array(12));
                var minf = box('minf', box('stbl', concat([stsd, stsz])));
                var mdia = box('mdia', concat([box('mdhd', mdhd), box('hdlr', hdlr), minf]));
                var trak = box('trak', concat([box('tkhd', tkhd), mdia]));
                var trex = new Uint8Array(24);
                trex.set(u32be(1), 4);
                trex.set(u32be(3000), 12);
                var moov = concat([ftyp, box('moov', concat([box('mvhd', mvhd), trak, box('mvex', box('trex', trex))]))]);

                function makeMoof(baseTime, sampleCount, sampleDur) {
                    var mfhd = new Uint8Array(8);
                    mfhd.set(u32be(1), 4);
                    var tfhd = new Uint8Array(8);
                    tfhd.set([0, 2, 0, 0], 0); // default-base-is-moof
                    tfhd.set(u32be(1), 4);
                    var tfdt = new Uint8Array(8);
                    tfdt.set(u32be(baseTime), 4);
                    // trun: flags = data_offset(1) | sample_duration(0x100) | sample_size(0x200) | sample_flags(0x400)
                    var trun = new Uint8Array(12 + sampleCount * 12);
                    trun.set([0, 0, 7, 1], 0);
                    trun.set(u32be(sampleCount), 4);
                    for (var i = 0; i < sampleCount; i++) {
                        trun.set(u32be(sampleDur), 12 + i * 12);
                        trun.set(u32be(4), 16 + i * 12);
                        // Mark every 30th frame (1s GOP) as keyframe so remove(1, 2) preserves [2, 3]
                        trun.set(u32be((i % 30 === 0) ? 0 : 0x00010000), 20 + i * 12);
                    }
                    var traf = box('traf', concat([box('tfhd', tfhd), box('tfdt', tfdt), box('trun', trun)]));
                    var moof = box('moof', concat([box('mfhd', mfhd), traf]));
                    // Patch trun data_offset = moof.length + 8 (mdat header)
                    var dataOffsetPos = 8 + 16 + 8 + 16 + 16 + 8 + 8;
                    moof.set(u32be(moof.length + 8), dataOffsetPos);
                    var mdat = box('mdat', new Uint8Array(sampleCount * 4));
                    return concat([moof, mdat]);
                }

                globalThis.__mseLog = [];
                globalThis.__mseDone = false;

                var v = document.getElementById('v');
                var ms = new MediaSource();
                var url = URL.createObjectURL(ms);
                __mseLog.push('url:' + (url.indexOf('blob:aurora/') === 0));
                __mseLog.push('sup_h264:' + MediaSource.isTypeSupported('video/mp4; codecs="avc1.4d401f"'));
                __mseLog.push('sup_hevc:' + MediaSource.isTypeSupported('video/mp4; codecs="hev1.1.6.L93.B0"'));
                __mseLog.push('closed:' + ms.readyState);

                ms.addEventListener('sourceopen', function() {
                    __mseLog.push('open:' + ms.readyState);
                    var sb = ms.addSourceBuffer('video/mp4; codecs="avc1.4d401f"');
                    __mseLog.push('sblen:' + ms.sourceBuffers.length);

                    var step = 0;
                    sb.addEventListener('updateend', function() {
                        step++;
                        if (step === 1) {
                            __mseLog.push('meta:' + v.duration + ':' + v.readyState);
                            sb.appendBuffer(makeMoof(0, 30, 3000)); // [0, 1]
                        } else if (step === 2) {
                            sb.appendBuffer(makeMoof(90000, 60, 3000)); // [1, 3]
                        } else if (step === 3) {
                            __mseLog.push('buf:' + sb.buffered.length + ':' + sb.buffered.start(0) + ':' + sb.buffered.end(0) + ':' + v.buffered.end(0) + ':' + v.readyState);
                            sb.remove(1, 2);
                        } else if (step === 4) {
                            __mseLog.push('rem:' + sb.buffered.length + ':' + sb.buffered.start(0) + '-' + sb.buffered.end(0) + ',' + sb.buffered.start(1) + '-' + sb.buffered.end(1));
                            sb.changeType('video/webm; codecs="vp9"');
                            var badTypeErr = '';
                            try { sb.changeType('video/mp4; codecs="hev1.1.6.L93.B0"'); } catch (e) { badTypeErr = e.name; }
                            __mseLog.push('bad:' + badTypeErr);
                            ms.addEventListener('sourceended', function() {
                                __mseLog.push('ended:' + ms.readyState);
                                URL.revokeObjectURL(url);
                                v.src = '';
                                __mseLog.push('detached:' + ms.readyState);
                                globalThis.__mseDone = true;
                            });
                            ms.endOfStream();
                        }
                    });
                    sb.appendBuffer(moov);
                    __mseLog.push('updating:' + sb.updating);
                });

                v.src = url;
            })();
            "#,
        )
        .unwrap();

    for _ in 0..16 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("String(__mseDone)"),
        Ok("true".into())
    );
    // The samples are not decodable, so readyState stays at HAVE_METADATA.
    assert_eq!(
        runtime.eval_to_string("__mseLog.join('|')"),
        Ok(
            "url:true|sup_h264:true|sup_hevc:false|closed:closed|open:open|sblen:1|updating:true|meta:19:1|buf:1:0:3:3:1|rem:2:0-1,2-3|bad:NotSupportedError|ended:ended|detached:closed"
                .into()
        )
    );

    // MediaCapabilities.decodingInfo
    runtime
        .execute(
            r#"
            globalThis.__capResult = '';
            Promise.all([
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="avc1.4d401f"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 },
                    audio: { contentType: 'audio/mp4; codecs="mp4a.40.2"', channels: '2', bitrate: 128000, samplerate: 44100 }
                }),
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="hev1.1.6.L93.B0"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 }
                }),
                navigator.mediaCapabilities.decodingInfo({
                    type: 'media-source',
                    video: { contentType: 'video/mp4; codecs="avc1.4d401f"', width: 1280, height: 720, bitrate: 2000000, framerate: 30 },
                    keySystemConfiguration: { keySystem: 'com.widevine.alpha' }
                })
            ]).then(function(res) {
                globalThis.__capResult = res.map(function(r) { return r.supported + ':' + r.smooth; }).join('|');
            });
            "#,
        )
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("__capResult"),
        Ok("true:true|false:false|false:false".into())
    );
}

#[test]
fn v8_media_source_abort_order_and_live_seekable() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
        var video = document.createElement('video');
        var ms = new MediaSource();
        var events = [], sb;
        ms.addEventListener('sourceopen', () => {
            sb = ms.addSourceBuffer('video/webm; codecs="vp8"');
            for (const name of ['updatestart', 'update', 'abort', 'updateend']) {
                sb.addEventListener(name, () => events.push(name));
            }
            sb.appendBuffer(new Uint8Array(0));
            sb.abort();
            Promise.resolve().then(() => events.push('microtask'));
        });
        video.src = URL.createObjectURL(ms);
    "#,
        )
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime.eval_to_string("events.join(',')").unwrap(),
        "microtask,updatestart,abort,updateend"
    );
    let bytes = include_bytes!("../../../tests/media/two-frames.webm");
    runtime
        .execute(&format!(
            "sb.timestampOffset = 6; sb.appendBuffer(new Uint8Array({bytes:?}));"
        ))
        .unwrap();
    for _ in 0..4 {
        runtime.tick(std::time::Instant::now());
    }
    assert_eq!(
        runtime
            .eval_to_string(
                r#"
            function range() {
                const r = video.seekable;
                return r.length ? [r.start(0), r.end(0)].join('-') : 'empty';
            }
            ms.setLiveSeekableRange(7, 12);
            const finite = range();
            ms.duration = Infinity;
            const live = range();
            ms.clearLiveSeekableRange();
            [finite, live, range()].join('|');
        "#
            )
            .unwrap(),
        "0-8|6-12|0-8"
    );
}

#[test]
fn media_surface_has_no_track_lists_chrome_does_not_ship() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"['AudioTrack', 'VideoTrack', 'AudioTrackList', 'VideoTrackList'].map(n => typeof globalThis[n])
            .concat(['audioTracks', 'videoTracks', 'fastSeek'].map(n => n in HTMLMediaElement.prototype))
            .concat(['audioTracks', 'videoTracks'].map(n => n in SourceBuffer.prototype), typeof TrackEvent).join()"#
        ),
        Ok("undefined,undefined,undefined,undefined,false,false,false,false,false,function".into())
    );
}

#[test]
fn media_source_objects_keep_their_state_private() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const ms = new MediaSource(), out = [];
        out.push(Object.getOwnPropertyNames(ms).length, Object.getOwnPropertyNames(ms.sourceBuffers).length);
        for (const I of [MediaSource, SourceBuffer, SourceBufferList, TimeRanges])
            out.push(Object.getOwnPropertyNames(I.prototype).filter(n => n.startsWith('_')).length);
        for (const I of [SourceBuffer, SourceBufferList, TimeRanges])
            try { new I(); out.push('constructed'); } catch (e) { out.push(e.constructor.name); }
        ms.onsourceopen = 5;
        const d = Object.getOwnPropertyDescriptor(MediaSource.prototype, 'onsourceopen');
        out.push(String(ms.onsourceopen), typeof d.get, ms.sourceBuffers === ms.sourceBuffers);
        try { MediaSource.prototype.readyState; } catch (e) { out.push(e.constructor.name); }
        return out.join();
    })()"#
        ),
        Ok("0,0,0,0,0,0,TypeError,TypeError,TypeError,null,function,true,TypeError".into())
    );
}
