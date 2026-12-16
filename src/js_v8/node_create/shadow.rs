use crate::dom::ShadowTreeBackend;
use crate::js_v8::tree::mutation;

use super::create_js_node;
use super::identity::{this_node, v8_str};

pub(super) fn attach_shadow(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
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
    // Upgraded elements inherit ShadyDOM's getter-only `__shady_shadowRoot`
    // accessor via the patched constructor-stub prototypes, which makes plain
    // [[Set]] a silent no-op. Define own data properties to bypass it.
    if mode == "open" {
        let shadow_root_key = v8_str(scope, "shadowRoot");
        host.create_data_property(scope, shadow_root_key.into(), sr.into());
    }
    let shady_shadow_root_key = v8_str(scope, "__shady_shadowRoot");
    host.create_data_property(scope, shady_shadow_root_key.into(), sr.into());

    retval.set(sr.into());
}
