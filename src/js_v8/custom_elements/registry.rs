use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::form_associated::FormReaction;

use super::definitions::{
    CeDefinition, CeState, DefineError, ElementInternalsState, is_valid_custom_element_name,
};

/// A pending custom-element reaction, mirroring Ladybird's
/// `CustomElementReaction` variants.
pub(super) enum Reaction {
    /// `connectedCallback` / `disconnectedCallback` — no arguments.
    Callback {
        callback: v8::Global<v8::Function>,
        args: Vec<v8::Global<v8::Value>>,
        /// Set only for `connectedCallback` reactions. Aurora's JS shim
        /// layers Polymer-compat orchestration (readyUpgraded, the
        /// ytd-app enable/stamp special case, `activeLifecycleHost`
        /// tracking that ShadyDOM-fragment composition depends on) around
        /// the raw callback; firing `callback` directly would skip all of
        /// that. When set, invocation calls the JS trampoline
        /// (`__aurora_ce_native_connect_trampoline__`) instead, which
        /// re-runs that orchestration and then calls the real callback
        /// itself. See `has_pending_connected_reaction`.
        native_connect: bool,
    },
    /// `disconnectedCallback`, if the definition has one. Running it also
    /// clears the JS shim's once-per-connection guard (`__ce_connected__`),
    /// so the element's next connection runs `connectedCallback` again.
    Disconnected {
        callback: Option<v8::Global<v8::Function>>,
    },
    /// `connectedCallback` for an element whose definition captured no
    /// prototype callback at define time. YouTube's controller-extraction
    /// pattern registers thin shell classes with an empty prototype; the
    /// Polymer instance that actually implements the lifecycle lives on a
    /// lazily-created `polymerController` property of the element, so there
    /// was nothing to capture when `define` ran. Resolved dynamically at
    /// drain time: if the element's wrapper exposes a distinct
    /// `polymerController` object with a callable `connectedCallback`, invoke
    /// it with the controller as `this`; otherwise do nothing — the JS shim's
    /// upgrade path owns such elements exactly as it did before native
    /// reactions existed.
    DynamicConnected,
    /// `attributeChangedCallback(name, oldValue, newValue, namespace)`. The
    /// string values are held as Rust strings and converted to V8 at drain time,
    /// since the mutation path that enqueues has no V8 scope.
    AttributeChanged {
        callback: v8::Global<v8::Function>,
        name: String,
        old_value: Option<String>,
        new_value: Option<String>,
        namespace: Option<String>,
    },
    /// `adoptedCallback(oldDocument, newDocument)`, enqueued by the adopting
    /// steps when an element moves between documents. Unreachable while Aurora
    /// is single-document; see [`super::enqueue_adopted_reactions`].
    #[allow(dead_code)]
    Adopted {
        callback: v8::Global<v8::Function>,
        old_document: u32,
        new_document: u32,
    },
    /// The "upgrade reaction" — run the definition's constructor over an
    /// already-created element. Distinct from a callback reaction because it
    /// drives the construction stack rather than invoking a method.
    ///
    /// `is_connected` carries whether the element was connected at the time
    /// "try to upgrade" ran, so a successful construction knows whether to
    /// follow up with a `connectedCallback` reaction. Per spec, the
    /// attributeChanged/connected reactions this produces are generated
    /// *after* the constructor returns, from the element's own attribute
    /// list at that point — not captured ahead of time.
    Upgrade {
        definition: Rc<CeDefinition>,
        is_connected: bool,
    },
    /// One of the form lifecycle callbacks. The payload is scope-free (see
    /// [`FormReaction`]) because form association is recomputed on the mutation
    /// path, which has no V8 scope; the arguments are built at drain time.
    Form {
        callback: v8::Global<v8::Function>,
        payload: FormReaction,
    },
}

/// Native mirror of the JS custom-element registry plus the reaction queue
/// machinery. Definitions map name → definition; reactions are queued per
/// element id and drained at the microtask checkpoint, the way Ladybird's
/// element queue + backup element queue work.
#[derive(Default)]
pub(crate) struct CeRegistry {
    definitions: RefCell<BTreeMap<String, Rc<CeDefinition>>>,
    /// Per-element FIFO of pending reactions (keyed by node id).
    pub(super) reaction_queues: RefCell<BTreeMap<u32, VecDeque<Reaction>>>,
    /// The backup element queue: element ids with pending reactions, in order.
    pub(super) backup_queue: RefCell<Vec<u32>>,
    /// The custom element reactions stack: a stack of element queues (for synchronous CEReactions boundaries).
    pub(super) element_queue_stack: RefCell<Vec<Vec<u32>>>,
    /// Per-element custom element state. Absent means the element has not been
    /// classified yet; [`CeRegistry::element_state`] resolves that to
    /// `Undefined`.
    element_states: RefCell<BTreeMap<u32, CeState>>,
    /// The definition each upgraded element was upgraded with.
    element_definitions: RefCell<BTreeMap<u32, Rc<CeDefinition>>>,
    /// Pending `customElements.whenDefined(name)` resolvers, by name.
    when_defined: RefCell<BTreeMap<String, v8::Global<v8::PromiseResolver>>>,
    /// The construction stack, per the HTML spec: elements currently being
    /// upgraded. The `HTMLElement` constructor pops from here instead of
    /// allocating a fresh element.
    construction_stack: RefCell<Vec<u32>>,
    /// Set while `define` is running, so a constructor that re-enters `define`
    /// is rejected rather than corrupting the registry.
    definition_is_running: Cell<bool>,
    /// True while Aurora's bootstrap polyfills run. Definitions registered in
    /// this window are provisional.
    bootstrap_phase: Cell<bool>,
    /// `ElementInternals` state for form-associated custom elements, by node id.
    pub(super) element_internals: RefCell<BTreeMap<u32, ElementInternalsState>>,
    /// The form owner last computed for each form-associated custom element.
    /// Absent means "no owner", so an element acquiring its first form is a
    /// change and fires `formAssociatedCallback`.
    pub(super) form_owners: RefCell<BTreeMap<u32, u32>>,
    /// The disabled state last computed for each form-associated custom
    /// element. Absent means enabled.
    pub(super) form_disabled: RefCell<BTreeMap<u32, bool>>,
}

impl CeRegistry {
    /// Record (or replace) a definition. A redefinition of the same name keeps
    /// the latest constructor, matching the JS shim's `ensureDefinitionMetadata`
    /// which overwrites `existing.ctor`.
    pub(crate) fn define(&self, definition: CeDefinition) {
        self.definitions
            .borrow_mut()
            .insert(definition.name.clone(), Rc::new(definition));
    }

    /// Validate a `customElements.define(name, ctor)` call, per the spec's
    /// checks: valid name, name not already in use, constructor not already
    /// registered, and no re-entrant definition. `Ok` means the caller may
    /// proceed to [`Self::define`].
    pub(crate) fn validate_define(
        &self,
        scope: &mut v8::PinScope<'_, '_>,
        name: &str,
        constructor: &v8::Global<v8::Function>,
    ) -> Result<(), DefineError> {
        if !is_valid_custom_element_name(name) {
            return Err(DefineError::InvalidName);
        }
        // A provisional definition is one of Aurora's own bootstrap fallbacks;
        // page script legitimately replaces it.
        if let Some(existing) = self.definitions.borrow().get(name)
            && !existing.provisional
        {
            return Err(DefineError::NameInUse);
        }
        let incoming = v8::Local::new(scope, constructor);
        let clash = self.definitions.borrow().values().any(|existing| {
            if existing.provisional || existing.name == name {
                return false;
            }
            let existing = v8::Local::new(scope, &existing.constructor);
            existing == incoming
        });
        if clash {
            return Err(DefineError::ConstructorInUse);
        }
        Ok(())
    }

    /// Whether the engine's own bootstrap polyfills are still running.
    pub(crate) fn bootstrap_phase(&self) -> bool {
        self.bootstrap_phase.get()
    }

    pub(crate) fn set_bootstrap_phase(&self, active: bool) {
        self.bootstrap_phase.set(active);
    }

    /// Whether a definition is currently being processed (the spec's "element
    /// definition is running" flag).
    pub(crate) fn definition_is_running(&self) -> bool {
        self.definition_is_running.get()
    }

    pub(crate) fn set_definition_is_running(&self, running: bool) {
        self.definition_is_running.set(running);
    }

    /// The state of `node_id`, defaulting to `Undefined`.
    pub(crate) fn element_state(&self, node_id: u32) -> CeState {
        self.element_states
            .borrow()
            .get(&node_id)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn set_element_state(&self, node_id: u32, state: CeState) {
        self.element_states.borrow_mut().insert(node_id, state);
    }

    /// Set the state and mirror the `:defined` bit onto the element itself, so
    /// the selector matcher can answer without reaching into the registry.
    pub(crate) fn set_element_state_on(&self, node: &NodePtr, node_id: u32, state: CeState) {
        self.set_element_state(node_id, state);
        let defined = !matches!(state, CeState::Undefined | CeState::Failed);
        if let Node::Element(el) = &mut *node.borrow_mut() {
            el.custom_element_defined = defined;
        }
    }

    /// The definition an element was upgraded with, if any.
    #[allow(dead_code)]
    pub(crate) fn definition_for_element(&self, node_id: u32) -> Option<Rc<CeDefinition>> {
        self.element_definitions.borrow().get(&node_id).cloned()
    }

    pub(crate) fn set_definition_for_element(&self, node_id: u32, definition: Rc<CeDefinition>) {
        self.element_definitions
            .borrow_mut()
            .insert(node_id, definition);
    }

    pub(crate) fn name_for(
        &self,
        scope: &mut v8::PinScope<'_, '_>,
        ctor: v8::Local<v8::Function>,
    ) -> Option<String> {
        self.definitions.borrow().iter().find_map(|(name, def)| {
            (v8::Local::new(scope, &def.constructor) == ctor).then(|| name.clone())
        })
    }

    /// The HTML promise map has one pending promise per name.
    pub(crate) fn pending_definition(&self, name: &str) -> Option<v8::Global<v8::PromiseResolver>> {
        self.when_defined.borrow().get(name).cloned()
    }

    pub(crate) fn push_when_defined(&self, name: &str, resolver: v8::Global<v8::PromiseResolver>) {
        self.when_defined
            .borrow_mut()
            .insert(name.to_string(), resolver);
    }

    pub(crate) fn take_when_defined(&self, name: &str) -> Option<v8::Global<v8::PromiseResolver>> {
        self.when_defined.borrow_mut().remove(name)
    }

    /// Push an element onto the construction stack ahead of running its
    /// constructor.
    pub(crate) fn push_construction(&self, node_id: u32) {
        self.construction_stack.borrow_mut().push(node_id);
    }

    pub(crate) fn pop_construction(&self) -> Option<u32> {
        self.construction_stack.borrow_mut().pop()
    }

    /// The element the running constructor should adopt rather than allocating
    /// a new one. This is what makes `super()` inside an upgrade return the
    /// element being upgraded.
    pub(crate) fn construction_stack_top(&self) -> Option<u32> {
        self.construction_stack.borrow().last().copied()
    }

    /// Look up a definition by tag name.
    pub(crate) fn lookup(&self, name: &str) -> Option<Rc<CeDefinition>> {
        self.definitions.borrow().get(name).cloned()
    }

    /// Whether a tag name has a native definition.
    pub(crate) fn is_defined(&self, name: &str) -> bool {
        self.definitions.borrow().contains_key(name)
    }

    /// Number of registered definitions (used by tests).
    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.definitions.borrow().len()
    }

    /// Release all held V8 global handles ahead of isolate teardown.
    pub(crate) fn clear_v8_handles(&self) {
        self.definitions.borrow_mut().clear();
        self.reaction_queues.borrow_mut().clear();
        self.element_definitions.borrow_mut().clear();
        self.when_defined.borrow_mut().clear();
    }
}
