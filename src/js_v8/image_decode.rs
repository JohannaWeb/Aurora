//! `HTMLImageElement.decode()`.
//! <https://html.spec.whatwg.org/multipage/embedded-content.html#dom-img-decode>
//!
//! The renderer decodes an image as part of loading it, so the promise
//! settles with the load: fulfilled once the image is available, rejected
//! with an `EncodingError` when it is broken or `src` changed meanwhile.

use super::image_load::{self, Progress};
use super::registry::NodeRegistry;
use super::templates;

/// A `decode()` promise and the image request it waits for.
pub(super) struct Decode {
    promise: v8::Global<v8::PromiseResolver>,
    request: (u32, u32),
}

/// `img.decode()`: as any operation returning a promise, it rejects the
/// promise instead of throwing for a wrong receiver.
pub(super) fn decode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    rv.set(resolver.get_promise(scope).into());
    let image = templates::node_handle(scope, args.this())
        .filter(|image| super::node_create::interface_for(&image.node) == "HTMLImageElement");
    let Some(image) = image else {
        let message = super::node_create::v8_str(scope, "Illegal invocation");
        let error = v8::Exception::type_error(scope, message);
        resolver.reject(scope, error);
        return;
    };
    let request = image_load::current_request(&image.registry, &image.node);
    let promise = v8::Global::new(scope, resolver);
    let decodes = &image.registry.image_decodes;
    decodes.borrow_mut().push(Decode { promise, request });
    settle(scope, &image.registry);
}

/// Whether a promise can be settled now.
pub(super) fn has_settled(registry: &NodeRegistry) -> bool {
    let decodes = registry.image_decodes.borrow();
    decodes
        .iter()
        .any(|decode| image_load::progress(registry, decode.request) != Progress::Loading)
}

/// Settles the promises whose image loaded, failed or was replaced.
pub(super) fn settle(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) {
    let ready: Vec<_> = registry
        .image_decodes
        .borrow_mut()
        .extract_if(.., |decode| {
            image_load::progress(registry, decode.request) != Progress::Loading
        })
        .collect();
    for decode in ready {
        let resolver = v8::Local::new(scope, &decode.promise);
        if image_load::progress(registry, decode.request) == Progress::Loaded {
            let undefined = v8::undefined(scope).into();
            resolver.resolve(scope, undefined);
        } else if let Some(error) = super::dom_exception::create(
            scope,
            "EncodingError",
            "The source image cannot be decoded.",
        ) {
            resolver.reject(scope, error);
        }
    }
}
