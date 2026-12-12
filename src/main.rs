#![allow(clippy::too_many_arguments)]

#[allow(dead_code, unused_imports)]
mod api;
mod atlas;
mod blitz_document;
mod clock;
mod css;
mod dom;
mod fetch;
mod font;
mod html;
mod identity;
mod js_engine;
#[cfg(feature = "v8")]
mod js_v8;
mod layout;
mod logging;
mod media;
pub mod render;
mod runner;
mod style;
mod window;

pub(crate) use media::MediaCache;
pub(crate) use runner::{ImageCache, SvgCache, load_missing_images, load_missing_svgs};

fn main() {
    logging::init();
    log::info!("Aurora: Starting up...");
    install_crypto_provider();
    println!("Aurora: Crypto provider installed.");

    let cli = match runner::CliOptions::from_env() {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(error.exit_code);
        }
    };
    let identity = default_identity(&cli);
    fetch::cookies::persist_for_identity(&identity.did);
    #[cfg(feature = "v8")]
    js_v8::storage::persist_for_identity(&identity.did);
    if let Err(error) = runner::run_browser(cli, identity) {
        eprintln!("{error}");
        #[cfg(feature = "v8")]
        js_v8::storage::flush_local_storage();
        logging::print_compat_summary();
        std::process::exit(1);
    }
    #[cfg(feature = "v8")]
    js_v8::storage::flush_local_storage();
    logging::print_compat_summary();
}

// rustls deprecates the ring provider (no post-quantum key exchange).
// Moving to aws-lc-rs comes with reqwest 0.13.
#[allow(deprecated)]
fn install_crypto_provider() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("Failed to install rustls crypto provider");
}

fn default_identity(cli: &runner::CliOptions) -> identity::Identity {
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
