//! What page script may see of a response: its type and filtered head,
//! <https://fetch.spec.whatwg.org/#concept-filtered-response>.

use url::Url;

use super::http::{CredentialsMode, ResponseHead};
use super::initiator::{Initiator, Mode, RedirectMode};
use super::origin_policy::{check_cors_response, filter_cors_response_headers, is_same_origin};

/// <https://fetch.spec.whatwg.org/#concept-response-type>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponseType {
    Basic,
    Cors,
    Opaque,
    OpaqueRedirect,
}

impl ResponseType {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Cors => "cors",
            Self::Opaque => "opaque",
            Self::OpaqueRedirect => "opaqueredirect",
        }
    }

    /// Whether script gets neither status, headers nor body.
    pub(crate) fn is_opaque(self) -> bool {
        matches!(self, Self::Opaque | Self::OpaqueRedirect)
    }
}

/// Filters `head`, the answer to a request for `request_url`, for script on
/// the page that asked, or says why it must not see it.
pub(crate) fn filter(
    initiator: &Initiator,
    credentials: CredentialsMode,
    request_url: &str,
    head: &mut ResponseHead,
) -> Result<ResponseType, String> {
    let final_url = head.final_url.as_deref().unwrap_or(request_url);
    let (Ok(requested), Ok(answered)) = (Url::parse(request_url), Url::parse(final_url)) else {
        return Err(format!("invalid URL: {final_url}"));
    };
    if requested.scheme() == "data" {
        return Ok(ResponseType::Basic);
    }
    let document = initiator.document();
    // The first URL on another origin: once a redirect left the page's
    // origin, the response is a cross-origin one.
    let foreign = [&requested, &answered]
        .into_iter()
        .find(|url| document.is_some_and(|document| !is_same_origin(document, url)));
    if foreign.is_some() && initiator.mode() == Mode::NoCors {
        *head = ResponseHead {
            status: 0,
            status_text: String::new(),
            headers: Vec::new(),
            final_url: Some(String::new()),
        };
        return Ok(ResponseType::Opaque);
    }
    let include = match foreign {
        Some(_) => credentials == CredentialsMode::Include,
        None => credentials != CredentialsMode::Omit,
    };
    let checked = foreign.unwrap_or(&answered);
    check_cors_response(document, checked, include, &head.headers).map_err(|e| e.to_string())?;
    if initiator.redirect() == RedirectMode::Manual
        && matches!(head.status, 301 | 302 | 303 | 307 | 308)
    {
        *head = ResponseHead {
            status: 0,
            status_text: String::new(),
            headers: Vec::new(),
            final_url: Some(request_url.to_string()),
        };
        return Ok(ResponseType::OpaqueRedirect);
    }
    head.headers = filter_cors_response_headers(document, checked, include, &head.headers);
    Ok(match foreign {
        Some(_) => ResponseType::Cors,
        None => ResponseType::Basic,
    })
}
