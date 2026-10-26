//! Routed [`HttpClientPort`]: canned responses per URL pattern, every request recorded (port of
//! `http/fake-http-client.ts`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{HttpClientPort, HttpMethod, HttpRequest, HttpResponse};
use regex::Regex;

use crate::fault::ErrorLike;
use crate::internal::lock;

/// A URL pattern: an exact URL or a regular expression searched in the URL.
#[derive(Debug, Clone)]
pub enum UrlPattern {
    /// The URL must equal this.
    Exact(String),
    /// The URL must contain a match.
    Regex(Regex),
}

impl UrlPattern {
    /// A regular-expression pattern; panics for an invalid expression.
    pub fn regex(pattern: &str) -> Self {
        Self::Regex(Regex::new(pattern).unwrap_or_else(|e| panic!("invalid URL regex: {e}")))
    }

    fn matches(&self, url: &str) -> bool {
        match self {
            Self::Exact(s) => s == url,
            Self::Regex(re) => re.is_match(url),
        }
    }
}

impl From<&str> for UrlPattern {
    fn from(url: &str) -> Self {
        Self::Exact(url.to_owned())
    }
}

impl From<Regex> for UrlPattern {
    fn from(re: Regex) -> Self {
        Self::Regex(re)
    }
}

type RequestPredicate = Arc<dyn Fn(&HttpRequest) -> bool + Send + Sync>;

/// Which requests a route serves: a URL pattern, method plus URL pattern, or a predicate.
#[derive(Clone)]
pub enum HttpMatcher {
    /// Any method, this URL pattern.
    Url(UrlPattern),
    /// This method (any when `None`) and URL pattern.
    Method {
        /// Required method.
        method: Option<HttpMethod>,
        /// URL pattern.
        url: UrlPattern,
    },
    /// A predicate over the request.
    Predicate(RequestPredicate),
}

impl HttpMatcher {
    /// Requests whose URL contains a match of `pattern` (panics for an invalid expression).
    pub fn regex(pattern: &str) -> Self {
        Self::Url(UrlPattern::regex(pattern))
    }

    /// Requests with `method` and a URL matching `url`.
    pub fn method(method: HttpMethod, url: impl Into<UrlPattern>) -> Self {
        Self::Method {
            method: Some(method),
            url: url.into(),
        }
    }

    /// Requests satisfying `predicate`.
    pub fn predicate(predicate: impl Fn(&HttpRequest) -> bool + Send + Sync + 'static) -> Self {
        Self::Predicate(Arc::new(predicate))
    }

    fn matches(&self, req: &HttpRequest) -> bool {
        match self {
            Self::Url(url) => url.matches(&req.url),
            Self::Method { method, url } => {
                method.is_none_or(|m| m == req.method) && url.matches(&req.url)
            }
            Self::Predicate(p) => p(req),
        }
    }
}

impl From<&str> for HttpMatcher {
    fn from(url: &str) -> Self {
        Self::Url(UrlPattern::from(url))
    }
}

impl From<Regex> for HttpMatcher {
    fn from(re: Regex) -> Self {
        Self::Url(UrlPattern::Regex(re))
    }
}

impl std::fmt::Debug for HttpMatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Url(u) => f.debug_tuple("Url").field(u).finish(),
            Self::Method { method, url } => f
                .debug_struct("Method")
                .field("method", method)
                .field("url", url)
                .finish(),
            Self::Predicate(_) => f.write_str("Predicate(..)"),
        }
    }
}

/// A canned response. Header names are lower-cased when served; `url` defaults to the request
/// URL.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeHttpResponse {
    /// Status code.
    pub status: u16,
    /// Response headers.
    pub headers: Vec<(String, String)>,
    /// Body bytes (a `&str` body is UTF-8).
    pub body: Vec<u8>,
    /// Final URL after redirects.
    pub url: Option<String>,
}

impl FakeHttpResponse {
    /// A response with `status`, no headers and an empty body.
    pub fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Sets the body.
    #[must_use]
    pub fn body(mut self, body: impl AsRef<[u8]>) -> Self {
        self.body = body.as_ref().to_vec();
        self
    }

    /// Sets the final URL.
    #[must_use]
    pub fn url(mut self, url: &str) -> Self {
        self.url = Some(url.to_owned());
        self
    }
}

/// What a route answers for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpOutcome {
    /// A response.
    Response(FakeHttpResponse),
    /// A failure (`Io`, `Timeout`, ...).
    Error(ErrorLike),
}

impl From<FakeHttpResponse> for HttpOutcome {
    fn from(r: FakeHttpResponse) -> Self {
        Self::Response(r)
    }
}

type Responder = Arc<dyn Fn(&HttpRequest) -> HttpOutcome + Send + Sync>;

/// What a route answers: a fixed outcome or a function of the request.
#[derive(Clone)]
pub enum HttpRouteAnswer {
    /// Always this outcome.
    Fixed(HttpOutcome),
    /// Computed per request.
    Dynamic(Responder),
}

impl HttpRouteAnswer {
    /// An answer computed from each request.
    pub fn from_fn(f: impl Fn(&HttpRequest) -> HttpOutcome + Send + Sync + 'static) -> Self {
        Self::Dynamic(Arc::new(f))
    }

    /// Always fails with `error`.
    pub fn error(error: impl Into<ErrorLike>) -> Self {
        Self::Fixed(HttpOutcome::Error(error.into()))
    }
}

impl From<FakeHttpResponse> for HttpRouteAnswer {
    fn from(r: FakeHttpResponse) -> Self {
        Self::Fixed(HttpOutcome::Response(r))
    }
}

impl From<HttpOutcome> for HttpRouteAnswer {
    fn from(o: HttpOutcome) -> Self {
        Self::Fixed(o)
    }
}

struct Route {
    matcher: HttpMatcher,
    answer: HttpRouteAnswer,
}

#[derive(Default)]
struct State {
    routes: Vec<Route>,
    requests: Vec<HttpRequest>,
    unmatched: Vec<HttpRequest>,
}

/// Serves requests from routes; the most recently added matching route wins, so a test can
/// override a default route. An unmatched request is `Err(Io)` (like a refused connection) and
/// is listed by [`unmatched`](Self::unmatched). A non-`http(s)` URL is `InvalidArgument`; a
/// body above `max_response_bytes` is `Io`; a cancelled token `Cancelled`.
#[derive(Default)]
pub struct FakeHttpClient {
    state: Mutex<State>,
}

impl std::fmt::Debug for FakeHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("FakeHttpClient")
            .field("routes", &state.routes.len())
            .field("requests", &state.requests.len())
            .finish()
    }
}

fn http_error(code: ErrorCode, key: &'static str, fallback: &'static str, url: &str) -> AppError {
    AppError::new(code, Message::new(key, fallback)).with_detail("url", url)
}

/// True for an absolute `http:` or `https:` URL with a host.
fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"));
    rest.is_some_and(|r| {
        let host = r.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains(' ')
    }) && !url.contains(char::is_whitespace)
}

impl FakeHttpClient {
    /// A client with no routes.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a route.
    pub fn route(&self, matcher: impl Into<HttpMatcher>, answer: impl Into<HttpRouteAnswer>) {
        lock(&self.state).routes.push(Route {
            matcher: matcher.into(),
            answer: answer.into(),
        });
    }

    /// Every request received, in order (including failed ones).
    pub fn requests(&self) -> Vec<HttpRequest> {
        lock(&self.state).requests.clone()
    }

    /// Requests no route matched.
    pub fn unmatched(&self) -> Vec<HttpRequest> {
        lock(&self.state).unmatched.clone()
    }

    fn serve(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        let answer = {
            let mut state = lock(&self.state);
            state.requests.push(req.clone());
            opts.cancel.check()?;
            if !is_http_url(&req.url) {
                return Err(http_error(
                    ErrorCode::InvalidArgument,
                    "testing.http.url",
                    "Not an absolute http(s) URL.",
                    &req.url,
                ));
            }
            let found = state
                .routes
                .iter()
                .rev()
                .find(|r| r.matcher.matches(req))
                .map(|r| r.answer.clone());
            let Some(answer) = found else {
                state.unmatched.push(req.clone());
                return Err(http_error(
                    ErrorCode::Io,
                    "testing.http.noRoute",
                    "FakeHttpClient: no route for this request.",
                    &req.url,
                )
                .with_detail("method", req.method.as_str()));
            };
            answer
        };
        let outcome = match answer {
            HttpRouteAnswer::Fixed(o) => o,
            HttpRouteAnswer::Dynamic(f) => f(req),
        };
        match outcome {
            HttpOutcome::Error(e) => Err(e.into_error("http")),
            HttpOutcome::Response(res) => Self::respond(req, res),
        }
    }

    fn respond(req: &HttpRequest, res: FakeHttpResponse) -> Result<HttpResponse> {
        if let Some(max) = req.max_response_bytes
            && u64::try_from(res.body.len()).unwrap_or(u64::MAX) > max
        {
            return Err(http_error(
                ErrorCode::Io,
                "testing.http.tooLarge",
                "The response body exceeds the size limit.",
                &req.url,
            )
            .with_detail("maxResponseBytes", max));
        }
        let headers: BTreeMap<String, String> = res
            .headers
            .into_iter()
            .map(|(k, v)| (k.to_lowercase(), v))
            .collect();
        Ok(HttpResponse {
            status: res.status,
            headers,
            body: res.body,
            url: res.url.unwrap_or_else(|| req.url.clone()),
        })
    }
}

impl HttpClientPort for FakeHttpClient {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(std::future::ready(self.serve(request, opts)))
    }
}

#[cfg(test)]
mod tests {
    //! Port of `http/fake-http-client.test.ts`.

    use gitaverse_kernel::{CancellationToken, Secret};
    use gitaverse_ports::{HeaderValue, HttpBody};
    use smol::block_on;

    use super::*;

    fn get(url: &str) -> HttpRequest {
        HttpRequest::new(HttpMethod::Get, url)
    }

    fn send(h: &FakeHttpClient, req: &HttpRequest) -> Result<HttpResponse> {
        block_on(h.request(req, &CallOptions::default()))
    }

    fn code(r: Result<HttpResponse>) -> ErrorCode {
        r.unwrap_err().code()
    }

    fn text(b: &[u8]) -> String {
        String::from_utf8(b.to_vec()).unwrap()
    }

    #[test]
    fn serves_an_exact_url_route_with_lower_cased_headers_and_the_request_url() {
        let h = FakeHttpClient::new();
        h.route(
            "https://example.com/a.png",
            FakeHttpResponse::status(200)
                .header("Content-Type", "image/png")
                .header("ETag", "x")
                .body([1u8, 2, 3]),
        );
        let r = send(&h, &get("https://example.com/a.png")).unwrap();
        assert_eq!(
            r,
            HttpResponse {
                status: 200,
                headers: [("content-type", "image/png"), ("etag", "x")]
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                body: vec![1, 2, 3],
                url: "https://example.com/a.png".to_owned(),
            }
        );
    }

    #[test]
    fn string_bodies_are_utf8_empty_body_by_default_url_override_for_redirects() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::regex("/text$"),
            FakeHttpResponse::status(200).body("héllo"),
        );
        h.route(
            HttpMatcher::regex("/empty$"),
            FakeHttpResponse::status(204).url("https://final.example/empty"),
        );
        assert_eq!(
            text(&send(&h, &get("http://x/text")).unwrap().body),
            "héllo"
        );
        let empty = send(&h, &get("http://x/empty")).unwrap();
        assert!(empty.body.is_empty());
        assert_eq!(empty.url, "https://final.example/empty");
    }

    #[test]
    fn non_2xx_statuses_are_ok() {
        let h = FakeHttpClient::new();
        h.route(HttpMatcher::regex("."), FakeHttpResponse::status(404));
        assert_eq!(send(&h, &get("https://x/")).unwrap().status, 404);
    }

    #[test]
    fn the_most_recently_added_matching_route_wins() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::regex("example"),
            FakeHttpResponse::status(200).body("default"),
        );
        h.route(
            "https://example.com/special",
            FakeHttpResponse::status(200).body("override"),
        );
        let special = send(&h, &get("https://example.com/special")).unwrap();
        let other = send(&h, &get("https://example.com/other")).unwrap();
        assert_eq!(text(&special.body), "override");
        assert_eq!(text(&other.body), "default");
    }

    #[test]
    fn method_plus_url_matchers_and_predicates() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::Method {
                method: None,
                url: "https://h/api".into(),
            },
            FakeHttpResponse::status(200),
        );
        h.route(
            HttpMatcher::method(HttpMethod::Post, UrlPattern::regex("api")),
            FakeHttpResponse::status(201),
        );
        h.route(
            HttpMatcher::predicate(|r| r.headers.contains_key("x-test")),
            FakeHttpResponse::status(418),
        );
        let post = HttpRequest::new(HttpMethod::Post, "https://h/api");
        assert_eq!(send(&h, &post).unwrap().status, 201);
        assert_eq!(send(&h, &get("https://h/api")).unwrap().status, 200);
        let mut tagged = get("https://z/");
        tagged.headers.insert("x-test".into(), "1".into());
        assert_eq!(send(&h, &tagged).unwrap().status, 418);
    }

    #[test]
    fn routes_can_answer_with_a_function_of_the_request_or_an_error() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::regex("echo"),
            HttpRouteAnswer::from_fn(|req| {
                let body = req
                    .body
                    .as_ref()
                    .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
                    .unwrap_or_default();
                FakeHttpResponse::status(200)
                    .body(format!("{} {body}", req.method.as_str()))
                    .into()
            }),
        );
        h.route(
            HttpMatcher::regex("down"),
            HttpRouteAnswer::error(ErrorCode::Io),
        );
        h.route(
            HttpMatcher::regex("slow"),
            HttpRouteAnswer::from_fn(|req| {
                if req.method == HttpMethod::Head {
                    FakeHttpResponse::status(200).into()
                } else {
                    HttpOutcome::Error(ErrorCode::Timeout.into())
                }
            }),
        );
        let mut put = HttpRequest::new(HttpMethod::Put, "https://h/echo");
        put.body = Some(HttpBody::Text("x".into()));
        assert_eq!(text(&send(&h, &put).unwrap().body), "PUT x");
        assert_eq!(code(send(&h, &get("https://h/down"))), ErrorCode::Io);
        assert_eq!(code(send(&h, &get("https://h/slow"))), ErrorCode::Timeout);
        assert!(send(&h, &HttpRequest::new(HttpMethod::Head, "https://h/slow")).is_ok());
    }

    #[test]
    fn unmatched_requests_are_err_io_and_listed() {
        let h = FakeHttpClient::new();
        assert_eq!(
            code(send(&h, &get("https://nowhere.example/"))),
            ErrorCode::Io
        );
        let urls: Vec<String> = h.unmatched().into_iter().map(|r| r.url).collect();
        assert_eq!(urls, ["https://nowhere.example/"]);
    }

    #[test]
    fn malformed_and_non_http_urls_are_invalid_argument() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::predicate(|_| true),
            FakeHttpResponse::status(200),
        );
        assert_eq!(
            code(send(&h, &get("not a url"))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(send(&h, &get("file:///etc/passwd"))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(send(&h, &get("/relative"))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn enforces_max_response_bytes() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::regex("."),
            FakeHttpResponse::status(200).body([0u8; 10]),
        );
        let mut req = get("https://h/x");
        req.max_response_bytes = Some(9);
        assert_eq!(code(send(&h, &req)), ErrorCode::Io);
        req.max_response_bytes = Some(10);
        assert!(send(&h, &req).is_ok());
    }

    #[test]
    fn an_aborted_signal_is_cancelled_every_request_is_recorded_secrets_kept_as_given() {
        let h = FakeHttpClient::new();
        h.route(HttpMatcher::regex("."), FakeHttpResponse::status(200));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let token = Secret::new("t0k3n-fake-http");
        let mut req = get("https://h/");
        req.headers
            .insert("authorization".into(), HeaderValue::Secret(token.clone()));
        let aborted = block_on(h.request(&req, &CallOptions::with_cancel(cancel)));
        assert_eq!(code(aborted), ErrorCode::Cancelled);
        send(&h, &req).unwrap();
        let requests = h.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1].headers.get("authorization"),
            Some(&HeaderValue::Secret(token))
        );
    }

    #[test]
    fn returned_bodies_are_copies() {
        let h = FakeHttpClient::new();
        h.route(
            HttpMatcher::regex("."),
            FakeHttpResponse::status(200).body([1u8]),
        );
        let mut r = send(&h, &get("https://h/")).unwrap();
        r.body[0] = 9;
        assert_eq!(send(&h, &get("https://h/")).unwrap().body, [1]);
    }
}
