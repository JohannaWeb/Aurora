#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ElementData {
    pub tag_name: String,
    pub attributes: crate::dom::Attributes,
    /// Mirrors `ElementNode::custom_element_defined` for the `:defined`
    /// selector. Non-custom elements are always defined, so `false` here only
    /// means "a custom element that has not upgraded".
    pub custom_element_defined: bool,
}
