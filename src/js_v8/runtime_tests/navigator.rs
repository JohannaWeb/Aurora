use super::blank_dom;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

#[test]
fn navigator_is_an_instance_of_a_native_navigator_interface() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const proto = Object.getPrototypeOf(navigator);
            let construct = '';
            try { new Navigator(); } catch (e) { construct = e.name; }
            return [
                proto === Navigator.prototype,
                navigator instanceof Navigator,
                Object.prototype.toString.call(navigator),
                Object.getOwnPropertyNames(navigator).includes('userAgent'),
                typeof Object.getOwnPropertyDescriptor(proto, 'userAgent').get,
                Object.getOwnPropertyDescriptor(window, 'navigator').get.call(window) === navigator,
                construct,
            ].join(',');
        })()"#,
        ),
        Ok("true,true,[object Navigator],false,function,true,TypeError".to_string())
    );
}

#[test]
fn navigator_attributes_reflect_the_user_agent() {
    let mut runtime = V8Runtime::new(blank_dom());
    let user_agent = crate::fetch::http::USER_AGENT;
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => [
            navigator.userAgent,
            'Mozilla/' + navigator.appVersion === navigator.userAgent,
            navigator.appCodeName, navigator.appName, navigator.product,
            navigator.language, navigator.languages.join('|'),
            navigator.languages === navigator.languages,
            Object.isFrozen(navigator.languages),
            navigator.doNotTrack, navigator.javaEnabled(), navigator.webdriver,
            navigator.hardwareConcurrency >= 1,
        ].join(','))()"#,
        ),
        Ok(format!(
            "{user_agent},true,Mozilla,Netscape,Gecko,en-US,en-US|en,true,true,,false,false,true"
        ))
    );
}

#[test]
fn navigator_getters_check_their_receiver() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const get = Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent').get;
            let error = '';
            try { get.call({}); } catch (e) { error = e.name + ': ' + e.message; }
            const native = /\[native code\]/.test(Function.prototype.toString.call(get));
            navigator.userAgent = 'spoofed';
            return [error, native, navigator.userAgent !== 'spoofed'].join(',');
        })()"#,
        ),
        Ok("TypeError: Illegal invocation,true,true".to_string())
    );
}

#[test]
fn plugin_lists_are_empty_without_a_pdf_viewer() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            let missing = '';
            try { navigator.plugins.item(); } catch (e) { missing = e.name; }
            let plugin = '';
            try { Plugin.prototype.name; } catch (e) { plugin = e.message; }
            return [
                navigator.pdfViewerEnabled,
                navigator.plugins === navigator.plugins,
                navigator.plugins instanceof PluginArray,
                Object.prototype.toString.call(navigator.mimeTypes),
                navigator.plugins.length, navigator.mimeTypes.length,
                navigator.plugins.item(0), navigator.mimeTypes.namedItem('application/pdf'),
                navigator.plugins[0] === undefined,
                typeof navigator.plugins.refresh, typeof navigator.mimeTypes.refresh,
                missing, plugin, typeof MimeType,
            ].join(',');
        })()"#,
        ),
        Ok(
            "false,true,true,[object MimeTypeArray],0,0,,,true,function,undefined,TypeError,Illegal invocation,function"
                .to_string()
        )
    );
}

#[test]
fn connection_is_a_network_information_event_target() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const c = navigator.connection;
            let heard = 0;
            c.addEventListener('change', () => heard++);
            c.dispatchEvent(new Event('change'));
            const handler = () => {};
            const before = c.onchange;
            c.onchange = handler;
            const kept = c.onchange === handler;
            c.onchange = 'not callable';
            return [
                c === navigator.connection,
                c instanceof NetworkInformation, c instanceof EventTarget,
                Object.getPrototypeOf(NetworkInformation) === EventTarget,
                Object.prototype.toString.call(c),
                c.effectiveType, c.rtt, c.downlink, c.saveData,
                heard, before, kept, c.onchange,
            ].join(',');
        })()"#,
        ),
        Ok("true,true,true,true,[object NetworkInformation],4g,50,10,false,1,,true,".to_string())
    );
}

#[test]
fn media_capabilities_validates_and_reports_its_configuration() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            globalThis.result = 'pending';
            const caps = navigator.mediaCapabilities;
            const audio = { contentType: 'audio/mp4; codecs="mp4a.40.2"' };
            const config = { type: 'file', audio };
            const outcome = p => p.then(r => r.supported + ':' + (r.configuration === config), e => e.name);
            Promise.all([
                outcome(caps.decodingInfo(config)),
                outcome(caps.encodingInfo({ type: 'record', audio })),
                outcome(caps.decodingInfo({ type: 'bogus', audio })),
                outcome(caps.decodingInfo({ type: 'file' })),
                outcome(caps.decodingInfo({ type: 'file', audio: {} })),
                outcome(caps.decodingInfo({ get type() { throw new RangeError(); } })),
            ]).then(r => {
                result = [
                    caps instanceof MediaCapabilities, caps === navigator.mediaCapabilities,
                    ...r,
                ].join(',');
            });
            "#,
        )
        .expect("script runs");
    runtime.tick(std::time::Instant::now());
    assert_eq!(
        runtime.eval_to_string("result"),
        Ok("true,true,true:true,false:false,TypeError,TypeError,TypeError,RangeError".to_string())
    );
}

#[test]
#[cfg(feature = "media-ffmpeg")]
fn media_capabilities_tell_support_from_smoothness_and_efficiency() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            globalThis.result = 'pending';
            const size = { width: 1920, height: 1080, bitrate: 1e6, framerate: 30 };
            const video = (codec, more) => ({ video: { contentType: `video/mp4; codecs="${codec}"`, ...size, ...more } });
            const type = contentType => ({ video: { contentType, ...size } });
            const audio = contentType => ({ audio: { contentType } });
            const aac = audio('audio/mp4; codecs="mp4a.40.2"'), h264 = video('avc1.4d401f');
            const ask = (config, kind = 'media-source') =>
                navigator.mediaCapabilities.decodingInfo({ type: kind, ...config }).then(
                    r => [r.supported, r.smooth, r.powerEfficient].map(Number).join(''), e => e.name);
            Promise.all([
                ask(h264), ask(aac), ask({ ...h264, ...aac }),
                ask(video('avc1.640033', { width: 3840, height: 2160 })),
                ask(video('hvc1.1.6.L93.B0')), ask({ ...video('hvc1.1.6.L93.B0'), ...aac }),
                ask({ video: { contentType: 'video/VP8', ...size } }, 'webrtc'),
                '|',
                ask(video('avc1.4d401f', { framerate: 0 })), ask(video('avc1.4d401f', { framerate: Infinity })),
                ask(video('avc1.4d401f', { width: undefined })), ask(video('mp4a.40.2')),
                ask(type('video/mp4')), ask(type('video/mp4; codecs="avc1.4d401f, mp4a.40.2"')),
                ask(type('video/mp4; codecs="avc1.4d401f"; width=1')), ask(type('nonsense')),
                ask(audio('video/mp4; codecs="mp4a.40.2"')), ask(audio('audio/mpeg; codecs="mp3"')),
                ask({ ...h264, keySystemConfiguration: {} }, 'webrtc'),
            ]).then(r => { result = r.join(); });
            "#,
        )
        .expect("script runs");
    runtime.tick(std::time::Instant::now());
    let invalid = ["TypeError"; 11].join(",");
    assert_eq!(
        runtime.eval_to_string("result"),
        Ok(format!("110,111,110,100,000,000,000,|,{invalid}"))
    );
}
