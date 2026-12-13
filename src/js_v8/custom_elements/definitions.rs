use std::collections::HashSet;

/// Custom element state, per the HTML spec's element lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CeState {
    /// No definition yet, but the name is a valid custom element name.
    #[default]
    Undefined,
    /// The name can never be customized (no hyphen, or a built-in).
    Uncustomized,
    /// Upgrade has started: the definition is known and reactions may be
    /// enqueued, but the constructor has not finished.
    Precustomized,
    /// Fully upgraded.
    Custom,
    /// The constructor threw, or produced a non-conforming element.
    Failed,
}

/// The reserved names that look like custom element names but are not, per
/// the HTML spec's "valid custom element name".
pub(super) const RESERVED_ELEMENT_NAMES: [&str; 8] = [
    "annotation-xml",
    "color-profile",
    "font-face",
    "font-face-src",
    "font-face-uri",
    "font-face-format",
    "font-face-name",
    "missing-glyph",
];

/// `PCENChar`, the character production a custom element name is built from.
fn is_pcen_char(c: char) -> bool {
    matches!(c,
        '-' | '.' | '_' | '0'..='9' | 'a'..='z'
        | '\u{B7}'
        | '\u{C0}'..='\u{D6}'
        | '\u{D8}'..='\u{F6}'
        | '\u{F8}'..='\u{37D}'
        | '\u{37F}'..='\u{1FFF}'
        | '\u{200C}'..='\u{200D}'
        | '\u{203F}'..='\u{2040}'
        | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}'
        | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}'
        | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}

/// Whether `name` is a valid custom element name: starts with an ASCII
/// lowercase letter, contains a hyphen, is built only from `PCENChar`, and is
/// not one of the reserved names.
pub(crate) fn is_valid_custom_element_name(name: &str) -> bool {
    if RESERVED_ELEMENT_NAMES.contains(&name) {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let mut has_hyphen = false;
    for c in chars {
        if c == '-' {
            has_hyphen = true;
        }
        if c.is_ascii_uppercase() || !is_pcen_char(c) {
            return false;
        }
    }
    has_hyphen
}

/// The submission value and validity an `ElementInternals` holds for a
/// form-associated custom element.
#[derive(Default)]
pub(crate) struct ElementInternalsState {
    pub(crate) value: Option<String>,
    pub(crate) valid: bool,
    pub(crate) validation_message: String,
}

/// Why a `customElements.define` call was rejected. Maps to the DOMException
/// the caller must throw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefineError {
    /// The name is not a valid custom element name.
    InvalidName,
    /// The name is already defined.
    NameInUse,
    /// The constructor is already registered under another name.
    ConstructorInUse,
}

impl DefineError {
    /// The DOMException name the spec requires for this rejection.
    pub(crate) fn exception_name(self) -> &'static str {
        match self {
            DefineError::InvalidName => "SyntaxError",
            DefineError::NameInUse | DefineError::ConstructorInUse => "NotSupportedError",
        }
    }

    pub(crate) fn message(self, name: &str) -> String {
        match self {
            DefineError::InvalidName => {
                format!("'{name}' is not a valid custom element name")
            }
            DefineError::NameInUse => {
                format!("the name '{name}' has already been defined")
            }
            DefineError::ConstructorInUse => {
                "this constructor has already been registered".to_string()
            }
        }
    }
}

/// A registered custom-element definition.
///
/// Holds V8 global handles to the constructor and lifecycle callbacks so they
/// survive across turns. These are dropped when the owning [`super::CeRegistry`] (and
/// thus the `NodeRegistry`) is dropped, which happens before the isolate.
pub(crate) struct CeDefinition {
    pub(crate) name: String,
    pub(crate) constructor: v8::Global<v8::Function>,
    pub(crate) connected: Option<v8::Global<v8::Function>>,
    pub(crate) disconnected: Option<v8::Global<v8::Function>>,
    pub(crate) adopted: Option<v8::Global<v8::Function>>,
    pub(crate) attribute_changed: Option<v8::Global<v8::Function>>,
    pub(crate) observed_attributes: HashSet<String>,
    /// `static formAssociated = true` — makes the element form-associated and
    /// enables the four form lifecycle callbacks.
    pub(crate) form_associated: bool,
    /// Dispatched by [`crate::js_v8::form_associated`] as the element's form owner,
    /// disabled state, and owning form's reset drive them.
    pub(crate) form_associated_callback: Option<v8::Global<v8::Function>>,
    pub(crate) form_disabled_callback: Option<v8::Global<v8::Function>>,
    pub(crate) form_reset_callback: Option<v8::Global<v8::Function>>,
    /// Captured but never dispatched: this fires when a session's saved form
    /// state is restored, and Aurora has no session history to restore from.
    /// The call site lands with one.
    #[allow(dead_code)]
    pub(crate) form_state_restore_callback: Option<v8::Global<v8::Function>>,
    /// Registered by Aurora's own bootstrap polyfills rather than page script.
    /// A provisional definition is a fallback: real page script may define the
    /// same name, and that replaces it instead of raising `NotSupportedError`.
    pub(crate) provisional: bool,
}
