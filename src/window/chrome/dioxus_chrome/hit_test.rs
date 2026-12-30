/// What the pointer is on in the browser's own interface. Its elements say so
/// themselves, in `data-hit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::window) enum ChromeHit {
    CloseWindow,
    MinimizeWindow,
    MaximizeWindow,
    ActivateTab(usize),
    CloseTab(usize),
    /// Make a tab an essential.
    PinTab(usize),
    Essential(usize),
    Unpin(usize),
    NewTab,
    Back,
    Forward,
    Reload,
    /// The address in the sidebar.
    Address,
    /// The panel in which an address is typed.
    AddressPanel,
}

impl ChromeHit {
    pub(super) fn parse(name: &str) -> Option<Self> {
        if let Some((kind, index)) = name.split_once(' ') {
            let index = index.parse().ok()?;
            return match kind {
                "tab" => Some(Self::ActivateTab(index)),
                "close" => Some(Self::CloseTab(index)),
                "pin" => Some(Self::PinTab(index)),
                "essential" => Some(Self::Essential(index)),
                "unpin" => Some(Self::Unpin(index)),
                _ => None,
            };
        }
        match name {
            "close-window" => Some(Self::CloseWindow),
            "minimize-window" => Some(Self::MinimizeWindow),
            "maximize-window" => Some(Self::MaximizeWindow),
            "new-tab" => Some(Self::NewTab),
            "back" => Some(Self::Back),
            "forward" => Some(Self::Forward),
            "reload" => Some(Self::Reload),
            "address" => Some(Self::Address),
            "address-panel" => Some(Self::AddressPanel),
            _ => None,
        }
    }
}
