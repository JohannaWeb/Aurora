use super::*;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};

fn page(url: &str) -> V8Runtime {
    let mut rt = V8Runtime::new(blank_dom());
    rt.set_document_url(url);
    rt
}

/// What each promise settles with; the errors' texts are Chrome's.
fn check(rt: &mut V8Runtime, cases: &[(&str, &str)]) {
    for (expression, expected) in cases {
        rt.execute(&format!(
            "globalThis.answer = 'pending';
             (async () => String(await ({expression})))().then(v => answer = v, e => answer = String(e))"
        ))
        .unwrap();
        rt.tick(std::time::Instant::now());
        assert_eq!(
            rt.eval_to_string("answer").as_deref(),
            Ok(*expected),
            "{expression}"
        );
    }
}

#[test]
fn there_is_nothing_to_record_with() {
    let failed = |message: &str| {
        format!("TypeError: Failed to execute 'getUserMedia' on 'MediaDevices': {message}")
    };
    let none = failed("At least one of audio and video must be requested");
    let missing = "NotFoundError: Requested device not found";
    check(
        &mut page("https://example.test/"),
        &[
            (
                "navigator.mediaDevices.enumerateDevices().then(d => [Array.isArray(d), d.length])",
                "true,0",
            ),
            (
                "JSON.stringify(navigator.mediaDevices.getSupportedConstraints())",
                "{}",
            ),
            ("typeof navigator.mediaDevices.getDisplayMedia", "undefined"),
            (
                "navigator.mediaDevices.getUserMedia({ audio: true })",
                missing,
            ),
            (
                "navigator.mediaDevices.getUserMedia({ video: { width: 640 } })",
                missing,
            ),
            (
                "navigator.mediaDevices.getUserMedia({ audio: true }).catch(e => [e instanceof DOMException, e.code])",
                "true,8",
            ),
            ("navigator.mediaDevices.getUserMedia()", &none),
            ("navigator.mediaDevices.getUserMedia({})", &none),
            (
                "navigator.mediaDevices.getUserMedia({ audio: false, video: 0 })",
                &none,
            ),
            (
                "navigator.mediaDevices.getUserMedia(1)",
                &failed("The provided value is not of type 'MediaStreamConstraints'."),
            ),
            (
                "navigator.mediaDevices.getUserMedia({ get audio() { throw new RangeError('mine') } })",
                "RangeError: mine",
            ),
            (
                "MediaDevices.prototype.getUserMedia.call({}, { audio: true })",
                &failed("Illegal invocation"),
            ),
        ],
    );
}

#[test]
fn the_interface_looks_like_chromes() {
    check(&mut page("https://example.test/"), &[
        ("navigator.mediaDevices === navigator.mediaDevices && navigator.mediaDevices", "[object MediaDevices]"),
        ("[navigator.mediaDevices instanceof EventTarget, Object.getPrototypeOf(MediaDevices) === EventTarget]", "true,true"),
        ("Object.keys(MediaDevices.prototype).sort()", "enumerateDevices,getSupportedConstraints,getUserMedia,ondevicechange"),
        ("Object.getOwnPropertyDescriptor(Navigator.prototype, 'mediaDevices').get.name", "get mediaDevices"),
            ("new MediaDevices", "TypeError: Failed to construct 'MediaDevices': Illegal constructor"),
        ("Navigator.prototype.mediaDevices", "TypeError: Illegal invocation"),
        ("MediaDevices.prototype.ondevicechange", "TypeError: Illegal invocation"),
        ("MediaDevices.prototype.getSupportedConstraints()", "TypeError: Illegal invocation"),
        (
            "(() => { const d = navigator.mediaDevices, f = () => {}, before = d.ondevicechange;
                d.ondevicechange = f; const kept = d.ondevicechange === f; d.ondevicechange = 'x';
                return [before, kept, d.ondevicechange] })()",
            ",true,",
        ),
    ]);
}

#[test]
fn only_secure_pages_have_it() {
    let there = "['mediaDevices' in navigator, typeof MediaDevices, isSecureContext].join()";
    for (url, expected) in [
        ("https://example.test/", "true,function,true"),
        ("http://127.0.0.1:8000/", "true,function,true"),
        ("http://example.test/", "false,undefined,false"),
    ] {
        assert_eq!(
            page(url).eval_to_string(there).as_deref(),
            Ok(expected),
            "{url}"
        );
    }
    // A frame has it if its page does.
    let mut rt = page("https://example.test/");
    let frame = "document.body.append(document.createElement('iframe')), \
        [frames[0].navigator.mediaDevices instanceof frames[0].MediaDevices, \
         frames[0].navigator.mediaDevices === navigator.mediaDevices].join()";
    assert_eq!(rt.eval_to_string(frame).as_deref(), Ok("true,false"));
}
