use std::collections::VecDeque;
use std::rc::Rc;

use crate::js_v8::form_associated::FormReaction;
use crate::js_v8::registry::NodeRegistry;

use super::definitions::CeDefinition;
use super::invoke::invoke_reaction;
use super::registry::{CeRegistry, Reaction};

impl CeRegistry {
    /// Helper to push a node id to the appropriate queue (current active boundary, or backup).
    fn enqueue_element_id(&self, node_id: u32) {
        let mut stack = self.element_queue_stack.borrow_mut();
        if let Some(current_queue) = stack.last_mut() {
            current_queue.push(node_id);
        } else {
            self.backup_queue.borrow_mut().push(node_id);
        }
    }

    /// Enqueue a callback reaction for `node_id` (Ladybird's "enqueue a custom
    /// element callback reaction" + "enqueue an element on the appropriate
    /// element queue", collapsed to the backup queue for now).
    pub(crate) fn enqueue_callback(
        &self,
        node_id: u32,
        callback: v8::Global<v8::Function>,
        args: Vec<v8::Global<v8::Value>>,
        native_connect: bool,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::Callback {
                callback,
                args,
                native_connect,
            });
        self.enqueue_element_id(node_id);
    }

    /// Enqueue a disconnect reaction for `node_id` (see
    /// [`Reaction::Disconnected`]).
    pub(crate) fn enqueue_disconnected(
        &self,
        node_id: u32,
        callback: Option<v8::Global<v8::Function>>,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::Disconnected { callback });
        self.enqueue_element_id(node_id);
    }

    /// Enqueue a dynamically-resolved `connectedCallback` reaction for
    /// `node_id` (see [`Reaction::DynamicConnected`]). Used when the element's
    /// tag has a native definition but that definition captured no
    /// `connectedCallback` from the constructor's prototype.
    pub(crate) fn enqueue_dynamic_connected(&self, node_id: u32) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::DynamicConnected);
        self.enqueue_element_id(node_id);
    }

    /// Enqueue an `attributeChangedCallback` reaction for `node_id`. The
    /// observed-attribute filtering is the caller's responsibility (it has the
    /// definition in hand).
    pub(crate) fn enqueue_attribute_changed(
        &self,
        node_id: u32,
        callback: v8::Global<v8::Function>,
        name: String,
        old_value: Option<String>,
        new_value: Option<String>,
        namespace: Option<String>,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::AttributeChanged {
                callback,
                name,
                old_value,
                new_value,
                namespace,
            });
        self.enqueue_element_id(node_id);
    }

    /// Enqueue an `adoptedCallback(oldDocument, newDocument)` reaction.
    #[allow(dead_code)]
    pub(crate) fn enqueue_adopted(
        &self,
        node_id: u32,
        callback: v8::Global<v8::Function>,
        old_document: u32,
        new_document: u32,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::Adopted {
                callback,
                old_document,
                new_document,
            });
        self.enqueue_element_id(node_id);
    }

    /// Enqueue an upgrade reaction, which runs the definition's constructor
    /// over `node_id` when the queue drains.
    pub(crate) fn enqueue_upgrade(
        &self,
        node_id: u32,
        definition: Rc<CeDefinition>,
        is_connected: bool,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::Upgrade {
                definition,
                is_connected,
            });
        self.enqueue_element_id(node_id);
    }

    /// Enqueue a form lifecycle callback. See [`crate::js_v8::form_associated`] for
    /// the call sites that decide when each one fires.
    pub(crate) fn enqueue_form(
        &self,
        node_id: u32,
        callback: v8::Global<v8::Function>,
        payload: FormReaction,
    ) {
        self.reaction_queues
            .borrow_mut()
            .entry(node_id)
            .or_default()
            .push_back(Reaction::Form { callback, payload });
        self.enqueue_element_id(node_id);
    }

    /// Push a new element queue onto the reactions stack for a `[CEReactions]` boundary.
    pub(crate) fn push_reactions_stack(&self) {
        self.element_queue_stack.borrow_mut().push(Vec::new());
    }

    /// Pop the element queue from the reactions stack and invoke custom element reactions in it.
    pub(crate) fn pop_and_restore_reactions_stack(
        &self,
        scope: &mut v8::PinScope<'_, '_>,
        registry: &Rc<NodeRegistry>,
    ) {
        let queue = self
            .element_queue_stack
            .borrow_mut()
            .pop()
            .unwrap_or_default();
        if !queue.is_empty() {
            self.invoke_reactions_in_queue(scope, registry, queue);
        }
    }

    /// Invoke reactions for all element IDs in a given queue.
    pub(crate) fn invoke_reactions_in_queue(
        &self,
        scope: &mut v8::PinScope<'_, '_>,
        registry: &Rc<NodeRegistry>,
        queue: Vec<u32>,
    ) {
        for node_id in queue {
            let reactions = match self.take_reactions(node_id) {
                Some(reactions) => reactions,
                None => continue,
            };
            // `this` is the element's JS wrapper, creating one on demand if
            // a reaction was enqueued for a cloned or parser-created descendant
            // before script first accessed it directly.
            let recv = match registry.lookup_js_wrapper(scope, node_id) {
                Some(wrapper) => wrapper,
                None => {
                    let Some(node) = registry.lookup(node_id) else {
                        continue;
                    };
                    let document = registry
                        .document
                        .borrow()
                        .clone()
                        .unwrap_or_else(|| node.clone());
                    crate::js_v8::node_create::create_js_node(scope, node, registry, &document)
                }
            };
            for reaction in reactions {
                invoke_reaction(scope, registry, recv, node_id, reaction);
            }
        }
    }

    /// Whether any reactions are queued.
    pub(crate) fn has_pending_reactions(&self) -> bool {
        !self.backup_queue.borrow().is_empty()
    }

    /// Whether `node_id` currently has a `connectedCallback` reaction queued
    /// (enqueued but not yet drained). Used by the JS shim's upgrade path
    /// (`connectUpgraded`) to decide whether the native insertion path already
    /// enqueued `connectedCallback` for this element — if so, the JS shim must
    /// not also call it directly, since the queued reaction will fire when the
    /// current `[CEReactions]` boundary (or the microtask checkpoint) drains.
    /// When none is queued (e.g. the element was upgraded out-of-band, via a
    /// detached-fragment composition rather than a real native mutation call),
    /// the JS shim falls back to calling `connectedCallback` itself, exactly as
    /// it did before native reactions existed. Only `native_connect` reactions
    /// (and their dynamically-resolved [`Reaction::DynamicConnected`]
    /// counterpart) count: an element can hold a queued
    /// `attributeChangedCallback` or `disconnectedCallback` without any connect
    /// pending, and deferring on those would wait for a trampoline call that
    /// never comes.
    pub(crate) fn has_pending_connected_reaction(&self, node_id: u32) -> bool {
        self.reaction_queues
            .borrow()
            .get(&node_id)
            .is_some_and(|queue| {
                queue.iter().any(|reaction| {
                    matches!(
                        reaction,
                        Reaction::Callback {
                            native_connect: true,
                            ..
                        } | Reaction::DynamicConnected
                    ) ||
                    // A queued upgrade that started out connected will itself
                    // enqueue (and, since it runs synchronously, immediately
                    // deliver) a connect reaction once its constructor
                    // succeeds — see `run_upgrade_constructor`. Treat it the
                    // same as a directly-queued connect so the JS shim still
                    // defers to native instead of firing connectedCallback
                    // itself ahead of the constructor.
                    matches!(reaction, Reaction::Upgrade { is_connected: true, .. })
                })
            })
    }

    /// Take the current backup queue, leaving it empty.
    pub(super) fn take_backup_queue(&self) -> Vec<u32> {
        std::mem::take(&mut *self.backup_queue.borrow_mut())
    }

    /// Take (remove) the reaction queue for one element.
    fn take_reactions(&self, node_id: u32) -> Option<VecDeque<Reaction>> {
        self.reaction_queues.borrow_mut().remove(&node_id)
    }
}
