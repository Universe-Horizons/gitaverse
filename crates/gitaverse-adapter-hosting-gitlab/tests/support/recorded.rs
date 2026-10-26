//! A recorded-shape GitLab server on `FakeHttpClient` (port of
//! `__fixtures__/recorded-gitlab.ts`, a `MockAgent` there): answers the exchanges the shared
//! provider contract performs, from the payload files, for gitlab.com and for a self-managed
//! instance with a relative URL root. The router checks the credentials the adapter sends.

use std::collections::BTreeMap;

use gitaverse_ports::{HeaderValue, HttpRequest};
use gitaverse_testing::{
    FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
};
use serde_json::json;
use url::Url;

use super::payload_text;

pub const RATE_LIMITED_TOKEN: &str = "glpat-FAKE-ratelimited";
pub const BAD_TOKEN: &str = "glpat-FAKE-revoked";

const SHA: &str = "b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3";
const PROJECT: &str = "projects/acme%2Fplatform%2Fapp";

pub const RAW_DIFF: &str = "diff --git a/src/a.ts b/src/a.ts
index 83db48f..bf2a2c1 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -1 +1 @@
-old
+new
";

fn j(status: u16, body: &str) -> FakeHttpResponse {
    FakeHttpResponse::status(status)
        .header("content-type", "application/json")
        .body(body)
}

fn jv(status: u16, body: &serde_json::Value) -> FakeHttpResponse {
    j(status, &body.to_string())
}

fn authorization(req: &HttpRequest) -> Option<String> {
    req.headers.get("authorization").map(|v| match v {
        HeaderValue::Plain(t) => t.clone(),
        HeaderValue::Secret(s) => s.expose().to_owned(),
    })
}

/// The answer of the recorded server for `req` (`origin` like `https://gitlab.com`, `root`
/// `""` or `/gitlab`).
fn route(origin: &str, root: &str, req: &HttpRequest) -> FakeHttpResponse {
    let web = format!("{origin}{root}");
    let text = |name: &str| payload_text(name).replace("https://gitlab.com", &web);
    let url = Url::parse(&req.url).unwrap();
    let prefix = format!("{root}/api/v4/");
    let p = url
        .path()
        .strip_prefix(&prefix)
        .unwrap_or_default()
        .to_owned();
    let q: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
    let auth = authorization(req);
    if auth.as_deref() == Some(&format!("Bearer {BAD_TOKEN}")) {
        return jv(401, &json!({ "message": "401 Unauthorized" }));
    }
    if auth.as_deref() == Some(&format!("Bearer {RATE_LIMITED_TOKEN}")) {
        return jv(429, &json!({ "message": "Retry later" }))
            .header("retry-after", "30")
            .header("ratelimit-limit", "2000");
    }
    if req.method.as_str() != "GET" {
        return jv(405, &json!({ "message": "405 Method Not Allowed" }));
    }
    if p == "user" {
        return match auth {
            None => jv(401, &json!({ "message": "401 Unauthorized" })),
            Some(_) => j(200, &text("user")),
        };
    }
    if p == PROJECT {
        return j(200, &text("project"));
    }
    if p.starts_with("projects/acme%2Fplatform%2Fmissing") {
        return jv(404, &json!({ "message": "404 Project Not Found" }));
    }
    let Some(rest) = p.strip_prefix(&format!("{PROJECT}/")) else {
        return jv(404, &json!({ "message": "404 Not Found" }));
    };
    let get = |k: &str| q.get(k).map(String::as_str);
    match rest {
        "merge_requests" => {
            if get("state") == Some("all") && get("per_page") == Some("1") {
                return if get("page") == Some("2") {
                    j(200, &format!("[{}]", text("mr-merged")))
                        .header("x-page", "2")
                        .header("x-next-page", "")
                } else {
                    j(200, &format!("[{}]", text("mr-open")))
                        .header("x-page", "1")
                        .header("x-next-page", "2")
                };
            }
            j(200, &format!("[{}]", text("mr-open")))
                .header("x-page", "1")
                .header("x-next-page", "")
        }
        "merge_requests/7" => j(200, &text("mr-open")),
        "merge_requests/7/approvals" => jv(200, &json!({ "approved_by": [], "approvals_left": 1 })),
        "merge_requests/7/raw_diffs" => FakeHttpResponse::status(200)
            .header("content-type", "text/plain")
            .body(RAW_DIFF),
        r if r.starts_with("merge_requests/") => {
            jv(404, &json!({ "message": "404 Merge Request Not Found" }))
        }
        "issues" => j(200, &format!("[{}]", text("issue"))).header("x-next-page", ""),
        "issues/3" => j(200, &text("issue")),
        r if r.starts_with("issues/") => jv(404, &json!({ "message": "404 Not found" })),
        r if r == format!("repository/commits/{SHA}") => {
            jv(200, &json!({ "id": SHA, "short_id": &SHA[..8] }))
        }
        r if r == format!("repository/commits/{SHA}/statuses") => {
            j(200, &text("statuses")).header("x-next-page", "")
        }
        "pipelines" => jv(
            200,
            &json!([{
                "id": 9,
                "sha": SHA,
                "status": "running",
                "web_url": format!("{web}/acme/platform/app/-/pipelines/9")
            }]),
        ),
        "templates/merge_requests" => jv(200, &json!([])),
        _ => jv(404, &json!({ "message": "404 Not Found" })),
    }
}

/// A `FakeHttpClient` serving the recorded GitLab API at `origin` + `root`; nothing else
/// answers.
pub fn recorded_gitlab(origin: &str, root: &str) -> FakeHttpClient {
    let http = FakeHttpClient::new();
    let prefix = format!("{origin}{root}/api/v4/");
    let (origin, root) = (origin.to_owned(), root.to_owned());
    http.route(
        HttpMatcher::predicate(move |req| req.url.starts_with(&prefix)),
        HttpRouteAnswer::from_fn(move |req| HttpOutcome::Response(route(&origin, &root, req))),
    );
    http
}
