use super::definitions::ElementInternalsState;
use super::registry::CeRegistry;

impl CeRegistry {
    /// Whether `node_id` has already had `attachInternals()` called on it.
    pub(crate) fn has_element_internals(&self, node_id: u32) -> bool {
        self.element_internals.borrow().contains_key(&node_id)
    }

    /// Create the `ElementInternals` record for `node_id`.
    pub(crate) fn create_element_internals(&self, node_id: u32) {
        self.element_internals.borrow_mut().insert(
            node_id,
            ElementInternalsState {
                value: None,
                valid: true,
                validation_message: String::new(),
            },
        );
    }

    /// Record the element's submission value (`internals.setFormValue`).
    pub(crate) fn set_form_value(&self, node_id: u32, value: Option<String>) {
        if let Some(state) = self.element_internals.borrow_mut().get_mut(&node_id) {
            state.value = value;
        }
    }

    /// Record validity (`internals.setValidity`).
    pub(crate) fn set_validity(&self, node_id: u32, valid: bool, message: String) {
        if let Some(state) = self.element_internals.borrow_mut().get_mut(&node_id) {
            state.valid = valid;
            state.validation_message = message;
        }
    }

    /// Whether the element currently satisfies its constraints.
    pub(crate) fn is_valid(&self, node_id: u32) -> bool {
        self.element_internals
            .borrow()
            .get(&node_id)
            .is_none_or(|state| state.valid)
    }

    /// The element's current validation message.
    pub(crate) fn validation_message(&self, node_id: u32) -> String {
        self.element_internals
            .borrow()
            .get(&node_id)
            .map(|state| state.validation_message.clone())
            .unwrap_or_default()
    }

    /// The form owner last computed for `node_id`, if it had one.
    pub(crate) fn form_owner(&self, node_id: u32) -> Option<u32> {
        self.form_owners.borrow().get(&node_id).copied()
    }

    pub(crate) fn set_form_owner(&self, node_id: u32, owner: Option<u32>) {
        match owner {
            Some(owner) => {
                self.form_owners.borrow_mut().insert(node_id, owner);
            }
            None => {
                self.form_owners.borrow_mut().remove(&node_id);
            }
        }
    }

    /// The disabled state last computed for `node_id`; enabled by default.
    pub(crate) fn form_disabled(&self, node_id: u32) -> bool {
        self.form_disabled
            .borrow()
            .get(&node_id)
            .copied()
            .unwrap_or(false)
    }

    pub(crate) fn set_form_disabled(&self, node_id: u32, disabled: bool) {
        self.form_disabled.borrow_mut().insert(node_id, disabled);
    }

    /// Whether the element's definition opted into form association.
    pub(crate) fn is_form_associated(&self, name: &str) -> bool {
        self.lookup(name)
            .is_some_and(|definition| definition.form_associated)
    }
}
