use super::WindowInput;

impl WindowInput {
    /// The URL the address bar shows: the document's, which `pushState` and
    /// fragment navigations change, else the URL it was loaded from.
    pub(in crate::window) fn display_url(&self) -> String {
        self.runtime
            .as_ref()
            .and_then(|runtime| runtime.document_url())
            .or_else(|| self.base_url.clone())
            .unwrap_or_else(|| "aurora://local".to_string())
    }

    /// The page's address to edit; there is none in a new tab.
    pub(in crate::window) fn address(&self) -> String {
        if self.is_new_tab() {
            return String::new();
        }
        self.display_url()
    }

    /// Navigates synchronously to `url` by fetching HTML and committing it on
    /// the owning thread. Interactive window navigation uses the non-blocking
    /// fetch path in `AuroraApp::load` and calls [`Self::commit_html`] once bytes
    /// arrive.
    #[allow(dead_code)]
    pub fn navigate_to(&mut self, url: &str) {
        println!("Navigating to URL: {}", url);
        let page = match crate::fetch::fetch_document(url, &self.identity) {
            Ok(page) => page,
            Err(e) => {
                eprintln!("Failed to navigate to {}: {}", url, e);
                return;
            }
        };
        self.commit_html(&page.url, &page.html, crate::window::Insets::BROWSER);
    }

    /// Commit already-fetched HTML on the DOM/isolate thread using the shared
    /// document builder so startup and navigation follow one exact pipeline.
    pub(crate) fn commit_html(&mut self, url: &str, html: &str, insets: crate::window::Insets) {
        let viewport = *self.viewport.borrow();
        let identity = self.identity.clone();
        // Drop the previous V8 isolate before building the new one.
        self.runtime = None;
        *self = crate::runner::pipeline::build_document(
            html,
            Some(url.to_string()),
            identity,
            viewport,
            insets,
            crate::runner::pipeline::BootPump::Drain,
        );
        self.reflow_within(viewport.width as u32, viewport.height as u32, insets);
        self.needs_reflow = true;
    }
}
