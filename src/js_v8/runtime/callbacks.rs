use crate::dom::Node;

use super::super::node_create::create_js_node;
use super::super::registry::NodeRegistry;
use super::super::selectors::query;
use super::{ctx_registry, ctx_registry_and_document, v8_str};

pub(super) fn console_log(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let mut output = String::new();
    for i in 0..args.length() {
        if i > 0 {
            output.push(' ');
        }
        output.push_str(&args.get(i).to_rust_string_lossy(scope));
    }
    println!("{}", output);
}

pub(super) fn add_event_listener(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let event_type = args.get(0).to_rust_string_lossy(scope);
    let callback = args.get(1);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let Some(registry) = ctx_registry(scope) else {
        return;
    };

    // For now, always register on document (id 0) if called on window/document stub.
    // In a real implementation, we'd check 'this' to get the node id.
    registry.add_event_listener(0, event_type, callback_global);
}

/// `window.dispatchEvent` / `document.dispatchEvent`: fire the document/window
/// listeners (registered under id 0). Without this these were no-op polyfill
/// stubs, so YouTube's document-level listeners (`yt-navigate-finish`, etc.)
/// never ran and the app never navigated past its shell.
pub(super) fn observe_intersections(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    registry.observes_intersections.set(true);
    registry.intersections_checked.set(None);
}

pub(super) fn observe_resizes(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    registry.observes_resizes.set(true);
    registry.resizes_checked.set(None);
}

pub(super) fn viewport_view(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let Some((width, height)) = registry.viewport_size() else {
        return;
    };
    let (x, y) = registry.scroll.get();
    let values =
        [f64::from(width), f64::from(height), x, y].map(|n| v8::Number::new(scope, n).into());
    retval.set(v8::Array::new_with_elements(scope, &values).into());
}

pub(super) fn viewport_scroll_to(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let x = args.get(0).number_value(scope).unwrap_or(0.0);
    let y = args.get(1).number_value(scope).unwrap_or(0.0);
    registry.scroll_viewport_to(x, y);
}

pub(super) fn match_media_query(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let query = args.get(0).to_rust_string_lossy(scope);
    let (matches, media) = registry.match_media(&query);
    let values = [
        v8::Boolean::new(scope, matches).into(),
        v8_str(scope, &media).into(),
    ];
    retval.set(v8::Array::new_with_elements(scope, &values).into());
}

pub(super) fn dispatch_event_global(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let event = args.get(0);
    let Some(registry) = ctx_registry(scope) else {
        return;
    };

    let mut event_type = String::new();
    if let Some(event_obj) = event.to_object(scope) {
        if let Some(t) = event_obj.get(scope, v8_str(scope, "type").into()) {
            event_type = t.to_rust_string_lossy(scope);
        }
        let this = args.this();
        event_obj.set(scope, v8_str(scope, "target").into(), this.into());
        event_obj.set(scope, v8_str(scope, "currentTarget").into(), this.into());
    }

    let this = args.this();
    for listener in registry.get_listeners(0, &event_type) {
        let callback = v8::Local::new(scope, listener);
        let _ = callback.call(scope, this.into(), &[event]);
    }
    retval.set(v8::Boolean::new(scope, true).into());
}

pub(super) fn get_element_by_id(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).to_rust_string_lossy(scope);
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };

    let node = query::find_by_id(&document, &id);
    if let Some(node) = node {
        let js_node = create_js_node(scope, node, &registry, &document);
        retval.set(js_node.into());
    } else {
        retval.set(v8::null(scope).into());
    }
}

pub(super) fn create_element(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let tag = args.get(0).to_rust_string_lossy(scope).to_lowercase();
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };

    let is_script = tag == "script";
    let node = Node::element(tag, vec![]);
    if is_script {
        super::super::script_load::created(&registry, &node);
    }
    let js_node = create_js_node(scope, node, &registry, &document);
    retval.set(js_node.into());
}

pub(super) fn create_text_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };

    let node = Node::text(text);
    let js_node = create_js_node(scope, node, &registry, &document);
    retval.set(js_node.into());
}

/// `document.createComment(data)` — a real Comment node (`nodeType` 8).
/// Frameworks use comments as insertion markers and check the node type, so
/// this must not be approximated with a text node.
pub(super) fn create_comment(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };

    let node = Node::comment(text);
    let js_node = create_js_node(scope, node, &registry, &document);
    retval.set(js_node.into());
}

pub(super) fn install_element_factories(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) {
    install_factory(
        scope,
        registry,
        "Audio",
        "HTMLAudioElement",
        construct_audio,
    );
    install_factory(
        scope,
        registry,
        "Image",
        "HTMLImageElement",
        construct_image,
    );
}

/// HTML legacy factories share their prototype with the corresponding
/// interface, including for elements created through document.createElement.
fn install_factory(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    name: &str,
    interface: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let template = v8::FunctionTemplate::builder(callback)
        .length(0)
        .build(scope);
    template.set_class_name(v8_str(scope, name));
    let function = template.get_function(scope).expect("element factory");
    let prototype = registry
        .interface_prototypes
        .borrow()
        .get(interface)
        .map(|p| v8::Local::new(scope, p));
    if let Some(prototype) = prototype {
        let fixed = v8::PropertyAttribute::READ_ONLY
            | v8::PropertyAttribute::DONT_ENUM
            | v8::PropertyAttribute::DONT_DELETE;
        function.define_own_property(
            scope,
            v8_str(scope, "prototype").into(),
            prototype.into(),
            fixed,
        );
    }
    let global = scope.get_current_context().global(scope);
    global.define_own_property(
        scope,
        v8_str(scope, name).into(),
        function.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
}

/// <https://html.spec.whatwg.org/multipage/embedded-content.html#dom-image>
fn construct_image(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = v8_str(
            scope,
            "Failed to construct 'Image': Please use the 'new' operator.",
        );
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let mut attributes = std::collections::BTreeMap::new();
    for (i, name) in [(0, "width"), (1, "height")] {
        let arg = args.get(i);
        if !arg.is_undefined() {
            let Some(value) = arg.uint32_value(scope) else {
                return;
            };
            attributes.insert(name.to_string(), value.to_string());
        }
    }
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };
    let node = Node::element_with_attributes("img", attributes, vec![]);
    let js_node = create_js_node(scope, node, &registry, &document);
    retval.set(js_node.into());
}

/// <https://html.spec.whatwg.org/multipage/media.html#dom-audio>
fn construct_audio(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = v8_str(
            scope,
            "Failed to construct 'Audio': Please use the 'new' operator.",
        );
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let mut attributes = std::collections::BTreeMap::new();
    attributes.insert("preload".to_string(), "auto".to_string());
    if !args.get(0).is_undefined() {
        let Some(src) = args.get(0).to_string(scope) else {
            return;
        };
        attributes.insert("src".to_string(), src.to_rust_string_lossy(scope));
    }
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };
    let node = Node::element_with_attributes("audio", attributes, vec![]);
    let js_node = create_js_node(scope, node, &registry, &document);
    retval.set(js_node.into());
}

/// Install a document-only method as an own property of the document wrapper.
pub(super) fn document_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let function = v8::FunctionTemplate::new(scope, callback)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    document.set(scope, v8_str(scope, name).into(), function.into());
}

/// `document.elementFromPoint(x, y)` — hit-tests the Blitz layout.
pub(super) fn element_from_point(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let x = args.get(0).number_value(scope).unwrap_or(f64::NAN) as f32;
    let y = args.get(1).number_value(scope).unwrap_or(f64::NAN) as f32;
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };

    let hit = if x.is_finite() && y.is_finite() {
        registry.hit_test(x, y)
    } else {
        None
    };
    match hit {
        Some(node) => {
            let js_node = create_js_node(scope, node, &registry, &document);
            retval.set(js_node.into());
        }
        None => retval.set(v8::null(scope).into()),
    }
}

pub(super) fn noop_callback(
    _scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
}
