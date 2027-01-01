//! `document.implementation`, and the documents script makes with it.
//!
//! Such a document belongs to the window that made it, but is not its page:
//! scripts, images, media, frames and custom elements in it stay inert, because
//! they look for the page's own document (`mutation::is_outside_page`).
//! <https://dom.spec.whatwg.org/#interface-domimplementation>

use std::rc::Rc;

use crate::dom::{Attributes, DoctypeData, DocumentMode, Node, NodePtr, edit};

use super::bindings::function;
use super::dom_exception::throw_dom_exception;
use super::location::interface_template;
use super::navigator::interface::expose;
use super::node_create::{create_js_node, private_key, this_interface, v8_str};
use super::receiver::in_own_window;
use super::registry::NodeRegistry;
use super::runtime::type_error;
use super::templates::throw_illegal_invocation;

/// Marks a `DOMImplementation`, and keeps it on the document it belongs to.
const IMPLEMENTATION: &str = "aurora.implementation";

struct Intrinsic {
    template: v8::Global<v8::FunctionTemplate>,
    prototype: v8::Global<v8::Object>,
}

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    const NAME: &str = "DOMImplementation";
    let template = interface_template(scope, NAME);
    let members = template.prototype_template(scope);
    for (name, callback, length) in [
        ("createHTMLDocument", in_own_window(create_html_document), 0),
        ("createDocumentType", in_own_window(create_document_type), 3),
        ("hasFeature", in_own_window(has_feature), 0),
    ] {
        let method = function(scope, callback, name, length);
        members.set(v8_str(scope, name).into(), method.into());
    }
    let Some(prototype) = expose(scope, global, template, NAME) else {
        return;
    };
    scope.get_current_context().set_slot(Rc::new(Intrinsic {
        template: v8::Global::new(scope, template),
        prototype: v8::Global::new(scope, prototype),
    }));
}

/// <https://dom.spec.whatwg.org/#dom-document-implementation>: the same object
/// every time, one per document.
pub(super) fn get_implementation(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_interface(scope, &args, "Document").is_none() {
        return;
    }
    let key = private_key(scope, IMPLEMENTATION);
    if let Some(existing) = args
        .this()
        .get_private(scope, key)
        .filter(|value| value.is_object())
    {
        return retval.set(existing);
    }
    let Some(intrinsic) = scope.get_current_context().get_slot::<Intrinsic>() else {
        return;
    };
    let template = v8::Local::new(scope, &intrinsic.template);
    let prototype = v8::Local::new(scope, &intrinsic.prototype);
    let Some(object) = template.instance_template(scope).new_instance(scope) else {
        return;
    };
    let _ = object.set_prototype(scope, prototype.into());
    let marker = v8::Boolean::new(scope, true);
    object.set_private(scope, key, marker.into());
    args.this().set_private(scope, key, object.into());
    retval.set(object.into());
}

/// The window's registry, after checking that `this` is a `DOMImplementation`.
fn this_implementation(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<NodeRegistry>> {
    let key = private_key(scope, IMPLEMENTATION);
    let is_ours = args
        .this()
        .get_private(scope, key)
        .is_some_and(|value| value.is_true());
    if !is_ours {
        throw_illegal_invocation(scope);
        return None;
    }
    scope.get_current_context().get_slot::<NodeRegistry>()
}

/// The tree of a new HTML document that a script of `page` makes.
fn html_document(page: &NodePtr, title: Option<String>) -> NodePtr {
    let element = |name: &str, children| {
        let element = page.new_html_element(name, Attributes::default());
        let _ = edit::replace_children(&element, children);
        element
    };
    let title = title.map(|text| element("title", vec![page.new_text(text)]));
    let head = element("head", title.into_iter().collect());
    let html = element("html", vec![head, element("body", vec![])]);
    let doctype = page.new_doctype(DoctypeData {
        name: "html".into(),
        ..Default::default()
    });
    let document = page.new_document(DocumentMode::NoQuirks);
    let _ = edit::replace_children(&document, vec![doctype, html]);
    document
}

/// The document of the window whose `DOMImplementation` this is.
fn page_of(registry: &NodeRegistry) -> NodePtr {
    let page = registry.document.borrow().clone();
    page.unwrap_or_else(|| Node::document(Vec::new()))
}

/// <https://dom.spec.whatwg.org/#dom-domimplementation-createhtmldocument>
fn create_html_document(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = this_implementation(scope, &args) else {
        return;
    };
    let title = if args.get(0).is_undefined() {
        None
    } else {
        // Converting the title runs script, which can throw.
        let Some(title) = args.get(0).to_string(scope) else {
            return;
        };
        Some(title.to_rust_string_lossy(scope))
    };
    let document = html_document(&page_of(&registry), title);
    let wrapper = create_js_node(scope, document.clone(), &registry, &document);
    retval.set(wrapper.into());
}

/// <https://dom.spec.whatwg.org/#dom-domimplementation-createdocumenttype>
fn create_document_type(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = this_implementation(scope, &args) else {
        return;
    };
    if args.length() < 3 {
        return type_error(scope, "createDocumentType requires 3 arguments");
    }
    // Converting them runs script, which can throw.
    let mut texts = [const { String::new() }; 3];
    for (index, text) in texts.iter_mut().enumerate() {
        let Some(value) = args.get(index as i32).to_string(scope) else {
            return;
        };
        *text = value.to_rust_string_lossy(scope);
    }
    let [name, public_id, system_id] = texts;
    // <https://dom.spec.whatwg.org/#valid-doctype-name>
    if name.contains(|c: char| c.is_ascii_whitespace() || matches!(c, '\0' | '>')) {
        let message = format!("'{name}' is not a valid doctype name.");
        return throw_dom_exception(scope, "InvalidCharacterError", &message);
    }
    let doctype = page_of(&registry).new_doctype(DoctypeData {
        name,
        public_id,
        system_id,
    });
    let wrapper = create_js_node(scope, doctype.clone(), &registry, &doctype);
    retval.set(wrapper.into());
}

/// <https://dom.spec.whatwg.org/#dom-domimplementation-hasfeature>: always true.
fn has_feature(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_implementation(scope, &args).is_some() {
        retval.set_bool(true);
    }
}
