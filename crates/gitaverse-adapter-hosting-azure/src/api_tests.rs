//! Port of the `AzureApi.values` part of `pagination.test.ts` (continuation-token paging), and
//! of the cursor helpers it relies on.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::block_on;
use gitaverse_hosting_common::json::JsonExt;
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Result, Secret};
use gitaverse_ports::{HttpClientPort, HttpRequest, ProviderContext, TokenSource};
use gitaverse_testing::{
    FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpRouteAnswer, RecordingLogger,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use url::Url;

use crate::api::{AzureApi, MAX_CONTINUATION_ITEMS, MAX_CONTINUATION_PAGES, decode_skip};
use crate::test_clock::ImmediateClock;
use crate::transport::{AzureRequest, RetryPolicy};

const URL: &str = "https://dev.azure.com/acme/_apis/things";

struct Pat;

impl TokenSource for Pat {
    fn token<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(std::future::ready(Ok(Some(Secret::new(
            "fake-azure-pat-0000",
        )))))
    }
}

fn page(
    values: &[Value],
    header_token: Option<&str>,
    body_token: Option<&str>,
) -> FakeHttpResponse {
    let mut body = json!({ "count": values.len(), "value": values });
    if let Some(t) = body_token {
        body["continuationToken"] = t.into();
    }
    let res = FakeHttpResponse::status(200)
        .header("content-type", "application/json")
        .body(body.to_string());
    match header_token {
        Some(t) => res.header("x-ms-continuationtoken", t),
        None => res,
    }
}

/// An `AzureApi` whose every request is answered by `answer(request, n)` (n is 1-based); the
/// requested URLs are recorded.
struct Rig {
    api: AzureApi,
    requests: Arc<Mutex<Vec<Url>>>,
}

impl Rig {
    fn requests(&self) -> Vec<Url> {
        self.requests.lock().unwrap().clone()
    }
}

fn rig(answer: impl Fn(&HttpRequest, usize) -> FakeHttpResponse + Send + Sync + 'static) -> Rig {
    let http = Arc::new(FakeHttpClient::new());
    let requests: Arc<Mutex<Vec<Url>>> = Arc::default();
    let seen = Arc::clone(&requests);
    http.route(
        HttpMatcher::predicate(|_| true),
        HttpRouteAnswer::from_fn(move |req| {
            let n = {
                let mut list = seen.lock().unwrap();
                list.push(Url::parse(&req.url).unwrap());
                list.len()
            };
            answer(req, n).into()
        }),
    );
    let ctx = ProviderContext {
        http: http as Arc<dyn HttpClientPort>,
        clock: Arc::new(ImmediateClock::default()),
        host: "dev.azure.com".into(),
        base_url: None,
        token: Arc::new(Pat),
    };
    let retry = RetryPolicy {
        max_retries: 3,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(1000),
        max_retry_after: Duration::from_millis(5000),
    };
    Rig {
        api: AzureApi::new(&ctx, retry),
        requests,
    }
}

fn query(u: &Url, key: &str) -> Option<String> {
    u.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// Serves `total` items `{ i }` in pages of `size`, with `ct-<offset>` header tokens.
fn serve(total: usize, size: usize) -> impl Fn(&HttpRequest, usize) -> FakeHttpResponse {
    move |req, _| {
        let token = query(&Url::parse(&req.url).unwrap(), "continuationToken");
        let start = token.map_or(0, |t| t[3..].parse().unwrap());
        let values: Vec<Value> = (start..total.min(start + size))
            .map(|i| json!({ "i": i }))
            .collect();
        let next = (start + size < total).then(|| format!("ct-{}", start + size));
        page(&values, next.as_deref(), None)
    }
}

fn values(
    r: &Rig,
    req: AzureRequest,
    opts: &CallOptions,
) -> Result<Vec<serde_json::Map<String, Value>>> {
    block_on(r.api.values(req, opts))
}

fn indexes(all: &[serde_json::Map<String, Value>]) -> Vec<u64> {
    all.iter().filter_map(|v| v.uint("i")).collect()
}

#[test]
fn follows_header_tokens_sends_them_back_as_continuation_token_and_keeps_the_order() {
    let r = rig(serve(7, 3));
    let all = values(
        &r,
        AzureRequest::get(URL).query("$top", 3),
        &CallOptions::default(),
    )
    .unwrap();
    assert_eq!(indexes(&all), [0, 1, 2, 3, 4, 5, 6]);
    let tokens: Vec<Option<String>> = r
        .requests()
        .iter()
        .map(|u| query(u, "continuationToken"))
        .collect();
    assert_eq!(tokens, [None, Some("ct-3".into()), Some("ct-6".into())]);
    // The caller's query and the api-version survive on every page.
    for u in r.requests() {
        assert_eq!(query(&u, "$top").as_deref(), Some("3"));
        assert_eq!(query(&u, "api-version").as_deref(), Some("7.1"));
    }
}

#[test]
fn accepts_a_continuation_token_in_the_body_when_the_header_is_absent() {
    let r = rig(|_, n| {
        if n == 1 {
            page(&[json!({ "i": 0 })], None, Some("b1"))
        } else {
            page(&[json!({ "i": 1 })], None, None)
        }
    });
    let all = values(&r, AzureRequest::get(URL), &CallOptions::default()).unwrap();
    assert_eq!(indexes(&all), [0, 1]);
    assert_eq!(
        query(&r.requests()[1], "continuationToken").as_deref(),
        Some("b1")
    );
}

#[test]
fn stops_on_an_empty_or_repeated_token_instead_of_looping() {
    let empty = rig(|_, _| page(&[json!({ "i": 0 })], Some(""), None));
    assert_eq!(
        values(&empty, AzureRequest::get(URL), &CallOptions::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(empty.requests().len(), 1);
    let stuck = rig(|_, _| page(&[json!({ "i": 0 })], Some("same"), None));
    assert_eq!(
        values(&stuck, AzureRequest::get(URL), &CallOptions::default())
            .unwrap()
            .len(),
        2
    );
    assert_eq!(stuck.requests().len(), 2);
}

#[test]
fn is_bounded_in_pages_and_items_and_logs_the_truncation() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    let pages = rig(|_, n| page(&[json!({ "i": n })], Some(&format!("t{n}")), None));
    let all = values(&pages, AzureRequest::get(URL), &CallOptions::default()).unwrap();
    assert_eq!(pages.requests().len(), MAX_CONTINUATION_PAGES);
    assert_eq!(all.len(), MAX_CONTINUATION_PAGES);
    assert_eq!(logger.find("azure.paging.truncated").len(), 1);

    let big: Vec<Value> = (0..4000).map(|i| json!({ "i": i })).collect();
    let items = rig(move |_, n| page(&big, Some(&format!("t{n}")), None));
    let capped = values(&items, AzureRequest::get(URL), &CallOptions::default()).unwrap();
    assert_eq!(capped.len(), MAX_CONTINUATION_ITEMS);
    assert_eq!(
        items.requests().len(),
        MAX_CONTINUATION_ITEMS.div_ceil(4000)
    );
}

#[test]
fn propagates_a_failure_on_a_later_page_and_a_non_object_body() {
    let r = rig(|_, n| {
        if n == 1 {
            page(&[json!({ "i": 0 })], Some("next"), None)
        } else {
            FakeHttpResponse::status(404)
                .body(r#"{"message":"gone","typeKey":"VssResourceNotFoundException"}"#)
        }
    });
    let res = values(&r, AzureRequest::get(URL), &CallOptions::default());
    assert_eq!(res.unwrap_err().code().as_str(), "NotFound");
    let bad = rig(|_, _| FakeHttpResponse::status(200).body("[1,2]"));
    let b = values(&bad, AzureRequest::get(URL), &CallOptions::default());
    assert_eq!(b.unwrap_err().code().as_str(), "ParseError");
}

#[test]
fn stops_paging_when_the_call_is_cancelled_between_pages() {
    let cancel = CancellationToken::new();
    let during = cancel.clone();
    let r = rig(move |_, n| {
        if n == 1 {
            during.cancel();
        }
        page(&[json!({ "i": n })], Some(&format!("t{n}")), None)
    });
    let res = values(
        &r,
        AzureRequest::get(URL),
        &CallOptions::with_cancel(cancel),
    );
    assert_eq!(res.unwrap_err().code().as_str(), "Cancelled");
    assert_eq!(r.requests().len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn collects_every_item_exactly_once_for_any_total_and_page_size(
        total in 0_usize..=60,
        // At most 30 pages: below the page cap.
        size in 2_usize..=9,
    ) {
        let r = rig(serve(total, size));
        let all = values(&r, AzureRequest::get(URL), &CallOptions::default()).unwrap();
        let expected: Vec<u64> = (0..u64::try_from(total).unwrap()).collect();
        prop_assert_eq!(indexes(&all), expected);
        prop_assert_eq!(r.requests().len(), total.div_ceil(size).max(1));
    }
}

#[test]
fn skip_cursors_round_trip_and_foreign_ones_are_invalid() {
    assert_eq!(decode_skip(None).unwrap(), 0);
    assert_eq!(decode_skip(Some("")).unwrap(), 0);
    assert_eq!(decode_skip(Some("skip:12")).unwrap(), 12);
    for bad in [
        "abc",
        "skip:-1",
        "skip:1e3",
        "skip:9999999999",
        "1",
        "skip:",
    ] {
        assert!(decode_skip(Some(bad)).is_err(), "{bad}");
    }
}
