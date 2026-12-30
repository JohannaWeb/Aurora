//! Form association for form-associated custom elements.
//!
//! A custom element whose definition sets `static formAssociated = true` takes
//! part in forms the way a built-in control does: it acquires a *form owner*,
//! it inherits the disabled state of an ancestor `<fieldset>`, and it is told
//! about both through the form lifecycle callbacks.
//!
//! Aurora has no built-in form controls, so this module implements only the
//! parts the custom-element lifecycle needs: resolving an element's form owner
//! and disabled state, and enqueueing `formAssociatedCallback`,
//! `formDisabledCallback` and `formResetCallback` when either changes. The
//! callbacks are enqueued as custom-element reactions, so they drain at the
//! same `[CEReactions]` boundary as `connectedCallback`.
//!
//! `formStateRestoreCallback` has no call site: it fires when a session's form
//! state is restored, and Aurora has no session history to restore from. The
//! definition still captures it, so it lands the moment that exists.

use std::rc::Rc;

use crate::dom::NodePtr;

use super::registry::NodeRegistry;
use super::tree::mutation::is_connected_to;

#[cfg(test)]
mod tests;

/// Bounds every ancestor walk, so a stale parent pointer that formed a cycle
/// cannot hang the mutation path. Mirrors the bound in `is_connected_to`.
const MAX_ANCESTOR_DEPTH: usize = 100_000;

/// Which form lifecycle callback a reaction will invoke, and with what.
///
/// The payload is scope-free — node ids and plain Rust values rather than V8
/// handles — because it is built on the mutation path, which has no V8 scope.
/// The arguments are constructed at drain time, exactly as
/// `Reaction::AttributeChanged` does with its strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormReaction {
    /// `formAssociatedCallback(form)` — the new form owner, or `null`.
    Associated { form: Option<u32> },
    /// `formDisabledCallback(disabled)`.
    Disabled { disabled: bool },
    /// `formResetCallback()`.
    Reset,
}

/// The first `<form>` in tree order whose `id` is `id`.
fn find_form_by_id(document: &NodePtr, id: &str) -> Option<NodePtr> {
    document
        .subtree()
        .find(|node| node.is_tag("form") && node.attribute("id").as_deref() == Some(id))
}

/// The element's form owner.
///
/// A `form` content attribute wins over ancestry and resolves by id against the
/// whole document — that is what lets a form-associated element live outside
/// its form's subtree. When the attribute is present but names nothing, the
/// element has *no* owner; it does not fall back to an ancestor form.
pub(crate) fn form_owner_of(document: &NodePtr, node: &NodePtr) -> Option<NodePtr> {
    // A disconnected element has no form owner: its `form` attribute cannot
    // resolve against a document it is not in.
    if !is_connected_to(document, node) {
        return None;
    }
    if let Some(id) = node.attribute("form") {
        if id.is_empty() {
            return None;
        }
        return find_form_by_id(document, &id);
    }
    let mut current = node.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let ancestor = current?;
        if ancestor.is_tag("form") {
            return Some(ancestor);
        }
        current = ancestor.parent();
    }
    None
}

/// Whether `child` is the first `<legend>` element child of `fieldset`. The
/// controls inside that legend escape the fieldset's disabled state, since it
/// is what holds the fieldset's own label and controls.
fn is_first_legend_child(fieldset: &NodePtr, child: &NodePtr) -> bool {
    fieldset
        .children()
        .iter()
        .find(|candidate| candidate.is_tag("legend"))
        .is_some_and(|first| first == child)
}

/// Whether the element is disabled: either it carries `disabled` itself, or it
/// descends from a disabled `<fieldset>` other than through that fieldset's
/// first `<legend>`.
pub(crate) fn is_actually_disabled(node: &NodePtr) -> bool {
    if node.attribute("disabled").is_some() {
        return true;
    }
    let mut child = node.clone();
    let mut current = node.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(ancestor) = current else {
            return false;
        };
        if ancestor.is_tag("fieldset")
            && ancestor.attribute("disabled").is_some()
            && !is_first_legend_child(&ancestor, &child)
        {
            return true;
        }
        current = ancestor.parent();
        child = ancestor;
    }
    false
}

/// Recompute `node`'s form owner and disabled state, enqueueing
/// `formAssociatedCallback` / `formDisabledCallback` for whichever changed.
///
/// A no-op unless `tag` names a definition that opted into form association, so
/// the ordinary insertion path pays only a registry lookup per element.
pub(crate) fn sync_form_association(
    registry: &Rc<NodeRegistry>,
    document: &NodePtr,
    node: &NodePtr,
    tag: &str,
) {
    let Some(definition) = crate::js_v8::runtime::scoped_elements::definition(registry, node, tag)
    else {
        return;
    };
    if !definition.form_associated {
        return;
    }
    let node_id = registry.register(node.clone());

    let owner = form_owner_of(document, node).map(|form| registry.register(form));
    if owner != registry.ce_registry.form_owner(node_id) {
        registry.ce_registry.set_form_owner(node_id, owner);
        if let Some(callback) = &definition.form_associated_callback {
            registry.ce_registry.enqueue_form(
                node_id,
                callback.clone(),
                FormReaction::Associated { form: owner },
            );
        }
    }

    let disabled = is_actually_disabled(node);
    if disabled != registry.ce_registry.form_disabled(node_id) {
        registry.ce_registry.set_form_disabled(node_id, disabled);
        if let Some(callback) = &definition.form_disabled_callback {
            registry.ce_registry.enqueue_form(
                node_id,
                callback.clone(),
                FormReaction::Disabled { disabled },
            );
        }
    }
}

/// Drop `node`'s form association because it is leaving the document, telling
/// it so with `formAssociatedCallback(null)`.
///
/// Called *before* the subtree is detached, like the disconnected walk, so the
/// element's stored owner is still the one it is losing.
pub(crate) fn clear_form_association(registry: &Rc<NodeRegistry>, node: &NodePtr, tag: &str) {
    let Some(definition) = crate::js_v8::runtime::scoped_elements::definition(registry, node, tag)
    else {
        return;
    };
    if !definition.form_associated {
        return;
    }
    let node_id = registry.register(node.clone());
    if registry.ce_registry.form_owner(node_id).is_none() {
        return;
    }
    registry.ce_registry.set_form_owner(node_id, None);
    if let Some(callback) = &definition.form_associated_callback {
        registry.ce_registry.enqueue_form(
            node_id,
            callback.clone(),
            FormReaction::Associated { form: None },
        );
    }
}

/// Resync form association across `root`'s subtree after a `form` or `disabled`
/// attribute changed on it.
///
/// The subtree walk is not overkill: `disabled` on a `<fieldset>` changes the
/// disabled state of every form-associated descendant, and a `form` attribute
/// appearing on a container does not, so the cheapest correct rule is to
/// recompute the subtree and let the per-element change checks decide who
/// actually gets a callback.
pub(crate) fn sync_after_attribute_change(registry: &Rc<NodeRegistry>, node: &NodePtr, name: &str) {
    if !matches!(name, "form" | "disabled") {
        return;
    }
    if !registry.native_ce_reactions.get() {
        return;
    }
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    for element in node.subtree_with_shadow_trees() {
        if let Some(tag) = element.html_name() {
            sync_form_association(registry, &document, &element, &tag);
        }
    }
}

/// Enqueue `formResetCallback` for every form-associated custom element owned
/// by `form`. Backs `form.reset()`.
pub(crate) fn enqueue_reset_reactions(registry: &Rc<NodeRegistry>, form: &NodePtr) {
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    for element in document.subtree_with_shadow_trees() {
        let Some(tag) = element.html_name() else {
            continue;
        };
        let Some(definition) =
            crate::js_v8::runtime::scoped_elements::definition(registry, &element, &tag)
        else {
            continue;
        };
        if !definition.form_associated {
            continue;
        }
        if !form_owner_of(&document, &element).is_some_and(|owner| owner == *form) {
            continue;
        }
        let node_id = registry.register(element.clone());
        if let Some(callback) = &definition.form_reset_callback {
            registry
                .ce_registry
                .enqueue_form(node_id, callback.clone(), FormReaction::Reset);
        }
    }
}
