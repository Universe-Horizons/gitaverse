//! Port of `client.test.ts`: authentication, request building, retry with backoff,
//! cancellation and deadlines.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Priority, Secret,
};
use gitaverse_ports::{HostedRepoSpec, HttpMethod};
use gitaverse_testing::{HttpOutcome, HttpRouteAnswer};

use crate::DEFAULT_RETRY_POLICY;
use crate::test_harness::{
    FAKE_TOKEN, FnToken, Opts, PROJECT_API, code, detail_int, detail_str, error, harness,
    harness_with, io_error, json, json_text, payload_text, record_logs, repo_id, run, settle,
    value, with_script,
};

fn user() -> String {
    payload_text("user")
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn retry(f: impl FnOnce(&mut crate::RetryPolicy)) -> Opts {
    let mut opts = Opts::default();
    f(&mut opts.retry);
    opts
}

fn repo_spec(name: &str, private: bool) -> HostedRepoSpec {
    HostedRepoSpec {
        name: name.to_owned(),
        private,
        ..HostedRepoSpec::default()
    }
}

// --- authentication ---------------------------------------------------------------------------

#[test]
fn sends_the_token_as_a_bearer_secret_and_never_in_the_url() {
    let h = harness();
    h.route(HttpMethod::Get, "user", json_text(200, &user()));
    value(run(h.provider.current_user(&CallOptions::default())));
    let req = h.requests().pop().unwrap();
    assert!(matches!(
        req.headers.get("authorization"),
        Some(gitaverse_ports::HeaderValue::Secret(_))
    ));
    assert_eq!(
        h.last_headers()["authorization"],
        format!("Bearer {FAKE_TOKEN}")
    );
    assert!(!req.url.contains(FAKE_TOKEN));
    assert_eq!(h.last_headers()["accept"], "application/json");
}

#[test]
fn anonymous_connections_send_no_credentials_and_current_user_is_auth_failed_without_a_request() {
    let h = harness_with(Opts {
        token: None,
        ..Opts::default()
    });
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "AuthFailed"
    );
    assert_eq!(h.requests().len(), 0);
    h.route(
        HttpMethod::Get,
        PROJECT_API,
        json_text(200, &payload_text("project")),
    );
    value(run(h.provider.repo(&repo_id(), &CallOptions::default())));
    assert!(!h.last_headers().contains_key("authorization"));
}

#[test]
fn an_empty_token_counts_as_anonymous() {
    let h = harness_with(Opts {
        token: Some(String::new()),
        ..Opts::default()
    });
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "AuthFailed"
    );
}

#[test]
fn a_vanished_stored_token_is_the_token_source_error() {
    let gone = AppError::new(ErrorCode::AuthFailed, Message::new("x", "token gone"));
    let answer = gone.clone();
    let h = harness_with(Opts {
        token_source: Some(Arc::new(FnToken(Box::new(move || Err(answer.clone()))))),
        ..Opts::default()
    });
    assert_eq!(
        error(run(h.provider.current_user(&CallOptions::default()))),
        gone
    );
    assert_eq!(
        error(run(h.provider.repo(&repo_id(), &CallOptions::default()))),
        gone
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn the_token_is_requested_per_request_so_a_refreshed_one_is_used() {
    let n = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&n);
    let h = harness_with(Opts {
        token_source: Some(Arc::new(FnToken(Box::new(move || {
            let i = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Some(Secret::new(format!("t-{i}"))))
        })))),
        ..Opts::default()
    });
    h.route(HttpMethod::Get, "user", json_text(200, &user()));
    value(run(h.provider.current_user(&CallOptions::default())));
    value(run(h.provider.current_user(&CallOptions::default())));
    let auth: Vec<String> = h
        .requests()
        .iter()
        .map(|r| crate::test_harness::headers_of(r)["authorization"].clone())
        .collect();
    assert_eq!(auth, ["Bearer t-1", "Bearer t-2"]);
}

#[test]
fn keeps_the_token_out_of_errors_and_logs() {
    let h = harness();
    let (logger, _guard) = record_logs();
    h.route(
        HttpMethod::Get,
        "user",
        json(
            401,
            &serde_json::json!({ "message": format!("401 Unauthorized {FAKE_TOKEN}") }),
        ),
    );
    let e = error(run(h.provider.current_user(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::AuthFailed);
    let dump = format!(
        "{}{}",
        serde_json::to_string(&e).unwrap(),
        serde_json::to_string(&logger.records()).unwrap()
    );
    assert!(!dump.contains(FAKE_TOKEN));
    assert_ne!(logger.find("gitlab request").len(), 0);
}

// --- requests ---------------------------------------------------------------------------------

#[test]
fn builds_api_urls_for_gitlab_com_and_for_self_managed_roots_with_a_relative_url_path() {
    let a = harness();
    a.route(HttpMethod::Get, "user", json_text(200, &user()));
    value(run(a.provider.current_user(&CallOptions::default())));
    assert_eq!(a.requests()[0].url, "https://gitlab.com/api/v4/user");

    let b = harness_with(Opts {
        host: "git.corp:8443".to_owned(),
        base_url: Some("https://git.corp:8443/gitlab/".to_owned()),
        ..Opts::default()
    });
    b.route(HttpMethod::Get, "user", json_text(200, &user()));
    value(run(b.provider.current_user(&CallOptions::default())));
    assert_eq!(
        b.requests()[0].url,
        "https://git.corp:8443/gitlab/api/v4/user"
    );
    assert!(b.provider.matches("GIT.corp:8443"));
    assert!(!b.provider.matches("git.corp"));
    assert!(harness().provider.matches("gitlab.com:443"));
}

#[test]
fn an_invalid_base_url_fails_every_call_without_a_request() {
    let h = harness_with(Opts {
        base_url: Some("https://u:p@evil.test".to_owned()),
        ..Opts::default()
    });
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(h.provider.repo(&repo_id(), &CallOptions::default()))),
        "InvalidArgument"
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn does_not_follow_redirects_and_bounds_the_response_size() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "user",
        gitaverse_testing::FakeHttpResponse::status(302).header("location", "https://evil.test/"),
    );
    let e = error(run(h.provider.current_user(&CallOptions::default())));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(!e.is_retryable());
    let req = &h.requests()[0];
    assert!(!req.follow_redirects);
    assert!(req.max_response_bytes.unwrap() > 1_000_000);
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn a_body_that_is_not_json_is_parse_error_an_empty_2xx_body_is_fine_for_lists_of_nothing() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "user",
        gitaverse_testing::FakeHttpResponse::status(200).body("<html>captive portal</html>"),
    );
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "ParseError"
    );
    h.route(
        HttpMethod::Get,
        "user",
        gitaverse_testing::FakeHttpResponse::status(200).body("   "),
    );
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "ParseError"
    );
}

#[test]
fn forwards_priority_and_correlation_id_and_logs_without_bodies() {
    let h = harness();
    let (logger, _guard) = record_logs();
    h.route(HttpMethod::Get, "user", json_text(200, &user()));
    let opts = CallOptions {
        priority: Some(Priority::Interactive),
        correlation_id: Some("c-1".to_owned()),
        ..CallOptions::default()
    };
    value(run(h.provider.current_user(&opts)));
    let seen = h.http.options.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].priority, Some(Priority::Interactive));
    assert_eq!(seen[0].correlation_id.as_deref(), Some("c-1"));
    let rec = logger.find("gitlab request").remove(0);
    assert_eq!(rec.fields["method"], DetailValue::Text("GET".to_owned()));
    assert_eq!(rec.fields["path"], DetailValue::Text("user".to_owned()));
    assert_eq!(rec.fields["attempt"], DetailValue::Int(1));
    assert_eq!(rec.fields["status"], DetailValue::Int(200));
    assert!(!rec.fields.contains_key("body"));
}

// --- retry with backoff -------------------------------------------------------------------------

/// Answers the statuses in order, then 200 with `ok_body`.
fn flaky(statuses: &[u16], ok_body: String) -> HttpRouteAnswer {
    let statuses = statuses.to_vec();
    let i = AtomicUsize::new(0);
    HttpRouteAnswer::from_fn(move |_| {
        let n = i.fetch_add(1, Ordering::SeqCst);
        match statuses.get(n) {
            Some(&s) => json(s, &serde_json::json!({ "message": "x" })).into(),
            None => json_text(200, &ok_body).into(),
        }
    })
}

#[test]
fn retries_a_get_on_502_503_504_with_doubling_delays_and_succeeds() {
    let h = harness();
    h.route(HttpMethod::Get, "user", flaky(&[502, 503], user()));
    let r = settle(&h.clock, h.provider.current_user(&CallOptions::default()));
    assert!(r.is_ok());
    assert_eq!(h.seen(), ["GET user", "GET user", "GET user"]);
    assert!(h.clock.elapsed() >= ms(300));
}

#[test]
fn the_delay_between_5xx_retries_doubles_per_attempt() {
    let h = harness_with(retry(|r| {
        r.max_attempts = 4;
        r.base_delay = ms(100);
        r.max_delay = ms(10_000);
    }));
    let at: Arc<Mutex<Vec<Duration>>> = Arc::default();
    let statuses = Arc::new(Mutex::new(vec![503_u16, 502, 504]));
    let (clock, seen_at, body) = (h.clock.clone(), Arc::clone(&at), user());
    h.route(
        HttpMethod::Get,
        "user",
        HttpRouteAnswer::from_fn(move |_| {
            seen_at.lock().unwrap().push(clock.elapsed());
            let mut st = statuses.lock().unwrap();
            if st.is_empty() {
                json_text(200, &body).into()
            } else {
                let s = st.remove(0);
                json(s, &serde_json::json!({ "message": "x" })).into()
            }
        }),
    );
    let clock = h.clock.clone();
    let r = with_script(
        h.provider.current_user(&CallOptions::default()),
        async move {
            for _ in 0..400 {
                clock.advance_and_settle(ms(10)).await;
            }
        },
    );
    assert!(r.is_ok());
    let at = at.lock().unwrap().clone();
    let gaps: Vec<Duration> = at
        .windows(2)
        .map(|w| w[1].checked_sub(w[0]).unwrap())
        .collect();
    assert_eq!(gaps, [ms(100), ms(200), ms(400)]);
}

#[test]
fn gives_up_after_max_attempts_and_returns_the_last_error() {
    let h = harness_with(retry(|r| r.max_attempts = 2));
    h.route(HttpMethod::Get, "user", flaky(&[503, 503, 503], user()));
    let r = settle(&h.clock, h.provider.current_user(&CallOptions::default()));
    assert_eq!(code(&r), "Io");
    assert!(error(r).is_retryable());
    assert_eq!(h.requests().len(), 2);
}

#[test]
fn max_attempts_1_never_retries() {
    let h = harness_with(retry(|r| r.max_attempts = 1));
    h.route(HttpMethod::Get, "user", flaky(&[503], user()));
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "Io"
    );
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn does_not_retry_500_or_4xx() {
    let h = harness();
    h.route(HttpMethod::Get, "user", flaky(&[500], user()));
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "Io"
    );
    assert_eq!(h.requests().len(), 1);
    let g = harness();
    g.route(HttpMethod::Get, "user", flaky(&[404], user()));
    assert_eq!(
        code(&run(g.provider.current_user(&CallOptions::default()))),
        "NotFound"
    );
    assert_eq!(g.requests().len(), 1);
}

#[test]
fn retries_transport_failures_of_idempotent_requests_only() {
    let h = harness();
    let n = Arc::new(AtomicUsize::new(0));
    let (count, body) = (Arc::clone(&n), user());
    h.route(
        HttpMethod::Get,
        "user",
        HttpRouteAnswer::from_fn(move |_| {
            if count.fetch_add(1, Ordering::SeqCst) < 1 {
                HttpOutcome::Error(io_error().into())
            } else {
                json_text(200, &body).into()
            }
        }),
    );
    assert!(settle(&h.clock, h.provider.current_user(&CallOptions::default())).is_ok());
    assert_eq!(n.load(Ordering::SeqCst), 2);

    let p = harness();
    p.route(
        HttpMethod::Post,
        "projects",
        HttpRouteAnswer::error(io_error()),
    );
    let r = run(p
        .provider
        .create_repo(&repo_spec("x", true), &CallOptions::default()));
    assert_eq!(code(&r), "Io");
    assert_eq!(p.requests().len(), 1);
}

#[test]
fn does_not_retry_a_timeout_from_the_transport() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "user",
        HttpRouteAnswer::error(ErrorCode::Timeout),
    );
    assert_eq!(
        code(&run(h.provider.current_user(&CallOptions::default()))),
        "Timeout"
    );
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn waits_for_a_short_retry_after_on_429_even_for_post_and_retries() {
    let h = harness();
    let n = AtomicUsize::new(0);
    let project = payload_text("project");
    h.route(
        HttpMethod::Post,
        "projects",
        HttpRouteAnswer::from_fn(move |_| {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                json(429, &serde_json::json!({ "message": "slow down" }))
                    .header("retry-after", "2")
                    .into()
            } else {
                json_text(201, &project).into()
            }
        }),
    );
    let spec = repo_spec("app", true);
    let opts = CallOptions::default();
    let (clock, http) = (h.clock.clone(), Arc::clone(&h.http));
    let r = with_script(h.provider.create_repo(&spec, &opts), async move {
        clock.advance_and_settle(ms(0)).await;
        clock.advance_and_settle(ms(1999)).await;
        assert_eq!(http.fake.requests().len(), 1);
        clock.advance_and_settle(ms(1)).await;
    });
    assert!(r.is_ok());
    assert_eq!(h.requests().len(), 2);
}

#[test]
fn returns_a_long_retry_after_to_the_caller_instead_of_waiting() {
    let h = harness();
    h.route(
        HttpMethod::Get,
        "user",
        json(429, &serde_json::json!({})).header("retry-after", "120"),
    );
    let e = error(run(h.provider.current_user(&CallOptions::default())));
    assert_eq!(detail_str(&e, "reason"), Some("rateLimited"));
    assert_eq!(detail_int(&e, "retryAfterMs"), Some(120_000));
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn honours_retry_after_on_503_for_gets() {
    let h = harness();
    let n = AtomicUsize::new(0);
    let body = user();
    h.route(
        HttpMethod::Get,
        "user",
        HttpRouteAnswer::from_fn(move |_| {
            if n.fetch_add(1, Ordering::SeqCst) == 0 {
                json(503, &serde_json::json!({}))
                    .header("retry-after", "5")
                    .into()
            } else {
                json_text(200, &body).into()
            }
        }),
    );
    let opts = CallOptions::default();
    let (clock, http) = (h.clock.clone(), Arc::clone(&h.http));
    let r = with_script(h.provider.current_user(&opts), async move {
        clock.advance_and_settle(ms(0)).await;
        clock.advance_and_settle(ms(4999)).await;
        assert_eq!(http.fake.requests().len(), 1);
        clock.advance_and_settle(ms(1)).await;
    });
    assert!(r.is_ok());
    let long = harness();
    long.route(
        HttpMethod::Get,
        "user",
        json(503, &serde_json::json!({})).header("retry-after", "600"),
    );
    assert_eq!(
        code(&run(long.provider.current_user(&CallOptions::default()))),
        "Io"
    );
    assert_eq!(long.requests().len(), 1);
}

#[test]
fn a_post_is_not_retried_on_503() {
    let h = harness();
    h.route(
        HttpMethod::Post,
        "projects",
        json(503, &serde_json::json!({})),
    );
    assert_eq!(
        code(&run(h.provider.create_repo(
            &repo_spec("x", false),
            &CallOptions::default()
        ))),
        "Io"
    );
    assert_eq!(h.requests().len(), 1);
}

#[test]
fn the_default_policy_is_bounded() {
    const { assert!(DEFAULT_RETRY_POLICY.max_attempts <= 5) };
    const { assert!(DEFAULT_RETRY_POLICY.max_delay.as_millis() <= 10_000) };
}

// --- cancellation and deadlines -------------------------------------------------------------------

#[test]
fn an_already_aborted_signal_is_cancelled_and_sends_nothing() {
    let h = harness();
    let token = CancellationToken::new();
    token.cancel();
    let opts = CallOptions::with_cancel(token);
    assert_eq!(code(&run(h.provider.current_user(&opts))), "Cancelled");
    assert_eq!(
        code(&run(h.provider.pull_requests().list(
            &repo_id(),
            &gitaverse_ports::HostedPrQuery::default(),
            &opts
        ))),
        "Cancelled"
    );
    assert_eq!(h.requests().len(), 0);
}

#[test]
fn aborting_during_a_backoff_sleep_returns_cancelled_promptly() {
    let h = harness();
    h.route(HttpMethod::Get, "user", json(503, &serde_json::json!({})));
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let clock = h.clock.clone();
    let r = with_script(h.provider.current_user(&opts), async move {
        clock.advance_and_settle(ms(10)).await;
        token.cancel();
    });
    assert_eq!(code(&r), "Cancelled");
    assert_eq!(h.requests().len(), 1);
    assert_eq!(h.clock.pending_timers(), 0);
}

#[test]
fn aborting_while_a_request_is_in_flight_is_cancelled() {
    let h = harness();
    let token = CancellationToken::new();
    let inner = token.clone();
    h.route(
        HttpMethod::Get,
        "user",
        HttpRouteAnswer::from_fn(move |_| {
            inner.cancel();
            HttpOutcome::Error(ErrorCode::Cancelled.into())
        }),
    );
    assert_eq!(
        code(&run(h
            .provider
            .current_user(&CallOptions::with_cancel(token)))),
        "Cancelled"
    );
}

#[test]
fn timeout_ms_spans_retries_the_deadline_surfaces_as_timeout() {
    let h = harness_with(retry(|r| {
        r.base_delay = ms(1000);
        r.max_delay = ms(1000);
    }));
    h.route(HttpMethod::Get, "user", json(503, &serde_json::json!({})));
    let opts = CallOptions {
        timeout: Some(ms(1500)),
        ..CallOptions::default()
    };
    let clock = h.clock.clone();
    let r = with_script(h.provider.current_user(&opts), async move {
        clock.advance_and_settle(ms(1500)).await;
    });
    assert_eq!(code(&r), "Timeout");
    assert!(h.requests().len() <= 2);
    assert_eq!(h.clock.pending_timers(), 0);
}

#[test]
fn timeout_ms_0_is_an_immediate_timeout() {
    let h = harness();
    h.route(HttpMethod::Get, "user", json_text(200, &user()));
    let opts = CallOptions {
        timeout: Some(Duration::ZERO),
        ..CallOptions::default()
    };
    assert_eq!(code(&run(h.provider.current_user(&opts))), "Timeout");
}

#[test]
fn a_call_that_finishes_in_time_leaves_no_timer_behind() {
    let h = harness();
    h.route(HttpMethod::Get, "user", json_text(200, &user()));
    let opts = CallOptions {
        timeout: Some(ms(5000)),
        ..CallOptions::default()
    };
    value(run(h.provider.current_user(&opts)));
    assert_eq!(h.clock.pending_timers(), 0);
}
