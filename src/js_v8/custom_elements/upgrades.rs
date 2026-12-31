use std::rc::Rc;

use crate::dom::{AttributeExt, NodePtr};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::scoped_elements;

use super::definitions::{CeDefinition, CeState, is_valid_custom_element_name};
use super::invoke::{after_construct_hook, invoke_reaction};
use super::registry::Reaction;

/// Whether the JS shim has already run this element's constructor, marked by
/// `__ce_upgraded__` on the wrapper.
fn wrapper_is_already_upgraded(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    node_id: u32,
) -> bool {
    let Some(wrapper) = registry.lookup_js_wrapper(scope, node_id) else {
        return false;
    };
    let Some(key) = v8::String::new(scope, "__ce_upgraded__") else {
        return false;
    };
    wrapper
        .get(scope, key.into())
        .is_some_and(|value| value.is_true())
}

/// Sets the state, and tells the element and the rendering whether that makes
/// it `:defined`.
fn set_state(registry: &NodeRegistry, node: &NodePtr, node_id: u32, state: CeState) {
    registry.ce_registry.set_element_state(node_id, state);
    let defined = !matches!(state, CeState::Undefined | CeState::Failed);
    crate::dom::edit::set_custom_element_defined(node, defined);
    if registry.has_render_mapping(node)
        && let Some(render_document) = registry.render_document()
    {
        render_document
            .borrow_mut()
            .sync_custom_element_defined(node, defined);
    }
}

/// Run a definition's constructor over an element that already exists — the
/// back half of "upgrade an element".
///
/// The element is pushed onto the construction stack first, so the
/// `HTMLElement` constructor adopts it (via
/// `__aurora_ce_construction_stack_top_native`) instead of allocating a new
/// one — which requires a JS wrapper to already exist for `node_id`, since
/// that is what the construction stack resolves to and hands back through
/// `super()`. A throwing constructor leaves the element in `Failed`, per
/// spec, rather than propagating out and poisoning the rest of the drain.
///
/// On success, this also runs the `attributeChangedCallback` and
/// `connectedCallback` reactions the spec generates *after* the constructor
/// returns — using the element's attribute list at that point, not one
/// captured ahead of time — so the whole upgrade completes atomically before
/// this function returns.
pub(super) fn run_upgrade_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    node_id: u32,
    definition: &Rc<CeDefinition>,
    is_connected: bool,
) {
    let Some(node) = registry.lookup(node_id) else {
        return;
    };
    let already_upgraded = matches!(registry.ce_registry.element_state(node_id), CeState::Custom)
        || wrapper_is_already_upgraded(scope, registry, node_id);
    if !already_upgraded {
        set_state(registry, &node, node_id, CeState::Precustomized);
    }
    registry
        .ce_registry
        .set_definition_for_element(node_id, definition.clone());

    // Ensure a wrapper exists *before* construction: the construction stack
    // adopts by looking up this node's existing wrapper, so without one the
    // constructor would silently mint a detached element instead of
    // upgrading the real node.
    let document = registry
        .document
        .borrow()
        .clone()
        .unwrap_or_else(|| node.clone());
    let wrapper =
        crate::js_v8::node_create::create_js_node(scope, node.clone(), registry, &document);

    // When `upgrade_element_now` already constructed this element synchronously
    // (before the queued `Reaction::Upgrade` drained), construction,
    // `after_construct_hook`, and initial `attributeChangedCallback` delivery
    // have already run; only the `connectedCallback` delivery (which
    // `connectUpgraded` deferred while the reaction remained in the queue)
    // still needs to run below.
    let succeeded = if already_upgraded {
        true
    } else {
        registry.ce_registry.push_construction(node_id);
        let constructed = {
            v8::tc_scope!(let tc, scope);
            tc.set_verbose(true);
            let ctor = v8::Local::new(tc, &definition.constructor);
            // `class X extends HTMLElement { constructor() { super(); ... } }`
            // and a plain `function C() { HTMLElement.call(this); }` need
            // different invocations — this is not a stylistic choice, it is
            // forced by the language. A derived class's `this` is uninitialized
            // until `super()` runs, and `super()`'s result becomes `this` for
            // the rest of the constructor — that engine-level rebinding is
            // exactly what makes `new_instance` + construction-stack adoption
            // (PatchedHTMLElement, gated on `new.target`) work for `class`.
            // A plain function has no such mechanism: `new C()` always binds
            // `this` to its own fresh object, and nothing later in `C`'s body
            // can retarget it without an explicit `return` — which ordinary
            // ES5-adapter code has no reason to write (this codebase's own
            // fixtures don't). So for that shape, bind `this` to the real
            // element from the very first line by calling the constructor
            // directly on it instead of through `new`, exactly as the JS
            // shim's `tryUpgrade` used to (`ctor.call(el)` after an external
            // prototype swap) — construction-stack adoption still fires for
            // the nested `HTMLElement.call(this)`, but is redundant with the
            // swap already done here.
            let source: String = v8::Local::<v8::Value>::from(ctor).to_rust_string_lossy(tc);
            let is_class_style = source.starts_with("class ");
            let called = if is_class_style {
                ctor.new_instance(tc, &[]).is_some()
            } else {
                if let Some(proto_key) = v8::String::new(tc, "prototype")
                    && let Some(proto) = ctor.get(tc, proto_key.into())
                {
                    wrapper.set_prototype(tc, proto);
                }
                ctor.call(tc, wrapper.into(), &[]).is_some()
            };
            called && !tc.has_caught()
        };
        registry.ce_registry.pop_construction();
        constructed
    };

    if !succeeded {
        set_state(registry, &node, node_id, CeState::Failed);
        return;
    }
    set_state(registry, &node, node_id, CeState::Custom);

    if !already_upgraded {
        if scoped_elements::is_global(registry, &node)
            && let Some(hook) = after_construct_hook(scope)
        {
            let ctor = v8::Local::new(scope, &definition.constructor);
            let _ = hook.call(scope, wrapper.into(), &[ctor.into()]);
        }

        let attributes = node.read_attributes(<[_]>::to_vec);
        for attribute in attributes.unwrap_or_default() {
            let name = attribute.local_name();
            if !definition.observed_attributes.contains(name) {
                continue;
            }
            if let Some(callback) = &definition.attribute_changed {
                invoke_reaction(
                    scope,
                    registry,
                    wrapper,
                    node_id,
                    Reaction::AttributeChanged {
                        callback: callback.clone(),
                        name: name.to_string(),
                        old_value: None,
                        new_value: Some(attribute.value.clone()),
                        namespace: attribute.namespace().map(str::to_string),
                    },
                );
            }
        }
    }
    if is_connected {
        match &definition.connected {
            Some(callback) => invoke_reaction(
                scope,
                registry,
                wrapper,
                node_id,
                Reaction::Callback {
                    callback: callback.clone(),
                    args: Vec::new(),
                    native_connect: scoped_elements::is_global(registry, &node),
                },
            ),
            // No prototype connectedCallback to capture: the lifecycle may
            // live on a lazily-created controller, resolved here.
            None => invoke_reaction(
                scope,
                registry,
                wrapper,
                node_id,
                Reaction::DynamicConnected,
            ),
        }
    }
}

/// "Upgrade an element": classify `node` against the registry and, if a
/// definition exists, enqueue the upgrade reaction. Per spec, "try to
/// upgrade" enqueues *only* the upgrade reaction — the
/// `attributeChangedCallback`/`connectedCallback` reactions it produces are
/// generated from inside that reaction, after the constructor has run (see
/// [`run_upgrade_constructor`]), not ahead of time.
///
/// This is the entry point the native insertion path uses, replacing the JS
/// shim's `tryUpgrade`. Returns whether an upgrade was started.
pub(in crate::js_v8) fn try_upgrade_element(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    is_connected: bool,
) -> bool {
    if crate::js_v8::tree::mutation::is_inert(registry, node) {
        return false;
    }
    let Some(tag) = node.html_name() else {
        return false;
    };
    // A name that can never be customized, or one with no definition yet,
    // needs no bookkeeping: `:defined` and `ce_state_native` both fall back
    // to `Undefined`/`Uncustomized` correctly without a persisted entry, so
    // there is nothing here worth spending a registry id on.
    if !is_valid_custom_element_name(&tag) {
        return false;
    }
    let Some(definition) = scoped_elements::definition(registry, node, &tag) else {
        return false;
    };
    let node_id = registry.register(node.clone());
    if !matches!(
        registry.ce_registry.element_state(node_id),
        CeState::Undefined
    ) {
        return false;
    }
    registry
        .ce_registry
        .enqueue_upgrade(node_id, definition, is_connected);
    true
}

/// Synchronously run "upgrade an element" for a single element, outside the
/// reaction queue. The entry point `__aurora_ce_upgrade_now_native__` exposes
/// to the JS shim's `tryUpgrade`, which schedules *when* to upgrade (handling
/// all the YouTube-specific timing: pending-definition tracking, deferral
/// during active template stamping, the connect retry ladder) but no longer
/// performs construction itself.
///
/// Differs from [`try_upgrade_element`] (the insertion path's entry point,
/// which has no V8 scope and must enqueue a reaction to run at the next
/// drain) by calling [`run_upgrade_constructor`] immediately — required
/// because a synchronous `document.createElement` of an already-defined name
/// must return a fully constructed element, per spec, not one that upgrades
/// on a later microtask. Returns whether an upgrade was attempted.
pub(in crate::js_v8) fn upgrade_element_now(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
) -> bool {
    if crate::js_v8::tree::mutation::is_inert(registry, node) {
        return false;
    }
    let Some(tag) = node.html_name() else {
        return false;
    };
    if !is_valid_custom_element_name(&tag) {
        return false;
    }
    let Some(definition) = scoped_elements::definition(registry, node, &tag) else {
        return false;
    };
    let node_id = registry.register(node.clone());
    if !matches!(
        registry.ce_registry.element_state(node_id),
        CeState::Undefined
    ) {
        return false;
    }
    let is_connected = registry
        .document
        .borrow()
        .as_ref()
        .is_some_and(|document| crate::js_v8::tree::mutation::is_connected_to(document, node));
    run_upgrade_constructor(scope, registry, node_id, &definition, is_connected);
    true
}

/// The adopting steps' custom-element half: enqueue `adoptedCallback` for every
/// upgraded custom element in the adopted subtree.
///
/// Aurora is single-document today, so `old_document == new_document` for every
/// real call and this correctly enqueues nothing. It exists so the callback has
/// a defined call site once a second document (an iframe, a template document)
/// can own nodes.
#[allow(dead_code)]
pub(in crate::js_v8) fn enqueue_adopted_reactions(
    registry: &Rc<NodeRegistry>,
    root: &NodePtr,
    old_document: u32,
    new_document: u32,
) {
    if old_document == new_document {
        return;
    }
    for node in root.subtree() {
        if let Some(tag) = node.html_name() {
            let node_id = registry.register(node.clone());
            if matches!(registry.ce_registry.element_state(node_id), CeState::Custom)
                && let Some(definition) = scoped_elements::definition(registry, &node, &tag)
                && let Some(callback) = &definition.adopted
            {
                registry.ce_registry.enqueue_adopted(
                    node_id,
                    callback.clone(),
                    old_document,
                    new_document,
                );
            }
        }
    }
}
