use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::super::registry::NodeRegistry;
use crate::fetch::http::{CredentialsMode, PollHead, ResponseHead};
use crate::fetch::response_type::{self, ResponseType};
use crate::fetch::{Initiator, Mode, RedirectMode};

pub(super) mod headers;
pub(super) mod members;
pub(super) mod request;

struct ActiveNetworkTask {
    stream: crate::fetch::http::StreamingRequest,
    request_url: String,
    initiator: Initiator,
    credentials: CredentialsMode,
}

/// A response as page script may see it.
pub(super) struct ScriptResponse {
    pub(super) head: ResponseHead,
    pub(super) kind: ResponseType,
    /// Whether the answer came from another URL than the one asked for.
    pub(super) redirected: bool,
    /// The whole body, or `None` while it streams in.
    pub(super) body: Option<Arc<[u8]>>,
}

impl ScriptResponse {
    pub(super) fn new(
        initiator: &Initiator,
        credentials: CredentialsMode,
        request_url: &str,
        mut head: ResponseHead,
        body: Option<Arc<[u8]>>,
    ) -> Result<Self, String> {
        let kind = response_type::filter(initiator, credentials, request_url, &mut head)?;
        let body = match kind.is_opaque() {
            true => Some(Arc::default()),
            false => body,
        };
        let url = |url: &str| {
            let mut url = url::Url::parse(url).ok()?;
            url.set_fragment(None);
            Some(url)
        };
        let answered = head.final_url.as_deref().and_then(url);
        let redirected = answered.is_some() && answered != url(request_url);
        // A replay does not say where the answer came from.
        head.final_url
            .get_or_insert_with(|| request_url.to_string());
        Ok(Self {
            head,
            kind,
            redirected,
            body,
        })
    }
}

/// Options of `fetch()` beyond what goes into the request itself.
pub(super) struct RequestOptions {
    pub(super) credentials: CredentialsMode,
    pub(super) mode: Mode,
    pub(super) redirect: RedirectMode,
}

pub(in crate::js_v8) struct NetworkTasks {
    next_id: u32,
    tasks: HashMap<u32, ActiveNetworkTask>,
    pub(super) registry: Rc<NodeRegistry>,
}

impl NetworkTasks {
    pub(super) fn new(registry: Rc<NodeRegistry>) -> Self {
        Self {
            next_id: 1,
            tasks: HashMap::new(),
            registry,
        }
    }

    pub(super) fn document_url(&self) -> Option<String> {
        let url = self.registry.origin_url();
        matches!(url.scheme(), "http" | "https").then(|| url.as_str().to_string())
    }

    pub(super) fn start(
        &mut self,
        url: String,
        method: String,
        body: Option<Vec<u8>>,
        headers: Vec<(String, String)>,
        options: RequestOptions,
    ) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        if youtube_network_debug_enabled() {
            log::info!(
                target: "aurora::net",
                "[NET] JS async#{id} {method} {url} body={}B headers={}",
                body.as_ref().map_or(0, Vec::len),
                headers.len()
            );
        }
        let doc_url = self.document_url();
        let capabilities = self.registry.capabilities.borrow().clone();
        let request_url = url.clone();
        let initiator = Initiator::script(doc_url.as_deref(), options.mode, options.redirect);
        let stream = crate::fetch::http::start_streaming_request_with_capabilities(
            url,
            method,
            body,
            headers,
            initiator.clone(),
            options.credentials,
            capabilities,
        );
        self.tasks.insert(
            id,
            ActiveNetworkTask {
                stream,
                request_url,
                initiator,
                credentials: options.credentials,
            },
        );
        id
    }

    /// The response once its head arrived; its body may still stream in.
    pub(super) fn poll(&mut self, id: u32) -> Option<Result<ScriptResponse, String>> {
        let task = self.tasks.get_mut(&id)?;
        let (head, body) = match task.stream.try_poll_head()? {
            PollHead::Complete(Ok(response)) => {
                let (head, body) = response.into_parts();
                (Ok(head), Some(body))
            }
            PollHead::Complete(Err(error)) => (Err(error), None),
            PollHead::Streaming(head) => (Ok(head), None),
        };
        let response = head.and_then(|head| {
            ScriptResponse::new(
                &task.initiator,
                task.credentials,
                &task.request_url,
                head,
                body,
            )
        });
        let streaming = matches!(&response, Ok(response) if response.body.is_none());
        if !streaming && let Some(task) = self.tasks.remove(&id) {
            // The request itself runs to its end even if script can't see it.
            task.stream.detach();
        }
        Some(response)
    }

    pub(super) fn read_chunk(&mut self, id: u32) -> Option<crate::fetch::http::StreamChunk> {
        let chunk = self.tasks.get_mut(&id)?.stream.try_read_chunk()?;
        if matches!(
            chunk,
            crate::fetch::http::StreamChunk::Done | crate::fetch::http::StreamChunk::Error(_)
        ) {
            self.tasks.remove(&id);
        }
        Some(chunk)
    }

    pub(super) fn abort(&mut self, id: u32) {
        self.tasks.remove(&id);
    }

    pub(super) fn clear(&mut self) {
        self.tasks.clear();
    }
}

pub(super) fn youtube_network_debug_enabled() -> bool {
    matches!(
        std::env::var("AURORA_DEBUG_YOUTUBE").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}
