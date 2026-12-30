use super::super::display::chrome_display_url;

/// How a page got here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Connection {
    Encrypted,
    Open,
    File,
    /// Aurora made the page itself.
    Internal,
}

/// A page's address, as the sidebar shows it: the host is what tells sites
/// apart, so it comes first and never gives way to the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    pub(super) connection: Connection,
    /// Empty for pages that Aurora made.
    pub(super) host: String,
    pub(super) rest: String,
    pub(super) full: String,
}

impl Address {
    pub(super) fn new(url: &str) -> Self {
        let connection = match url.split_once(':').map(|(scheme, _)| scheme) {
            Some("https") => Connection::Encrypted,
            Some("http") => Connection::Open,
            Some("file") => Connection::File,
            _ => Connection::Internal,
        };
        let full = chrome_display_url(url);
        let (host, rest) = match url::Url::parse(&full) {
            Ok(url) if url.has_host() && connection != Connection::Internal => {
                let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
                let rest = &url[url::Position::BeforePath..];
                let host = host.strip_prefix("www.").unwrap_or(host);
                (host.to_string(), rest.trim_end_matches('/').to_string())
            }
            Ok(url) if connection == Connection::File => {
                let path = url.path();
                let name = path.rsplit('/').next().unwrap_or(path);
                (name.to_string(), String::new())
            }
            _ => (String::new(), String::new()),
        };
        Self {
            connection,
            host,
            rest,
            full,
        }
    }
}

/// The end of what is being typed, of at most `max` characters, so that the
/// place where typing happens stays visible.
pub(super) fn typed_end(buffer: &str, max: usize) -> String {
    let count = buffer.chars().count();
    if count <= max {
        return buffer.to_string();
    }
    let end: String = buffer.chars().skip(count - max).collect();
    format!("…{end}")
}
