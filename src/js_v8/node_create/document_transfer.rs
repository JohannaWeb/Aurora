//! Document.importNode and the same-document part of Document.adoptNode.
use crate::dom::{Node, ShadowTreeBackend, SyntheticShadowTreeBackend};
use crate::js_v8::{dom_exception::throw_dom_exception, templates, tree::mutation};

use super::{NodeData, call_global_hook, create_js_node, is_document_fragment, this_interface};

fn source(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Option<NodeData> {
    let object = v8::Local::<v8::Object>::try_from(value).ok()?;
    let context = object.get_creation_context(scope)?;
    let current = scope.get_current_context();
    if context.get_security_token(scope) != current.get_security_token(scope) {
        return None;
    }
    let scope = &mut v8::ContextScope::new(scope, context);
    let data = templates::node_handle(scope, object)?;
    let id = data.registry.node_id(&data.node)?;
    (data.registry.lookup_js_wrapper(scope, id) == Some(object)).then_some(data)
}

pub(super) fn import_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(target) = this_interface(scope, &args, "Document") else {
        return;
    };
    let Some(source) = source(scope, args.get(0)) else {
        return super::super::runtime::type_error(scope, "importNode requires a Node");
    };
    if matches!(&*source.node.borrow(), Node::Document { .. })
        || SyntheticShadowTreeBackend.is_shadow_root(&source.node)
    {
        throw_dom_exception(scope, "NotSupportedError", "This node cannot be imported");
        return;
    }
    let copy = mutation::clone_node(&source.node, args.get(1).boolean_value(scope));
    let fragment = is_document_fragment(&copy);
    let wrapper = create_js_node(scope, copy, &target.registry, &target.node);
    if fragment {
        call_global_hook(scope, "__aurora_track_fragment__", wrapper);
    }
    retval.set(wrapper.into());
}

pub(super) fn adopt_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(target) = this_interface(scope, &args, "Document") else {
        return;
    };
    let Some(source) = source(scope, args.get(0)) else {
        return super::super::runtime::type_error(scope, "adoptNode requires a Node");
    };
    if SyntheticShadowTreeBackend.is_shadow_root(&source.node) {
        throw_dom_exception(
            scope,
            "HierarchyRequestError",
            "A shadow root cannot be adopted",
        );
        return;
    }
    if matches!(&*source.node.borrow(), Node::Document { .. }) {
        throw_dom_exception(scope, "NotSupportedError", "A document cannot be adopted");
        return;
    }
    if !std::rc::Rc::ptr_eq(&target.node, &source.document) {
        throw_dom_exception(
            scope,
            "NotSupportedError",
            "Moving nodes between documents is unsupported",
        );
        return;
    }
    let _reactions = crate::js_v8::custom_elements::CeReactionsGuard::new(scope, &target.registry);
    if let Some(parent) = super::parent_of(&source.node) {
        mutation::apply_dom_mutation(
            &target.registry,
            mutation::DomMutation::RemoveChild {
                parent: &parent,
                child: &source.node,
            },
        );
    }
    retval.set(args.get(0));
}
