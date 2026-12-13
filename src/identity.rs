use std::path::PathBuf;

/// Local filesystem read policy granted to a browser or page.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum FileAccess {
    /// Local `file://` reads are denied.
    #[default]
    Denied,
    /// Local `file://` reads are restricted to canonical descendants of this
    /// directory (including after symlink resolution).
    Workspace(PathBuf),
    /// Unrestricted local `file://` reads (explicit opt-in).
    Unrestricted,
}

/// Capabilities granted to a [`crate::Browser`], [`crate::Page`], or internal
/// navigation context.
///
/// Defaults to [`Capabilities::sandboxed`] (deny-by-default): neither outbound
/// network access nor local file reads are granted unless explicitly enabled.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Capabilities {
    network: bool,
    file_access: FileAccess,
}

impl Capabilities {
    /// All capabilities granted (outbound network and unrestricted local files).
    pub fn all() -> Self {
        Self {
            network: true,
            file_access: FileAccess::Unrestricted,
        }
    }

    /// No capabilities — outbound network and local file reads are denied.
    pub fn sandboxed() -> Self {
        Self {
            network: false,
            file_access: FileAccess::Denied,
        }
    }

    /// Allow or deny outbound network access (`http://`, `https://`).
    pub fn network(mut self, allow: bool) -> Self {
        self.network = allow;
        self
    }

    /// Grant local `file://` reads restricted to canonical descendants of `root`.
    pub fn workspace_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.file_access = FileAccess::Workspace(root.into());
        self
    }

    /// Explicitly allow or deny unrestricted local `file://` reads.
    pub fn unrestricted_local_files(mut self, allow: bool) -> Self {
        self.file_access = if allow {
            FileAccess::Unrestricted
        } else {
            FileAccess::Denied
        };
        self
    }

    /// Whether outbound network access is granted.
    pub fn has_network(&self) -> bool {
        self.network
    }

    /// The local filesystem access policy.
    pub fn file_access(&self) -> &FileAccess {
        &self.file_access
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) enum IdentityKind {
    Agent,
    Human,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Identity {
    pub(crate) did: String,
    pub(crate) name: String,
    pub(crate) kind: IdentityKind,
    pub(crate) capabilities: Capabilities,
}

impl Identity {
    pub(crate) fn new(
        did: impl Into<String>,
        name: impl Into<String>,
        kind: IdentityKind,
        capabilities: Capabilities,
    ) -> Self {
        Self {
            did: did.into(),
            name: name.into(),
            kind,
            capabilities,
        }
    }

    pub(crate) fn from_capabilities(capabilities: Capabilities) -> Self {
        Self::new("did:aurora:page", "Page", IdentityKind::Agent, capabilities)
    }
}
