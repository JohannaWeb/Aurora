//! Public embedding API for the Aurora engine.
//!
//! This is the stable surface for consumers of the `aurora-engine` crate. The
//! internal module tree (`dom`, `css`, `layout`, `style`, `render`, the JS
//! engines, …) stays `pub(crate)`; everything an embedder needs is re-exported
//! from the crate root.
//!
//! ```no_run
//! use aurora::{Browser, Capabilities};
//!
//! // A sandboxed browser that cannot reach the network or local files.
//! let browser = Browser::builder()
//!     .capabilities(Capabilities::sandboxed())
//!     .build();
//!
//! let page = browser.load_html("<h1>Hello, Aurora</h1>");
//! let image = page.try_render_rgba(800, 600).unwrap();
//! let png = page.render_png(800, 600).unwrap();
//! std::fs::write("hello.png", png).unwrap();
//! # let _ = image;
//! ```

use std::io::Cursor;
use std::path::PathBuf;

use image::{ImageFormat, RgbaImage};

/// Re-exported so callers can work with raw pixel buffers without depending on
/// the `image` crate by name.
pub use image::RgbaImage as Image;

pub use crate::identity::{Capabilities, FileAccess};

/// Maximum RGBA pixel buffer size allowed for a single offscreen render (256 MiB).
pub const MAX_RENDER_BUFFER_BYTES: u64 = 256 * 1024 * 1024;

/// Builder for a [`Browser`].
///
/// Defaults to [`Capabilities::sandboxed`] (deny-by-default).
#[derive(Clone, Debug, Default)]
pub struct BrowserBuilder {
    capabilities: Capabilities,
}

impl BrowserBuilder {
    /// Set the capabilities granted to pages opened by this browser.
    pub fn capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Finish building.
    pub fn build(self) -> Browser {
        Browser {
            capabilities: self.capabilities,
        }
    }
}

/// An Aurora engine instance. Cheap to create; holds the immutable capability
/// policy applied to every page it opens.
#[derive(Clone, Debug)]
pub struct Browser {
    capabilities: Capabilities,
}

impl Browser {
    /// Start configuring a browser.
    pub fn builder() -> BrowserBuilder {
        BrowserBuilder::default()
    }

    /// A sandboxed browser with no network or local file capabilities.
    ///
    /// Use [`Browser::builder`] with [`Capabilities::all`] or individual
    /// capability setters to opt in to network or filesystem access.
    pub fn new() -> Self {
        Self {
            capabilities: Capabilities::default(),
        }
    }

    /// The capabilities this browser grants.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Load an in-memory HTML document. Subresource loads still obey the
    /// browser's capability policy.
    pub fn load_html(&self, html: impl Into<String>) -> Page {
        Page {
            source: Source::Html(html.into()),
            capabilities: self.capabilities.clone(),
        }
    }

    /// Fetch and load a document by URL.
    ///
    /// Returns [`Error::CapabilityDenied`] if this browser lacks the capability
    /// required by the URL scheme (or if a `file://` path escapes the granted
    /// workspace root).
    pub fn load_url(&self, url: impl Into<String>) -> Result<Page, Error> {
        let url = url.into();
        match crate::fetch::authorize_url(&url, &self.capabilities) {
            Ok(_) => Ok(Page {
                source: Source::Url(url),
                capabilities: self.capabilities.clone(),
            }),
            Err(err) => Err(Error::from_fetch(err)),
        }
    }
}

impl Default for Browser {
    fn default() -> Self {
        Self::new()
    }
}

enum Source {
    Html(String),
    Url(String),
}

/// A loaded document carrying the capability policy inherited from its
/// [`Browser`], ready to be rendered at a chosen viewport size.
pub struct Page {
    source: Source,
    capabilities: Capabilities,
}

impl Page {
    /// The capability policy enforced for this page and its subresources.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Render the page to an RGBA pixel buffer at the given viewport size,
    /// returning an explicit [`Error`] on invalid dimensions, allocation-budget
    /// overflow, capability denial, load failure, or paint failure.
    pub fn try_render_rgba(&self, width: u32, height: u32) -> Result<Image, Error> {
        match &self.source {
            Source::Html(html) => crate::render::headless::try_render_to_image_with_capabilities(
                html,
                &self.capabilities,
                width,
                height,
            ),
            Source::Url(url) => {
                crate::render::headless::try_render_url_to_image_with_capabilities(
                    url,
                    &self.capabilities,
                    width,
                    height,
                )
            }
        }
    }

    /// Render the page to an RGBA pixel buffer at the given viewport size.
    ///
    /// # Migration
    ///
    /// Prefer [`Page::try_render_rgba`] so fetch, dimension, budget, and paint
    /// errors are surfaced explicitly instead of falling back to an empty image:
    ///
    /// ```no_run
    /// # use aurora::Browser;
    /// let page = Browser::new().load_html("<h1>Hello</h1>");
    /// let image = page.try_render_rgba(800, 600)?;
    /// # Ok::<(), aurora::Error>(())
    /// ```
    #[deprecated(
        note = "use `Page::try_render_rgba` so load, dimension, and paint failures are observable"
    )]
    pub fn render_rgba(&self, width: u32, height: u32) -> RgbaImage {
        self.try_render_rgba(width, height)
            .unwrap_or_else(|_| RgbaImage::new(width.max(1), height.max(1)))
    }

    /// Render the page and encode it as PNG bytes.
    pub fn render_png(&self, width: u32, height: u32) -> Result<Vec<u8>, Error> {
        let image = self.try_render_rgba(width, height)?;
        let mut buf = Cursor::new(Vec::new());
        image
            .write_to(&mut buf, ImageFormat::Png)
            .map_err(|source| Error::Encode { source })?;
        Ok(buf.into_inner())
    }

    /// Render the page and write it to `path`, inferring the format from the
    /// file extension.
    pub fn render_to_file(
        &self,
        width: u32,
        height: u32,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), Error> {
        let path = path.as_ref();
        let image = self.try_render_rgba(width, height)?;
        image.save(path).map_err(|err| match err {
            image::ImageError::IoError(source) => Error::Io {
                path: Some(path.to_path_buf()),
                source,
            },
            source => Error::Encode { source },
        })
    }
}

/// Validate offscreen render dimensions and check `width * height * 4` against
/// [`MAX_RENDER_BUFFER_BYTES`] before allocating pixel storage.
pub(crate) fn validate_render_dimensions(width: u32, height: u32) -> Result<usize, Error> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidDimensions { width, height });
    }
    let requested_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or(Error::AllocationBudgetExceeded {
            width,
            height,
            requested_bytes: u64::MAX,
            max_bytes: MAX_RENDER_BUFFER_BYTES,
        })?;
    if requested_bytes > MAX_RENDER_BUFFER_BYTES {
        return Err(Error::AllocationBudgetExceeded {
            width,
            height,
            requested_bytes,
            max_bytes: MAX_RENDER_BUFFER_BYTES,
        });
    }
    usize::try_from(requested_bytes).map_err(|_| Error::AllocationBudgetExceeded {
        width,
        height,
        requested_bytes,
        max_bytes: MAX_RENDER_BUFFER_BYTES,
    })
}

/// Errors surfaced by the public API.
#[derive(Debug)]
pub enum Error {
    /// A required capability was not granted to the browser.
    CapabilityDenied(&'static str),
    /// Viewport dimensions were zero or otherwise invalid.
    InvalidDimensions { width: u32, height: u32 },
    /// Requested pixel buffer exceeds [`MAX_RENDER_BUFFER_BYTES`].
    AllocationBudgetExceeded {
        width: u32,
        height: u32,
        requested_bytes: u64,
        max_bytes: u64,
    },
    /// Loading or validating a URL failed.
    Load {
        message: String,
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },
    /// Rendering the document to pixels failed.
    Paint(String),
    /// Reading or writing an output file failed.
    Io {
        path: Option<PathBuf>,
        source: std::io::Error,
    },
    /// Encoding the rendered image failed.
    Encode { source: image::ImageError },
}

impl Error {
    pub(crate) fn from_fetch(err: crate::fetch::FetchError) -> Self {
        match err {
            crate::fetch::FetchError::CapabilityDenied(cap) => Error::CapabilityDenied(cap),
            other => Error::Load {
                message: other.to_string(),
                source: Some(Box::new(other)),
            },
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::CapabilityDenied(cap) => {
                write!(f, "capability denied: `{cap}` is not granted")
            }
            Error::InvalidDimensions { width, height } => {
                write!(f, "invalid viewport dimensions: {width}x{height}")
            }
            Error::AllocationBudgetExceeded {
                width,
                height,
                requested_bytes,
                max_bytes,
            } => write!(
                f,
                "render buffer {width}x{height} ({requested_bytes} bytes) exceeds budget ({max_bytes} bytes)"
            ),
            Error::Load { message, .. } => write!(f, "load failed: {message}"),
            Error::Paint(msg) => write!(f, "paint failed: {msg}"),
            Error::Io {
                path: Some(path),
                source,
            } => write!(f, "I/O error for {}: {source}", path.display()),
            Error::Io { path: None, source } => write!(f, "I/O error: {source}"),
            Error::Encode { source } => write!(f, "image encode failed: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Load { source, .. } => source
                .as_deref()
                .map(|err| err as &(dyn std::error::Error + 'static)),
            Error::Io { source, .. } => Some(source),
            Error::Encode { source } => Some(source),
            _ => None,
        }
    }
}
