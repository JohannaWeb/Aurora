use crate::dom::ShadowTreeBackend;
use crate::js_v8::tree::mutation;

use super::create_js_node;
use super::identity::{private_key, this_interface, v8_str};

const OPEN_ROOT: &str = "aurora.openShadowRoot";
const ROOT_MODE: &str = "aurora.shadowRootMode";

pub(super) fn root_is_closed(
    scope: &mut v8::PinScope<'_, '_>,
    root: v8::Local<v8::Object>,
) -> bool {
    let key = private_key(scope, ROOT_MODE);
    root.get_private(scope, key)
        .is_some_and(|mode| mode.strict_equals(v8_str(scope, "closed").into()))
}

pub(super) fn get_root_mode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_interface(scope, &args, "ShadowRoot").is_some() {
        let mode = if root_is_closed(scope, args.this()) {
            "closed"
        } else {
            "open"
        };
        retval.set(v8_str(scope, mode).into());
    }
}

pub(super) fn get_shadow_root(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_interface(scope, &args, "Element").is_none() {
        return;
    }
    let key = private_key(scope, OPEN_ROOT);
    if let Some(root) = args
        .this()
        .get_private(scope, key)
        .filter(|v| v.is_object())
    {
        retval.set(root);
    } else {
        retval.set_null();
    }
}

pub(super) fn attach_shadow(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_interface(scope, &args, "Element") else {
        return;
    };

    let Some(options) = args.get(0).to_object(scope) else {
        return;
    };
    let Some(mode) = options
        .get(scope, v8_str(scope, "mode").into())
        .and_then(|value| value.to_string(scope))
    else {
        return;
    };
    let mode = mode.to_rust_string_lossy(scope);
    if !matches!(mode.as_str(), "open" | "closed") {
        return crate::js_v8::runtime::type_error(scope, "ShadowRoot mode must be open or closed");
    }

    let Some(ce) = options.get(scope, v8_str(scope, "customElementRegistry").into()) else {
        return;
    };
    if matches!(&*node_data.node.borrow(), crate::dom::Node::Element(el) if el.shadow_root.is_some())
    {
        crate::js_v8::dom_exception::throw_dom_exception(
            scope,
            "NotSupportedError",
            "The host already has a shadow root",
        );
        return;
    }
    let shadow_root = crate::dom::Node::document_fragment(Vec::new());
    if !ce.is_undefined()
        && !crate::js_v8::runtime::scoped_elements::set_from_value(
            scope,
            &node_data.registry,
            &shadow_root,
            ce,
        )
    {
        return;
    }
    crate::dom::SyntheticShadowTreeBackend.adopt_shadow_root(&node_data.node, &shadow_root);
    let _mutation_result = mutation::apply_dom_mutation(
        &node_data.registry,
        mutation::DomMutation::AttachShadow {
            host: &node_data.node,
            shadow_root: &shadow_root,
            mode: &mode,
        },
    );

    let shadow_id = node_data.registry.register(shadow_root.clone());
    let sr = create_js_node(scope, shadow_root, &node_data.registry, &node_data.document);
    let key = super::identity::private_key(scope, super::identity::NODE_ID);
    let value = v8::Integer::new(scope, shadow_id as i32);
    sr.set_private(scope, key, value.into());
    let mode_key = private_key(scope, ROOT_MODE);
    let mode_value = v8_str(scope, &mode);
    sr.set_private(scope, mode_key, mode_value.into());
    sr.set(
        scope,
        v8_str(scope, "delegatesFocus").into(),
        v8::Boolean::new(scope, false).into(),
    );
    sr.set(
        scope,
        v8_str(scope, "__aurora_registered_shadow_root__").into(),
        v8::Boolean::new(scope, true).into(),
    );
    // ShadyDOM hybrid callers do `root.shadowRoot.appendChild` — self-ref so
    // both paths land on the same ShadowRoot object.
    sr.set(scope, v8_str(scope, "shadowRoot").into(), sr.into());

    let host = args.this();
    sr.set(scope, v8_str(scope, "host").into(), host.into());
    if mode == "open" {
        let key = private_key(scope, OPEN_ROOT);
        host.set_private(scope, key, sr.into());
        // Keep the ShadyDOM compatibility alias separate from the native getter.
        let alias = v8_str(scope, "__shady_shadowRoot");
        host.create_data_property(scope, alias.into(), sr.into());
    }

    retval.set(sr.into());
}
