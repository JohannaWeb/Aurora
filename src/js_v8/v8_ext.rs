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

/// HTML's incumbent realm identifies the sender of a cross-window call.
#[cfg(not(windows))]
pub(super) fn incumbent_context<'s>(scope: &v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Context> {
    unsafe extern "C" {
        #[link_name = "_ZN2v87Isolate19GetIncumbentContextEv"]
        fn get_incumbent_context(isolate: v8::UnsafeRawIsolatePtr) -> *mut v8::Context;
    }

    // SAFETY: This scope belongs to the current isolate. The V8 150 C++ ABI
    // returns a Local as a single nullable handle, the same representation
    // used by rusty_v8's Context bindings. The handle is scoped to this call.
    unsafe {
        let isolate: &v8::Isolate = scope.as_ref();
        let handle = get_incumbent_context(isolate.as_raw_isolate_ptr());
        let context: Option<v8::Local<'s, v8::Context>> = std::mem::transmute(handle);
        context.unwrap_or_else(|| scope.get_current_context())
    }
}

/// Reuse the WindowProxy while replacing the Window it points to.
#[cfg(not(windows))]
pub(super) fn detach_global(context: v8::Local<v8::Context>) {
    unsafe extern "C" {
        #[link_name = "_ZN2v87Context12DetachGlobalEv"]
        fn detach(context: *const v8::Context);
    }

    // SAFETY: context is a live V8 Context in its entered isolate. The proxy
    // is immediately passed to Context::new with its original global template.
    unsafe { detach(&*context) }
}
