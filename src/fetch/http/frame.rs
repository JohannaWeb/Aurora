//! Same-origin HTML frame loads. Keep final-URL validation with the transport
//! so a redirected response cannot inherit the initiating document's origin.
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use url::Url;

use super::buffered::{DOCUMENT_ACCEPT, read_buffered};
use super::headers::send_with_redirects;
use super::transport::RUNTIME;
use super::{CredentialsMode, HttpResponse};
use crate::fetch::FetchError;
use crate::identity::Capabilities;

pub(crate) type FrameDocument = (Url, String);

pub(crate) struct FrameLoad {
    answer: oneshot::Receiver<Result<FrameDocument, FetchError>>,
    task: JoinHandle<()>,
}

impl FrameLoad {
    pub(crate) fn start(url: Url, parent: Url, capabilities: Capabilities) -> Self {
        let (send, answer) = oneshot::channel();
        let task = RUNTIME.spawn(async move {
            let result = fetch(url, parent, capabilities).await;
            let _ = send.send(result);
        });
        Self { answer, task }
    }

    pub(crate) fn poll(&mut self) -> Option<Result<FrameDocument, FetchError>> {
        match self.answer.try_recv() {
            Ok(result) => Some(result),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => {
                Some(Err(FetchError::Network("frame load ended early".into())))
            }
        }
    }
}

impl Drop for FrameLoad {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fetch(
    url: Url,
    parent: Url,
    capabilities: Capabilities,
) -> Result<FrameDocument, FetchError> {
    crate::fetch::authorize_http_url(&url, &capabilities)?;
    // The existing replay format does not carry the final URL. Do not assign
    // an origin to a recorded body whose redirect history is unknown.
    if crate::fetch::replay::start_time_ms().is_some() {
        return Err(FetchError::InvalidResponse(
            "iframe replay requires a recorded final URL".into(),
        ));
    }
    let headers = [("Accept".into(), DOCUMENT_ACCEPT.into())];
    let (response, final_url) = send_with_redirects(
        url.as_str(),
        "GET",
        None,
        &headers,
        Some(parent.as_str()),
        CredentialsMode::SameOrigin,
        &capabilities,
    )
    .await?;
    if final_url.origin() != parent.origin() {
        return Err(FetchError::CapabilityDenied(
            "cross-origin iframe navigation",
        ));
    }
    let response = read_buffered(response, 8 * 1024 * 1024).await?;
    crate::fetch::recording::record("GET", url.as_str(), None, &headers, &Ok(response.clone()));
    check_document_response(&response)?;
    Ok((
        final_url,
        String::from_utf8_lossy(&response.body).into_owned(),
    ))
}

fn check_document_response(response: &HttpResponse) -> Result<(), FetchError> {
    if matches!(response.status, 204 | 205) {
        return Err(FetchError::InvalidResponse(
            "iframe response has no document".into(),
        ));
    }
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("x-frame-options")
            && !value.trim().eq_ignore_ascii_case("sameorigin")
        {
            return Err(FetchError::CapabilityDenied(
                "iframe blocked by X-Frame-Options",
            ));
        }
        // Until frame documents enforce CSP during parsing and script
        // execution, refuse responses that require those restrictions.
        if name.eq_ignore_ascii_case("content-security-policy") {
            return Err(FetchError::CapabilityDenied("iframe CSP is unsupported"));
        }
        if name.eq_ignore_ascii_case("content-type")
            && !value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
        {
            return Err(FetchError::InvalidResponse(
                "iframe response is not HTML".into(),
            ));
        }
        if name.eq_ignore_ascii_case("content-disposition")
            && value
                .split(';')
                .next()
                .is_some_and(|mode| mode.trim().eq_ignore_ascii_case("attachment"))
        {
            return Err(FetchError::InvalidResponse(
                "iframe response is an attachment".into(),
            ));
        }
    }
    Ok(())
}
