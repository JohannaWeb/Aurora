//! Typed, size-limited IPC broker boundary for process-separated renderers.
//!
//! Untrusted child processes (JS, layout, decoding) send [`BrokerRequest`]
//! frames over a length-prefixed channel; the trusted browser broker owns the
//! [`ProfileContext`] and [`Capabilities`], authorizes every request, enforces
//! the hard [`MAX_IPC_FRAME_BYTES`] ceiling before allocation, and recovers
//! cleanly if a child process exits unexpectedly.

use std::io::{self, Read, Write};

use serde_json::{Value, json};
use url::Url;

use super::initiator::{Initiator, Mode, RedirectMode};
use super::origin_policy::{FetchDestination, check_mixed_content};
use super::profile::ProfileContext;
use crate::identity::Capabilities;

/// Hard per-frame IPC ceiling (16 MiB) checked BEFORE allocating a buffer.
pub(crate) const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrokerRequest {
    Ping,
    Fetch {
        request_id: u64,
        url: String,
        method: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        document_url: Option<String>,
    },
    StorageGet {
        origin: String,
        key: String,
    },
    StorageSet {
        origin: String,
        key: String,
        value: String,
    },
}

impl BrokerRequest {
    fn to_json(&self) -> Value {
        match self {
            Self::Ping => json!({ "kind": "ping" }),
            Self::Fetch {
                request_id,
                url,
                method,
                headers,
                body,
                document_url,
            } => json!({
                "kind": "fetch",
                "request_id": request_id,
                "url": url,
                "method": method,
                "headers": headers.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
                "body": body,
                "document_url": document_url,
            }),
            Self::StorageGet { origin, key } => json!({
                "kind": "storage_get",
                "origin": origin,
                "key": key,
            }),
            Self::StorageSet { origin, key, value } => json!({
                "kind": "storage_set",
                "origin": origin,
                "key": key,
                "value": value,
            }),
        }
    }

    fn from_json(v: &Value) -> io::Result<Self> {
        let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidData, msg);
        match v["kind"].as_str().ok_or_else(|| invalid("missing kind"))? {
            "ping" => Ok(Self::Ping),
            "fetch" => {
                let headers = v["headers"]
                    .as_array()
                    .ok_or_else(|| invalid("missing headers"))?
                    .iter()
                    .filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string())))
                    .collect();
                let body = v["body"]
                    .as_array()
                    .ok_or_else(|| invalid("missing body"))?
                    .iter()
                    .filter_map(|b| u8::try_from(b.as_u64()?).ok())
                    .collect();
                Ok(Self::Fetch {
                    request_id: v["request_id"]
                        .as_u64()
                        .ok_or_else(|| invalid("missing request_id"))?,
                    url: v["url"]
                        .as_str()
                        .ok_or_else(|| invalid("missing url"))?
                        .to_string(),
                    method: v["method"]
                        .as_str()
                        .ok_or_else(|| invalid("missing method"))?
                        .to_string(),
                    headers,
                    body,
                    document_url: v["document_url"].as_str().map(str::to_string),
                })
            }
            "storage_get" => Ok(Self::StorageGet {
                origin: v["origin"]
                    .as_str()
                    .ok_or_else(|| invalid("missing origin"))?
                    .to_string(),
                key: v["key"]
                    .as_str()
                    .ok_or_else(|| invalid("missing key"))?
                    .to_string(),
            }),
            "storage_set" => Ok(Self::StorageSet {
                origin: v["origin"]
                    .as_str()
                    .ok_or_else(|| invalid("missing origin"))?
                    .to_string(),
                key: v["key"]
                    .as_str()
                    .ok_or_else(|| invalid("missing key"))?
                    .to_string(),
                value: v["value"]
                    .as_str()
                    .ok_or_else(|| invalid("missing value"))?
                    .to_string(),
            }),
            other => Err(invalid(&format!("unknown request kind: {other}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrokerResponse {
    Pong,
    FetchOk {
        request_id: u64,
        status: u16,
        status_text: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    FetchDenied {
        request_id: u64,
        reason: String,
    },
    StorageValue {
        value: Option<String>,
    },
    StorageQuotaExceeded,
    ChildExited {
        code: Option<i32>,
    },
}

/// Write one length-prefixed JSON IPC frame, rejecting payloads over
/// `max_frame_bytes`.
pub(crate) fn write_request_frame<W: Write>(
    writer: &mut W,
    request: &BrokerRequest,
    max_frame_bytes: usize,
) -> io::Result<()> {
    let payload = serde_json::to_vec(&request.to_json())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    if payload.len() > max_frame_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "IPC frame ({} bytes) exceeds {max_frame_bytes}-byte limit",
                payload.len()
            ),
        ));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "IPC frame length overflow"))?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

/// Read one length-prefixed JSON IPC frame, rejecting oversized headers BEFORE
/// allocating the payload buffer.
pub(crate) fn read_request_frame<R: Read>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> io::Result<BrokerRequest> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > max_frame_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame ({len} bytes) exceeds {max_frame_bytes}-byte limit"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    let val: Value = serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    BrokerRequest::from_json(&val)
}

/// Trusted browser-side broker owning one tab's [`ProfileContext`] and
/// immutable [`Capabilities`].
pub(crate) struct BrokerService {
    profile: ProfileContext,
    capabilities: Capabilities,
    child_alive: bool,
}

impl BrokerService {
    pub(crate) fn new(profile: ProfileContext, capabilities: Capabilities) -> Self {
        Self {
            profile,
            capabilities,
            child_alive: true,
        }
    }

    pub(crate) fn is_child_alive(&self) -> bool {
        self.child_alive
    }

    /// Record an unexpected renderer child exit and return a recovery event
    /// so the tab host can display a crash page or respawn a fresh child.
    pub(crate) fn handle_child_exit(&mut self, code: Option<i32>) -> BrokerResponse {
        self.child_alive = false;
        self.profile.flush();
        BrokerResponse::ChildExited { code }
    }

    /// Mark a replacement renderer child live after tab crash recovery.
    pub(crate) fn respawn_child(&mut self) {
        self.child_alive = true;
    }

    pub(crate) fn handle(&self, request: BrokerRequest) -> BrokerResponse {
        match request {
            BrokerRequest::Ping => BrokerResponse::Pong,
            BrokerRequest::Fetch {
                request_id,
                url,
                method,
                headers,
                body,
                document_url,
            } => self.handle_fetch(
                request_id,
                &url,
                &method,
                &headers,
                &body,
                document_url.as_deref(),
            ),
            BrokerRequest::StorageGet { origin, key } => {
                #[cfg(feature = "v8")]
                let value = self.profile.storage().get_item_pub(&origin, &key);
                #[cfg(not(feature = "v8"))]
                let value = {
                    let _ = (&origin, &key);
                    None
                };
                BrokerResponse::StorageValue { value }
            }
            BrokerRequest::StorageSet { origin, key, value } => {
                #[cfg(feature = "v8")]
                match self.profile.storage().set_item_pub(&origin, key, value) {
                    Ok(()) => BrokerResponse::StorageValue { value: None },
                    Err(_) => BrokerResponse::StorageQuotaExceeded,
                }
                #[cfg(not(feature = "v8"))]
                {
                    let _ = (&origin, &key, &value);
                    BrokerResponse::StorageValue { value: None }
                }
            }
        }
    }

    fn handle_fetch(
        &self,
        request_id: u64,
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body: &[u8],
        document_url: Option<&str>,
    ) -> BrokerResponse {
        let Ok(parsed) = Url::parse(url) else {
            return BrokerResponse::FetchDenied {
                request_id,
                reason: format!("invalid URL: {url}"),
            };
        };
        if let Err(err) = super::authorize_url(url, &self.capabilities) {
            return BrokerResponse::FetchDenied {
                request_id,
                reason: err.to_string(),
            };
        }
        // A renderer that doesn't name its page gets to see no more for it.
        let initiator = Initiator::script(document_url, Mode::Cors, RedirectMode::Follow);
        if let Err(err) =
            check_mixed_content(initiator.requester(), &parsed, FetchDestination::Connect)
        {
            return BrokerResponse::FetchDenied {
                request_id,
                reason: err.to_string(),
            };
        }
        let body_opt = (!body.is_empty()).then_some(body);
        match super::http::fetch_response_with_capabilities(
            url,
            method,
            body_opt,
            headers,
            &initiator,
            super::http::CredentialsMode::SameOrigin,
            &self.capabilities,
        ) {
            Ok(resp) => BrokerResponse::FetchOk {
                request_id,
                status: resp.status,
                status_text: resp.status_text,
                headers: resp.headers,
                body: resp.body.to_vec(),
            },
            Err(err) => BrokerResponse::FetchDenied {
                request_id,
                reason: err.to_string(),
            },
        }
    }
}
