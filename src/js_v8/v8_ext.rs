//! V8 template features that the `v8` crate does not bind.
//!
//! The prebuilt V8 library exports these `ObjectTemplate` methods, so they are
//! declared here by their Itanium-mangled names (Linux and macOS). `this` is
//! the first argument and a `Local` is passed as its single pointer, as the
//! Itanium C++ ABI does for trivially copyable classes. Other targets keep
//! the ordinary, detectable behaviour.

#[cfg(not(windows))]
unsafe extern "C" {
    #[link_name = "_ZN2v814ObjectTemplate18MarkAsUndetectableEv"]
    fn object_template_mark_as_undetectable(this: *const v8::ObjectTemplate);

    #[link_name = "_ZN2v814ObjectTemplate24SetCallAsFunctionHandlerEPFvRKNS_20FunctionCallbackInfoINS_5ValueEEEENS_5LocalIS2_EE"]
    fn object_template_set_call_as_function_handler(
        this: *const v8::ObjectTemplate,
        callback: v8::FunctionCallback,
        data: *const v8::Value,
    );
}

/// Make instances of `template` callable through `callback` and undetectable,
/// the `[[IsHTMLDDA]]` behaviour HTML requires of `document.all`: `typeof`
/// gives `"undefined"`, the object is falsy, and `== null` holds.
///
/// V8 requires an undetectable object to be callable, so both are set
/// together, the call handler first.
pub(super) fn make_callable_and_undetectable(
    template: v8::Local<v8::ObjectTemplate>,
    callback: v8::FunctionCallback,
) {
    #[cfg(not(windows))]
    // SAFETY: `template` is a live handle in the current scope; both symbols
    // are non-virtual `ObjectTemplate` members exported by the linked V8.
    unsafe {
        let this: *const v8::ObjectTemplate = &*template;
        object_template_set_call_as_function_handler(this, callback, std::ptr::null());
        object_template_mark_as_undetectable(this);
    }
    #[cfg(windows)]
    let _ = (template, callback);
}
