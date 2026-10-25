//! HTTP client port (avatars in Round 1; hosting adapters later). Port of
//! `packages/ports/src/os/http.ts`.

use std::collections::BTreeMap;

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use serde::{Deserialize, Serialize};

/// Request methods the core uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    /// `GET`.
    Get,
    /// `HEAD`.
    Head,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl HttpMethod {
    /// The method token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// A request header value. Values that carry credentials are [`Secret`]s, never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderValue {
    /// A plain value.
    Plain(String),
    /// A credential.
    Secret(Secret),
}

impl From<String> for HeaderValue {
    fn from(value: String) -> Self {
        Self::Plain(value)
    }
}

impl From<&str> for HeaderValue {
    fn from(value: &str) -> Self {
        Self::Plain(value.to_owned())
    }
}

impl From<Secret> for HeaderValue {
    fn from(value: Secret) -> Self {
        Self::Secret(value)
    }
}

/// A request body (TypeScript's `Uint8Array | string`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpBody {
    /// Raw bytes.
    Bytes(Vec<u8>),
    /// UTF-8 text.
    Text(String),
}

impl HttpBody {
    /// The bytes sent on the wire.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::Text(text) => text.as_bytes(),
        }
    }
}

/// An outgoing request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// Method.
    pub method: HttpMethod,
    /// Absolute `http:` or `https:` URL.
    pub url: String,
    /// Request headers.
    pub headers: BTreeMap<String, HeaderValue>,
    /// Request body.
    pub body: Option<HttpBody>,
    /// Fail with `Io` instead of buffering a larger body.
    pub max_response_bytes: Option<u64>,
    /// Follow 3xx redirects.
    pub follow_redirects: bool,
}

impl HttpRequest {
    /// A request without headers or body that follows redirects (the TypeScript defaults).
    pub fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: BTreeMap::new(),
            body: None,
            max_response_bytes: None,
            follow_redirects: true,
        }
    }
}

/// A complete response. Any status is `Ok`; interpreting 4xx/5xx is the caller's job.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Header names in lower case; repeated headers joined with `, `.
    pub headers: BTreeMap<String, String>,
    /// Response body.
    pub body: Vec<u8>,
    /// Final URL after redirects.
    pub url: String,
}

/// Performs HTTP requests through the host's network stack (proxy and CA settings applied).
pub trait HttpClientPort: Send + Sync {
    /// Sends `request` and buffers the response.
    ///
    /// # Errors
    ///
    /// `Io` for network failures (`retryable`), `Timeout` when `opts.timeout` elapses,
    /// `Cancelled` on cancellation, `InvalidArgument` for a malformed URL.
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_default_to_following_redirects_and_hide_secret_headers() {
        let mut req = HttpRequest::new(HttpMethod::Get, "https://example.invalid/a");
        assert!(req.follow_redirects);
        req.headers.insert(
            "authorization".into(),
            Secret::new("Bearer ports-test-token").into(),
        );
        req.headers.insert("accept".into(), "image/png".into());
        let debug = format!("{req:?}");
        assert!(!debug.contains("ports-test-token"));
        assert!(debug.contains("image/png"));
        assert_eq!(HttpBody::Text("ab".into()).as_bytes(), b"ab");
        assert_eq!(HttpBody::Bytes(vec![1]).as_bytes(), [1]);
    }

    #[test]
    fn plain_header_values_convert_from_owned_strings() {
        let value = HeaderValue::from(String::from("text/plain"));
        assert!(matches!(value, HeaderValue::Plain(ref s) if s == "text/plain"));
    }

    #[test]
    fn methods_serialise_as_upper_case_tokens() {
        for m in [
            HttpMethod::Get,
            HttpMethod::Head,
            HttpMethod::Post,
            HttpMethod::Put,
            HttpMethod::Patch,
            HttpMethod::Delete,
        ] {
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        }
    }
}
