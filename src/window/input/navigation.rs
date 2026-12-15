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

    /// Navigates synchronously to `url` by fetching HTML and committing it on
    /// the owning thread. Interactive window navigation uses the non-blocking
    /// fetch path in `AuroraApp::load` and calls [`Self::commit_html`] once bytes
    /// arrive.
    #[allow(dead_code)]
    pub fn navigate_to(&mut self, url: &str) {
        println!("Navigating to URL: {}", url);
        let html = match crate::fetch::fetch_html(url, &self.identity) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("Failed to navigate to {}: {}", url, e);
                return;
            }
        };
        self.commit_html(url, &html, crate::window::BROWSER_CHROME_HEIGHT);
    }

    /// Commit already-fetched HTML on the DOM/isolate thread using the shared
    /// document builder so startup and navigation follow one exact pipeline.
    pub(crate) fn commit_html(&mut self, url: &str, html: &str, chrome_height: f32) {
        let viewport = *self.viewport.borrow();
        let identity = self.identity.clone();
        // Drop the previous V8 isolate before building the new one.
        self.runtime = None;
        let built = crate::runner::pipeline::build_document(
            html,
            Some(url.to_string()),
            identity,
            viewport,
            chrome_height,
            false,
            crate::runner::pipeline::BootPump::Drain,
        );
        *self = built.window_input;
        self.reflow_with_chrome(viewport.width as u32, viewport.height as u32, chrome_height);
        self.needs_reflow = true;
    }
}
