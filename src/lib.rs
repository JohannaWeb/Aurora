//! Aurora browser engine.
//!
//! The public embedding API lives in [`api`] and is re-exported at the crate
//! root: [`Browser`], [`Page`], [`Capabilities`], [`Error`]. Everything else is
//! internal engine machinery, exposed as `pub(crate)` for the binary and tests.

#![allow(clippy::too_many_arguments)]

pub mod api;
pub use api::{Browser, BrowserBuilder, Capabilities, Error, FileAccess, Page};

pub(crate) mod blitz_document;
pub(crate) mod clock;
pub mod render;

// Re-export modules needed by integration tests and the shared runner pipeline.
pub(crate) mod atlas;
pub(crate) mod css;
pub(crate) mod dom;
pub(crate) mod fetch;
pub(crate) mod font;
pub(crate) mod html;
pub(crate) mod identity;
pub(crate) mod js_engine;
#[cfg(feature = "v8")]
pub(crate) mod js_v8;
pub(crate) mod layout;
pub(crate) mod logging;
pub(crate) mod media;
pub(crate) mod runner;
pub(crate) mod style;
pub(crate) mod window;

pub(crate) use media::MediaCache;
pub(crate) use runner::{ImageCache, SvgCache, load_missing_images, load_missing_svgs};

/// Run the `aurora` CLI binary using the library-compiled engine.
pub fn run_cli() -> std::process::ExitCode {
    logging::init();
    log::info!("Aurora: Starting up...");
    install_crypto_provider();
    println!("Aurora: Crypto provider installed.");

    let cli = match runner::CliOptions::from_env() {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::from(u8::try_from(error.exit_code).unwrap_or(1));
        }
    };
    let identity = default_cli_identity(&cli);
    fetch::cookies::persist_for_identity(&identity.did);
    #[cfg(feature = "v8")]
    js_v8::storage::persist_for_identity(&identity.did);
    let outcome = runner::run_browser(cli, identity);
    #[cfg(feature = "v8")]
    js_v8::storage::flush_local_storage();
    logging::print_compat_summary();
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

// rustls deprecates the ring provider (no post-quantum key exchange).
// Moving to aws-lc-rs comes with reqwest 0.13.
#[allow(deprecated)]
fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn default_cli_identity(cli: &runner::CliOptions) -> identity::Identity {
    let profile = std::env::var("AURORA_PROFILE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "default".to_string());
    let capabilities = identity::Capabilities::sandboxed()
        .network(true)
        .unrestricted_local_files(cli.allow_workspace_read);

    identity::Identity::new(
        format!("did:aurora:{profile}"),
        profile,
        identity::IdentityKind::Human,
        capabilities,
    )
}
