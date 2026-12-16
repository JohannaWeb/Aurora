use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use reqwest::Client;
use url::Url;

use super::USER_AGENT;

// Wikimedia API etiquette requires a descriptive UA with contact info.
// Using a spoofed Chrome string causes aggressive rate-limiting on upload.wikimedia.org.
const AURORA_UA: &str =
    "Aurora/0.1 (https://github.com/JohannaWeb/Aurora; experimental browser engine)";

pub(super) fn ua_for(url: &str) -> &'static str {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default();
    if host.ends_with("wikimedia.org") || host.ends_with("wikipedia.org") {
        AURORA_UA
    } else {
        USER_AGENT
    }
}

/// Single dedicated Tokio runtime thread for all live network I/O.
pub(super) static RUNTIME: LazyLock<tokio::runtime::Handle> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("aurora-net".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build aurora-net Tokio runtime");
            let _ = tx.send(rt.handle().clone());
            rt.block_on(std::future::pending::<()>());
        })
        .expect("failed to spawn aurora-net thread");
    rx.recv().expect("aurora-net runtime failed to start")
});

/// A client without a cookie provider neither sends nor stores cookies.
pub(super) fn client(include_credentials: bool) -> &'static Client {
    static CREDENTIALLED: LazyLock<Client> = LazyLock::new(|| build_client(true));
    static ANONYMOUS: LazyLock<Client> = LazyLock::new(|| build_client(false));
    if include_credentials {
        &CREDENTIALLED
    } else {
        &ANONYMOUS
    }
}

fn build_client(include_credentials: bool) -> Client {
    let mut builder = Client::builder()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(AURORA_UA);
    if include_credentials {
        builder = builder.cookie_provider(crate::fetch::cookies::JAR.clone());
    }
    builder
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()
        .expect("failed to build async HTTP client")
}

// Per-host token bucket for Wikimedia: at most one outgoing request every
// 150 ms so parallel asset fetches do not trigger 429s.
const REQUEST_INTERVAL: Duration = Duration::from_millis(150);
static RATE_LIMITERS: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) async fn pace_async(url: &str) {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_default();

    let throttled = matches!(host.as_str(), "upload.wikimedia.org" | "en.wikipedia.org");
    if !throttled {
        return;
    }

    let sleep_for = {
        let mut map = RATE_LIMITERS.lock().unwrap_or_else(PoisonError::into_inner);
        let last = map
            .entry(host)
            .or_insert_with(|| Instant::now() - REQUEST_INTERVAL);
        let elapsed = last.elapsed();
        let sleep_for = if elapsed < REQUEST_INTERVAL {
            REQUEST_INTERVAL - elapsed
        } else {
            Duration::ZERO
        };
        *last = Instant::now() + sleep_for;
        sleep_for
    };

    if sleep_for > Duration::ZERO {
        tokio::time::sleep(sleep_for).await;
    }
}
