//! Function `length`s that differ from what an implementation declares.

use crate::js_v8::node_create::v8_str;

/// The `length`s WebIDL gives functions whose implementation takes its
/// arguments differently: how many arguments are required. An empty member
/// is the interface object itself, an empty interface the window.
/// <https://webidl.spec.whatwg.org/#es-operations>
#[rustfmt::skip]
const LENGTHS: [(&str, &str, i32); 48] = [
    ("", "atob", 1), ("", "btoa", 1), ("", "fetch", 1), ("", "getComputedStyle", 1),
    ("", "open", 0), ("", "reportError", 1), ("", "structuredClone", 1),
    ("AbortController", "abort", 0), ("AbortSignal", "abort", 0), ("Animation", "", 0),
    ("BeforeUnloadEvent", "", 0), ("Blob", "", 0), ("Blob", "slice", 0),
    ("CSSStyleSheet", "", 0), ("CSSStyleSheet", "insertRule", 1), ("Element", "animate", 1),
    ("EventTarget", "addEventListener", 2), ("EventTarget", "removeEventListener", 2),
    ("File", "", 2), ("HTMLMediaElement", "addTextTrack", 1), ("Headers", "", 0),
    ("IntersectionObserver", "", 1), ("IntersectionObserverEntry", "", 0),
    ("KeyframeEffect", "", 1), ("MediaMetadata", "", 0), ("MediaQueryList", "", 0),
    ("MediaSession", "setCameraActive", 1), ("MediaSession", "setMicrophoneActive", 1),
    ("MediaSession", "setPositionState", 0), ("MediaSource", "endOfStream", 0),
    ("MutationObserver", "", 1), ("PerformanceMark", "", 1), ("PromiseRejectionEvent", "", 2),
    ("ReadableStream", "", 0), ("ReadableStream", "cancel", 0), ("ReadableStream", "values", 0),
    ("ReadableStreamDefaultController", "", 0), ("ReadableStreamDefaultController", "enqueue", 0),
    ("ReadableStreamDefaultController", "error", 0), ("ReadableStreamDefaultReader", "cancel", 0),
    ("Request", "", 1), ("ResizeObserver", "observe", 1), ("ResizeObserverEntry", "", 0),
    ("ResizeObserverSize", "", 0), ("Response", "", 0), ("TrackEvent", "", 1),
    ("XMLHttpRequest", "open", 2), ("XMLHttpRequest", "send", 0),
];

/// Applies [`LENGTHS`] to the functions that exist.
pub(super) fn apply<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let key = v8_str(scope, "length");
    for (interface, member, length) in LENGTHS {
        let path: &[&str] = match (interface, member) {
            ("", member) => &[member],
            (interface, "") => &[interface],
            // Static; the others are on the prototype.
            ("AbortSignal", member) => &["AbortSignal", member],
            (interface, member) => &[interface, "prototype", member],
        };
        let mut function = Some(global);
        for name in path {
            function = function.and_then(|object| lookup(scope, object, name));
        }
        if let Some(function) = function {
            let length = v8::Integer::new(scope, length);
            let attributes = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM;
            function.define_own_property(scope, key.into(), length.into(), attributes);
        }
    }
}

fn lookup<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Object>> {
    let key = v8_str(scope, name);
    object
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
}
