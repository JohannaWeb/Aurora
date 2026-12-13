//! Native custom-element registry and reaction queue.
//!
//! Phases 1–2 of the native custom-element-reaction plan
//! (`docs/NATIVE_CUSTOM_ELEMENTS_PLAN.md`). Phase 1 mirrors each
//! `customElements.define(name, ctor)` call into a native registry so the
//! definition (constructor + lifecycle callbacks + observed attributes) lives in
//! Rust, the way Ladybird's `CustomElementRegistry` does. Phase 2 adds the
//! reaction queue: insertion enqueues `connectedCallback` reactions which drain
//! at the microtask checkpoint, mirroring Ladybird's element queue + backup
//! element queue.
//!
//! The lifecycle callbacks stay as JS functions (`v8::Global<v8::Function>`),
//! exactly as Ladybird keeps them `WebIDL::CallbackType` — only the registry,
//! queue, and scheduling are native.

mod definitions;
mod form_state;
mod guards;
mod invoke;
mod queues;
mod registry;
#[cfg(test)]
mod tests;
mod upgrades;

pub(crate) use definitions::{CeDefinition, CeState, is_valid_custom_element_name};
pub(crate) use guards::CeReactionsGuard;
pub(super) use invoke::drain_reactions;
pub(crate) use registry::CeRegistry;
#[allow(unused_imports)]
pub(super) use upgrades::enqueue_adopted_reactions;
pub(super) use upgrades::{try_upgrade_element, upgrade_element_now};
