use std::sync::{Mutex, PoisonError};

use super::BlitzDocument;
use super::net::request_bytes;
use crate::fetch::{FetchDestination, Initiator};

/// How an image load ended: its natural size, or `None` if it failed.
type ImageOutcome = Option<(u32, u32)>;

/// A script's source on its way, or why it could not be fetched.
#[derive(Clone)]
pub struct TextLoad(std::sync::Arc<Mutex<Option<Result<String, String>>>>);

impl TextLoad {
    pub(crate) fn fetch(
        operation: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) -> Self {
        let load = Self::pending();
        let result = load.clone();
        let fetch = move || result.finish(operation());
        // Replayed resources must not depend on thread scheduling.
        if crate::fetch::replay::start_time_ms().is_some() {
            fetch();
        } else {
            std::thread::spawn(fetch);
        }
        load
    }

    /// One that is to be [finished](Self::finish) by whoever loads it.
    pub(crate) fn pending() -> Self {
        Self(Default::default())
    }

    pub(crate) fn finish(&self, result: Result<String, String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
    }

    pub fn is_finished(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The result, once; `None` while loading.
    pub fn take(&self) -> Option<Result<String, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// An image load script can observe.
#[derive(Clone)]
pub struct ImageLoad(std::sync::Arc<Mutex<Option<ImageOutcome>>>);

impl ImageLoad {
    /// `None` while loading.
    pub fn outcome(&self) -> Option<ImageOutcome> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_finished(&self) -> bool {
        self.outcome().is_some()
    }
}

/// A `<link rel="stylesheet">` load script can observe (`load` vs `error`).
#[derive(Clone)]
pub struct StylesheetLoad(std::sync::Arc<Mutex<Option<bool>>>);

impl StylesheetLoad {
    /// `None` while loading; `Some(true)` on success, `Some(false)` on failure.
    pub fn outcome(&self) -> Option<bool> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_finished(&self) -> bool {
        self.outcome().is_some()
    }
}

/// The size an encoded raster or SVG image declares.
fn encoded_image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let raster = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    raster.or_else(|| {
        let size = usvg::Tree::from_data(bytes, &usvg::Options::default())
            .ok()?
            .size();
        Some((size.width().round() as u32, size.height().round() as u32))
    })
}

impl BlitzDocument {
    fn initiator(&self, destination: FetchDestination) -> Initiator {
        Initiator::resource(self.base_url.as_ref().map(url::Url::as_str), destination)
    }

    /// Fetches the script at `src`, resolved against the document's URL, as
    /// the document's identity.
    pub fn load_script(&self, src: &str) -> TextLoad {
        let load = TextLoad(Default::default());
        let url = match &self.base_url {
            Some(base) => base.join(src),
            None => url::Url::parse(src),
        };
        let url = match url {
            Ok(url) => String::from(url),
            Err(error) => {
                *load.0.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(Err(error.to_string()));
                return load;
            }
        };
        log::info!(target: "aurora::net", "[NET] GET {url} (script)");
        let identity = self.identity.clone();
        let initiator = self.initiator(FetchDestination::Script);
        TextLoad::fetch(move || {
            crate::fetch::fetch_string(&url, &initiator, &identity)
                .map_err(|error| error.to_string())
        })
    }

    /// Loads the image at `src`, resolved against the document's URL, through
    /// the cache the renderer uses.
    pub fn load_image(&self, src: &str) -> ImageLoad {
        let url = match &self.base_url {
            Some(base) => base.join(src),
            None => url::Url::parse(src),
        };
        let load = ImageLoad(Default::default());
        let Ok(url) = url else {
            *load.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(None);
            return load;
        };
        let result = load.clone();
        request_bytes(
            url.into(),
            self.initiator(FetchDestination::Image),
            &self.identity,
            Box::new(move |bytes, _ok| {
                *result.0.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(encoded_image_size(&bytes));
            }),
        );
        load
    }

    /// Loads the stylesheet at `href`, resolved against the document's URL,
    /// sharing the resource cache that Blitz uses to parse linked stylesheets.
    pub fn load_stylesheet(&self, href: &str) -> StylesheetLoad {
        let url = match &self.base_url {
            Some(base) => base.join(href),
            None => url::Url::parse(href),
        };
        let load = StylesheetLoad(Default::default());
        let Ok(url) = url else {
            *load.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(false);
            return load;
        };
        let result = load.clone();
        request_bytes(
            url.into(),
            self.initiator(FetchDestination::Style),
            &self.identity,
            Box::new(move |_bytes, ok| {
                *result.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(ok);
            }),
        );
        load
    }
}
