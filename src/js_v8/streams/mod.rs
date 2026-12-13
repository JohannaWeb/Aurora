//! Web Streams API: `ReadableStream`, `ReadableStreamDefaultReader`, and
//! `ReadableStreamDefaultController` (WHATWG Streams Standard).
//!
//! Installed before the networking bootstrap so `Response.body`,
//! `new Response(stream)`, and `Blob.prototype.stream()` expose real
//! `ReadableStream` instances supporting `getReader()`, `tee()`, `cancel()`,
//! and `for await (... of stream)`.

const SOURCE: &str = concat!(
    include_str!("controller_reader.js"),
    "\n",
    include_str!("readable_stream.js"),
);

/// Install `ReadableStream`, `ReadableStreamDefaultReader`, and
/// `ReadableStreamDefaultController` into the current V8 context.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    v8::tc_scope!(let scope, scope);
    if let Err(e) = super::runtime::compile_and_run(scope, SOURCE) {
        log::warn!(target: "aurora::js", "[JS] streams install failed: {e}");
    }
}
