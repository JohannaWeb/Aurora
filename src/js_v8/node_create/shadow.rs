use crate::dom::ShadowTreeBackend;
use crate::js_v8::tree::mutation;

use super::create_js_node;
use super::identity::{private_key, this_interface, v8_str};

const OPEN_ROOT: &str = "aurora.openShadowRoot";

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

    let opts = args
        .get(0)
        .to_object(scope)
        .filter(|_| args.get(0).is_object());
    let mode = opts
        .and_then(|opts| {
            opts.get(scope, v8_str(scope, "mode").into())
                .filter(|v| v.is_string())
                .map(|v| v.to_rust_string_lossy(scope))
        })
        .unwrap_or_else(|| "open".to_string());

    if matches!(&*node_data.node.borrow(), crate::dom::Node::Element(el) if el.shadow_root.is_some())
    {
        crate::js_v8::dom_exception::throw_dom_exception(
            scope,
            "NotSupportedError",
            "The host already has a shadow root",
        );
        return;
    }
    let shadow_root = crate::dom::SyntheticShadowTreeBackend.attach_shadow(&node_data.node, &mode);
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
    sr.set(
        scope,
        v8_str(scope, "mode").into(),
        v8_str(scope, &mode).into(),
    );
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
