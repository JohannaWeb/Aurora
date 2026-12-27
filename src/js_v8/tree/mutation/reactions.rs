use super::tree_ops::is_connected_to;
use crate::dom::{Node, NodePtr};
use crate::js_v8::custom_elements::{self, CeState};
use crate::js_v8::form_associated;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::scoped_elements;
use std::rc::Rc;

/// Which lifecycle callback a subtree walk enqueues.
#[derive(Clone, Copy)]
enum LifecyclePhase {
    Connected,
    Disconnected,
}

/// Native custom-element-reaction plan: for every connected custom element in a
/// subtree, enqueue a `connectedCallback` (insertion) or `disconnectedCallback`
/// (removal) reaction. The native counterpart to the shadow-including
/// inclusive-descendant walk in Ladybird's insertion/removal algorithms
/// (`LibWeb/DOM/Node.cpp:674-714`). Gated by `AURORA_NATIVE_CE_REACTIONS`; a
/// no-op when off.
///
/// For removal, call this *before* detaching the subtree so `is_connected_to`
/// still sees the elements as connected — mirroring Ladybird, which runs the
/// removing steps before the parent link is cleared.
fn enqueue_lifecycle_reactions(
    registry: &Rc<NodeRegistry>,
    roots: &[NodePtr],
    phase: LifecyclePhase,
) {
    if !registry.native_ce_reactions.get() {
        return;
    }
    let document = match registry.document.borrow().clone() {
        Some(doc) => doc,
        None => return,
    };
    // Tree-order walk: process a node, then push its children/shadow so the
    // parent's reaction enqueues before its descendants'.
    let mut stack: Vec<NodePtr> = roots.iter().rev().cloned().collect();
    while let Some(node) = stack.pop() {
        let (tag, children, shadow) = match &*node.borrow() {
            Node::Element(el) => (
                Some(el.tag_name.clone()),
                el.children.clone(),
                el.shadow_root.clone(),
            ),
            _ => (None, Vec::new(), None),
        };
        if let Some(tag) = tag
            && is_connected_to(&document, &node)
        {
            // "Try to upgrade" runs first: an element inserted before its
            // definition existed is still Undefined here, and the spec
            // upgrades it on insertion rather than waiting for script. When
            // it upgrades, it has already enqueued this element's connect
            // and attribute reactions, so the definition branch below must
            // not enqueue them a second time.
            let upgraded = matches!(phase, LifecyclePhase::Connected)
                && custom_elements::try_upgrade_element(registry, &node, true);
            if let Some(definition) =
                scoped_elements::definition(registry, &node, &tag).filter(|_| !upgraded)
            {
                match phase {
                    LifecyclePhase::Connected => {
                        let id = registry.register(node.clone());
                        if let Some(callback) = &definition.connected {
                            registry.ce_registry.enqueue_callback(
                                id,
                                callback.clone(),
                                Vec::new(),
                                scoped_elements::is_global(registry, &node),
                            );
                        } else if scoped_elements::is_global(registry, &node) {
                            // Defined, but the prototype had no
                            // connectedCallback to capture: YouTube's
                            // controller-extraction shells keep the
                            // lifecycle on `el.polymerController`.
                            // Enqueue a reaction that resolves the
                            // callback dynamically at drain time.
                            registry.ce_registry.enqueue_dynamic_connected(id);
                        }
                    }
                    LifecyclePhase::Disconnected => {
                        // Only for custom (upgraded) elements with a
                        // disconnectedCallback. Running it also marks the
                        // element disconnected, so its next connection
                        // runs connectedCallback again. Known gap: an
                        // element without a disconnectedCallback keeps
                        // the JS shim's once-only connect guard, because
                        // fragment parsing upgrades synchronously and
                        // resetting it there double-connects
                        // (connected-callbacks-html-fragment-parsing.html).
                        let id = registry.register(node.clone());
                        let custom =
                            matches!(registry.ce_registry.element_state(id), CeState::Custom);
                        if let Some(callback) = definition.disconnected.clone().filter(|_| custom) {
                            registry
                                .ce_registry
                                .enqueue_disconnected(id, Some(callback));
                        }
                    }
                }
            }
            // Form association comes last, so its reactions queue behind
            // the upgrade and connect reactions for the same element.
            match phase {
                LifecyclePhase::Connected => {
                    form_associated::sync_form_association(registry, &document, &node, &tag)
                }
                LifecyclePhase::Disconnected => {
                    form_associated::clear_form_association(registry, &node, &tag)
                }
            }
            if upgraded {
                // A freshly-upgraded element descends shadow-first. That
                // differs from the order below and looks accidental, but
                // YouTube inserts hosts that already carry an adopted
                // shadow root, so it is load-bearing for reaction order
                // there — left as-is rather than unified blind.
                for child in children.iter().rev() {
                    stack.push(child.clone());
                }
                if let Some(shadow) = shadow {
                    stack.push(shadow);
                }
                continue;
            }
        }
        if let Some(shadow) = shadow {
            stack.push(shadow);
        }
        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }
}

/// Inserting a node that already has a parent first removes it from there
/// (DOM "insert" step 7.1 / "adopt"), with the same disconnect reactions as
/// an explicit removal. Fragments are not moved themselves (their children
/// are), and a parentless node has nothing to leave.
pub(super) fn enqueue_reactions_for_move(registry: &Rc<NodeRegistry>, node: &NodePtr) {
    let is_fragment =
        matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment");
    if !is_fragment && crate::dom::parent_ptr(node).is_some() {
        enqueue_disconnected_reactions(registry, node);
    }
}

/// Enqueue `connectedCallback` reactions for a freshly-inserted subtree.
pub(super) fn enqueue_connected_reactions(registry: &Rc<NodeRegistry>, inserted: &[NodePtr]) {
    crate::js_v8::runtime::frames::connected(registry, inserted);
    enqueue_lifecycle_reactions(registry, inserted, LifecyclePhase::Connected);
}

/// Enqueue `disconnectedCallback` reactions for a subtree about to be removed.
/// Must be called *before* the subtree is detached.
pub(super) fn enqueue_disconnected_reactions(registry: &Rc<NodeRegistry>, removed: &NodePtr) {
    crate::js_v8::runtime::frame_navigation::disconnect(registry, removed);
    crate::js_v8::media_element::removing(registry, removed);
    crate::js_v8::dom_impl::focus_removing(registry, removed);
    enqueue_lifecycle_reactions(
        registry,
        std::slice::from_ref(removed),
        LifecyclePhase::Disconnected,
    );
}

/// Enqueue an `attributeChangedCallback` reaction for a single element if its
/// native definition observes `name` and has the callback. Unlike connect/
/// disconnect, this fires regardless of connectivity (it tracks upgraded custom
/// elements). Gated by `AURORA_NATIVE_CE_REACTIONS`.
pub(super) fn enqueue_attribute_changed_reaction(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    (namespace, name): (Option<&str>, &str),
    old_value: Option<String>,
    new_value: Option<String>,
) {
    if !registry.native_ce_reactions.get() {
        return;
    }
    let tag = match &*node.borrow() {
        Node::Element(el) => el.tag_name.clone(),
        _ => return,
    };
    let definition = match scoped_elements::definition(registry, node, &tag) {
        Some(definition) => definition,
        None => return,
    };
    if !definition.observed_attributes.contains(name) {
        return;
    }
    let id = registry.register(node.clone());
    if !matches!(registry.ce_registry.element_state(id), CeState::Custom) {
        return;
    }
    if let Some(callback) = &definition.attribute_changed {
        registry.ce_registry.enqueue_attribute_changed(
            id,
            callback.clone(),
            name.to_string(),
            old_value,
            new_value,
            namespace.map(str::to_string),
        );
    }
}
