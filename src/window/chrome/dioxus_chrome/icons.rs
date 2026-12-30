//! Icons, drawn in the color of the text around them.

pub(super) const BACK: &str = "<path d='M19 12H5M11 6l-6 6 6 6'/>";
pub(super) const FORWARD: &str = "<path d='M5 12h14M13 6l6 6-6 6'/>";
pub(super) const RELOAD: &str = "<path d='M19.5 12a7.5 7.5 0 1 1-2.2-5.3L20 9.4M20 4.4v5h-5'/>";
pub(super) const MINUS: &str = "<path d='M5 12h14'/>";
pub(super) const PLUS: &str = "<path d='M12 5v14M5 12h14'/>";
pub(super) const CLOSE: &str = "<path d='M7 7l10 10M17 7L7 17'/>";
pub(super) const PIN: &str = "<path d='M9 4h6l-1 6 3 3.5H7L10 10zM12 13.5V20'/>";
pub(super) const SEARCH: &str = "<circle cx='11' cy='11' r='6.5'/><path d='M20 20l-4.3-4.3'/>";
pub(super) const LOCK: &str =
    "<rect x='5' y='11' width='14' height='9' rx='2'/><path d='M8 11V8a4 4 0 0 1 8 0v3'/>";
pub(super) const OPEN_LOCK: &str =
    "<rect x='5' y='11' width='14' height='9' rx='2'/><path d='M8 11V8a4 4 0 0 1 7.6-1.7'/>";
pub(super) const FILE: &str =
    "<path d='M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5'/>";

pub(super) fn svg(shape: &str) -> String {
    format!(
        "<svg viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='1.8' \
         stroke-linecap='round' stroke-linejoin='round'>{shape}</svg>"
    )
}
