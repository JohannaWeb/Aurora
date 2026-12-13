//! A tab's session history across documents
//! <https://html.spec.whatwg.org/multipage/document-sequences.html#tn-session-history-entries>.
//!
//! There is one entry per document the tab loaded. A document's own entries
//! (`pushState`, fragments) live in its runtime (v8_post.js) and are lost
//! when it unloads: there is no back/forward cache, so traversing back to a
//! document loads its URL again.

#[derive(Debug, Clone, PartialEq)]
pub(super) struct HistoryEntry {
    pub(super) url: String,
    pub(super) scroll_y: f64,
}

#[derive(Debug, Default)]
pub(super) struct SessionHistory {
    entries: Vec<HistoryEntry>,
    index: usize,
}

impl SessionHistory {
    pub(super) fn new(url: Option<&str>) -> Self {
        Self {
            entries: url
                .map(|url| HistoryEntry {
                    url: url.to_string(),
                    scroll_y: 0.0,
                })
                .into_iter()
                .collect(),
            index: 0,
        }
    }

    /// Leaving the current document: remember where it was (its URL may have
    /// changed through `pushState`) and how far it was scrolled.
    pub(super) fn save_current(&mut self, url: Option<String>, scroll_y: f64) {
        if let Some(entry) = self.entries.get_mut(self.index) {
            if let Some(url) = url {
                entry.url = url;
            }
            entry.scroll_y = scroll_y;
        }
    }

    /// The current document added an entry of its own, which dropped all
    /// but `keep` of the entries after it.
    pub(super) fn keep_forward(&mut self, keep: usize) {
        self.entries.truncate(self.index + 1 + keep);
    }

    /// A new navigation: drop the forward entries and add one for `url`.
    pub(super) fn push(&mut self, url: &str) {
        if self.entries.is_empty() {
            self.index = 0;
        } else {
            self.entries.truncate(self.index + 1);
            self.index += 1;
        }
        self.entries.push(HistoryEntry {
            url: url.to_string(),
            scroll_y: 0.0,
        });
    }

    /// Move by `delta` documents; `None` when that leaves the history.
    pub(super) fn traverse(&mut self, delta: i32) -> Option<&HistoryEntry> {
        let target = self.index.checked_add_signed(delta as isize)?;
        if delta == 0 || target >= self.entries.len() {
            return None;
        }
        self.index = target;
        self.entries.get(target)
    }

    /// Entries before and after the current document's.
    pub(super) fn around(&self) -> (usize, usize) {
        (
            self.index,
            self.entries.len().saturating_sub(self.index + 1),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_truncates_forward_entries_and_traverse_stays_in_bounds() {
        let mut history = SessionHistory::new(Some("https://a/"));
        history.push("https://b/");
        history.push("https://c/");
        assert_eq!(history.around(), (2, 0));

        history.save_current(Some("https://c/pushed".into()), 40.0);
        assert_eq!(
            history.traverse(-2).map(|e| e.url.as_str()),
            Some("https://a/")
        );
        assert_eq!(history.around(), (0, 2));
        assert_eq!(history.traverse(-1), None);
        assert_eq!(history.traverse(3), None);
        assert_eq!(
            history.traverse(2),
            Some(&HistoryEntry {
                url: "https://c/pushed".into(),
                scroll_y: 40.0
            })
        );

        history.traverse(-1);
        history.push("https://d/");
        assert_eq!(history.around(), (2, 0));
        assert_eq!(
            history.traverse(-1).map(|e| e.url.as_str()),
            Some("https://b/")
        );
    }

    #[test]
    fn a_blank_tab_starts_empty() {
        let mut history = SessionHistory::new(None);
        assert_eq!(history.around(), (0, 0));
        assert_eq!(history.traverse(-1), None);
        history.push("https://a/");
        assert_eq!(history.around(), (0, 0));
    }
}
