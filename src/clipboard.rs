//! The clipboard. A window uses the system's; without one, pages have a
//! clipboard of their own, so that a test or a screenshot can neither read
//! nor change what the user copied.

use std::cell::RefCell;

enum Clipboard {
    Own(String),
    System(Box<arboard::Clipboard>),
}

thread_local! {
    static CLIPBOARD: RefCell<Clipboard> = const { RefCell::new(Clipboard::Own(String::new())) };
}

/// Uses the system's clipboard from now on, on this thread.
pub(crate) fn use_system() {
    match arboard::Clipboard::new() {
        Ok(system) => CLIPBOARD.set(Clipboard::System(Box::new(system))),
        Err(error) => log::warn!("no system clipboard: {error}"),
    }
}

/// The text on the clipboard, if there is text.
pub(crate) fn read_text() -> Option<String> {
    CLIPBOARD
        .with_borrow_mut(|clipboard| match clipboard {
            Clipboard::Own(text) => Some(text.clone()),
            Clipboard::System(system) => system.get_text().ok(),
        })
        .filter(|text| !text.is_empty())
}

pub(crate) fn write_text(text: String) {
    CLIPBOARD.with_borrow_mut(|clipboard| match clipboard {
        Clipboard::Own(own) => *own = text,
        Clipboard::System(system) => {
            if let Err(error) = system.set_text(text) {
                log::warn!("can't write to the clipboard: {error}");
            }
        }
    });
}
