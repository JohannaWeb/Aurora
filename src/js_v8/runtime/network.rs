use std::collections::HashMap;
use std::rc::Rc;

use super::super::registry::NodeRegistry;

pub(super) type NetworkTaskResult = Result<crate::fetch::http::HttpResponse, String>;

struct ActiveNetworkTask {
    stream: crate::fetch::http::StreamingRequest,
    request_url: String,
    initiator_url: Option<String>,
    credentials: bool,
}

pub(super) fn apply_cors_to_headers(
    initiator_url: Option<&str>,
    request_url: &str,
    credentials: bool,
    headers: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    let Ok(parsed_req) = url::Url::parse(request_url) else {
        return Ok(headers.to_vec());
    };
    let parsed_init = initiator_url.and_then(|u| url::Url::parse(u).ok());
    crate::fetch::origin_policy::check_cors_response(
        parsed_init.as_ref(),
        &parsed_req,
        credentials,
        headers,
    )
    .map_err(|err| err.to_string())?;
    Ok(crate::fetch::origin_policy::filter_cors_response_headers(
        parsed_init.as_ref(),
        &parsed_req,
        credentials,
        headers,
    ))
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
        credentials: crate::fetch::http::CredentialsMode,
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
        let include = url::Url::parse(&url)
            .is_ok_and(|target| credentials.allows(doc_url.as_deref(), &target));
        let stream = crate::fetch::http::start_streaming_request_with_capabilities(
            url,
            method,
            body,
            headers,
            doc_url.as_deref(),
            credentials,
            capabilities,
        );
        self.tasks.insert(
            id,
            ActiveNetworkTask {
                stream,
                request_url,
                initiator_url: doc_url,
                credentials: include,
            },
        );
        id
    }

    pub(super) fn poll(&mut self, id: u32) -> Option<crate::fetch::http::PollHead> {
        let task = self.tasks.get_mut(&id)?;
        let head = task.stream.try_poll_head()?;
        let request_url = task.request_url.clone();
        let initiator_url = task.initiator_url.clone();
        let credentials = task.credentials;
        let head = match head {
            crate::fetch::http::PollHead::Complete(Ok(mut response)) => {
                match apply_cors_to_headers(
                    initiator_url.as_deref(),
                    &request_url,
                    credentials,
                    &response.headers,
                ) {
                    Ok(filtered) => {
                        response.headers = filtered;
                        crate::fetch::http::PollHead::Complete(Ok(response))
                    }
                    Err(err) => crate::fetch::http::PollHead::Complete(Err(err)),
                }
            }
            crate::fetch::http::PollHead::Streaming(mut response_head) => {
                match apply_cors_to_headers(
                    initiator_url.as_deref(),
                    &request_url,
                    credentials,
                    &response_head.headers,
                ) {
                    Ok(filtered) => {
                        response_head.headers = filtered;
                        crate::fetch::http::PollHead::Streaming(response_head)
                    }
                    Err(err) => crate::fetch::http::PollHead::Complete(Err(err)),
                }
            }
            other => other,
        };
        if matches!(head, crate::fetch::http::PollHead::Complete(_)) {
            self.tasks.remove(&id);
        }
        Some(head)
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
