//! An `HttpClientPort` that answers from a script, for client-level tests (port of
//! `__fixtures__/scripted-http.ts`), and the token sources of the tests. Shared by the unit
//! tests of `src/client.rs` (through `#[path]`) and the integration tests.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test target uses a different subset of these helpers"
)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{HeaderValue, HttpClientPort, HttpRequest, HttpResponse, TokenSource};
use serde_json::Value;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A scripted network failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// A retryable `Io` error ("network down").
    Io,
    /// `Timeout`.
    Timeout,
    /// `Cancelled`.
    Cancelled,
}

/// One scripted answer.
#[derive(Clone)]
pub enum Step {
    /// A response.
    Respond {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// A failure of the HTTP port.
    Fail(Failure),
    /// An answer computed from the request.
    Dynamic(Arc<dyn Fn(&HttpRequest) -> Step + Send + Sync>),
}

impl Step {
    /// A response with `status`, no headers and an empty body.
    pub fn status(status: u16) -> Self {
        Self::Respond {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let Self::Respond { headers, .. } = &mut self {
            headers.push((name.to_owned(), value.to_owned()));
        }
        self
    }

    /// Sets the body.
    #[must_use]
    pub fn body(mut self, text: impl AsRef<[u8]>) -> Self {
        if let Self::Respond { body, .. } = &mut self {
            *body = text.as_ref().to_vec();
        }
        self
    }

    /// An answer computed from the request.
    pub fn dynamic(f: impl Fn(&HttpRequest) -> Step + Send + Sync + 'static) -> Self {
        Self::Dynamic(Arc::new(f))
    }
}

/// TS `json(status, body, headers)`.
pub fn json(status: u16, body: &Value, headers: &[(&str, &str)]) -> Step {
    let mut step = Step::status(status)
        .header("content-type", "application/json")
        .body(body.to_string());
    for (k, v) in headers {
        step = step.header(k, v);
    }
    step
}

/// A 3xx with a `Location`.
pub fn moved(status: u16, location: &str) -> Step {
    Step::status(status).header("location", location)
}

/// Answers each request with the next step, then with the fallback; an unscripted request
/// panics (a broken test).
pub struct ScriptedHttp {
    steps: Mutex<VecDeque<Step>>,
    fallback: Option<Step>,
    requests: Mutex<Vec<HttpRequest>>,
    options: Mutex<Vec<CallOptions>>,
}

impl ScriptedHttp {
    /// Answers with `steps` in order.
    pub fn new(steps: Vec<Step>) -> Self {
        Self::with_fallback(steps, None)
    }

    /// Answers with `steps`, then with `fallback` forever.
    pub fn with_fallback(steps: Vec<Step>, fallback: Option<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            fallback,
            requests: Mutex::new(Vec::new()),
            options: Mutex::new(Vec::new()),
        }
    }

    /// Every request received.
    pub fn requests(&self) -> Vec<HttpRequest> {
        lock(&self.requests).clone()
    }

    /// The call options of every request.
    pub fn options(&self) -> Vec<CallOptions> {
        lock(&self.options).clone()
    }

    fn serve(&self, req: &HttpRequest, opts: &CallOptions) -> Result<HttpResponse> {
        lock(&self.requests).push(req.clone());
        lock(&self.options).push(opts.clone());
        opts.cancel.check()?;
        let next = lock(&self.steps)
            .pop_front()
            .or_else(|| self.fallback.clone());
        let Some(mut step) = next else {
            panic!("unscripted request {} {}", req.method.as_str(), req.url);
        };
        while let Step::Dynamic(f) = step {
            step = f(req);
        }
        match step {
            Step::Respond {
                status,
                headers,
                body,
            } => Ok(HttpResponse {
                status,
                headers: headers
                    .into_iter()
                    .map(|(k, v)| (k.to_lowercase(), v))
                    .collect::<BTreeMap<_, _>>(),
                body,
                url: req.url.clone(),
            }),
            Step::Fail(Failure::Io) => {
                Err(AppError::new(ErrorCode::Io, Message::new("t", "network down")).retryable(true))
            }
            Step::Fail(Failure::Timeout) => Err(AppError::timeout(Duration::from_millis(1))),
            Step::Fail(Failure::Cancelled) => Err(AppError::cancelled()),
            Step::Dynamic(_) => unreachable!("resolved above"),
        }
    }
}

impl HttpClientPort for ScriptedHttp {
    fn request<'a>(
        &'a self,
        request: &'a HttpRequest,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HttpResponse>> {
        Box::pin(std::future::ready(self.serve(request, opts)))
    }
}

/// The value of a request header, secrets included (tests only).
pub fn header(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers.get(name).map(|v| match v {
        HeaderValue::Plain(text) => text.clone(),
        HeaderValue::Secret(secret) => secret.expose().to_owned(),
    })
}

/// The request body as text.
pub fn body_text(req: &HttpRequest) -> Option<String> {
    req.body
        .as_ref()
        .map(|b| String::from_utf8_lossy(b.as_bytes()).into_owned())
}

/// The request body as JSON (`{}` when absent).
pub fn body_json(req: &HttpRequest) -> Value {
    body_text(req).map_or_else(
        || Value::Object(serde_json::Map::new()),
        |t| serde_json::from_str(&t).unwrap(),
    )
}

type TokenFn = dyn Fn() -> Result<Option<Secret>> + Send + Sync;

/// A token source answering with a function (TS `token: async () => ...`).
pub struct FnToken(Box<TokenFn>);

impl FnToken {
    /// Answers with `f()` on every call.
    pub fn new(f: impl Fn() -> Result<Option<Secret>> + Send + Sync + 'static) -> Self {
        Self(Box::new(f))
    }

    /// Always `token` (anonymous for `None`), as a fresh `Secret` per call.
    pub fn fixed(token: Option<&str>) -> Self {
        let token = token.map(str::to_owned);
        Self::new(move || Ok(token.as_deref().map(Secret::new)))
    }
}

impl TokenSource for FnToken {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready((self.0)()))
    }
}
