//! Port of `packages/api/src/server.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_api::{
    ApiCallOptions, ApiLimits, ApiServer, ApiServerDeps, DispatchOptions, Envelope, ErrorDto,
    EventScope, InProcessTransport, IssueCode, Issues, JsonValue, MethodGroup, Payload,
    RepoChangedPayload, RequestMeta, Transport, Validate, decode_params, decode_payload, events,
    invalid_params,
};
use gitaverse_domain::{ChangeArea, Generations};
use gitaverse_kernel::{
    AppError, CancellationToken, ErrorCode, Priority, Release, Secret, deferred,
};
use gitaverse_testing::FakeClock;
use serde_json::json;
use support::{
    CtxResult, EchoResult, Ping, TestCtx, TestEcho, TestPing, TestWait, TestWatch, WaitParams,
    WatchParams, flush, limits, rig, rig_with, run,
};

fn request(method: &str, params: serde_json::Value) -> Envelope {
    request_with(method, params, "1", None)
}

fn request_with(
    method: &str,
    params: serde_json::Value,
    id: &str,
    meta: Option<RequestMeta>,
) -> Envelope {
    Envelope::Request {
        id: id.to_owned(),
        method: method.to_owned(),
        params: Payload::Json(params),
        meta,
    }
}

fn error_of(answer: &Envelope) -> ErrorDto {
    match answer {
        Envelope::Error { error, .. } => error.clone(),
        other => panic!("expected an error, got {other:?}"),
    }
}

fn result_of<T: serde::de::DeserializeOwned + Clone + Send + Sync + 'static>(
    answer: &Envelope,
) -> T {
    match answer {
        Envelope::Response { result, .. } => decode_payload::<T>(result.clone()).unwrap(),
        other => panic!("expected a response, got {other:?}"),
    }
}

fn code_of(answer: &Envelope) -> ErrorCode {
    error_of(answer).code
}

/// Dispatches `request` on the executor and returns the pending answer.
fn spawn_dispatch(
    rig: &support::Rig,
    request: Envelope,
    cancel: Option<CancellationToken>,
) -> gitaverse_kernel::Deferred<Envelope> {
    let (resolve, answer) = deferred();
    let server = rig.server.clone();
    (rig.spawn)(Box::pin(async move {
        let answer = server.dispatch(request, &DispatchOptions { cancel }).await;
        resolve.resolve(answer);
    }));
    answer
}

// --- ApiServer.dispatch -----------------------------------------------------------------------

#[test]
fn answers_a_valid_request_with_the_handler_result() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                request("test.echo", json!({ "value": "héllo 🌍" })),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(answer.id(), Some("1"));
        let result: EchoResult = result_of(&answer);
        assert_eq!(result.value, JsonValue::from("héllo 🌍"));
        r.server.dispose().await;
    });
}

#[test]
fn maps_an_unknown_method_to_not_found() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                request("nope.nothing", json!({})),
                &DispatchOptions::default(),
            )
            .await;
        let error = error_of(&answer);
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.message.key, "error.api.unknownMethod");
        assert_eq!(
            serde_json::to_value(&error.message.params).unwrap(),
            json!({ "method": "nope.nothing" })
        );
        r.server.dispose().await;
    });
}

#[test]
fn maps_schema_validation_errors_to_invalid_argument_with_field_paths() {
    run(|spawn| async move {
        let r = rig(&spawn);
        // Deviation (PARITY.md): serde stops at the first structural error, zod reports every
        // issue; the structural and the refinement issue are checked one at a time.
        let structural = r
            .server
            .dispatch(
                request(
                    "test.nested",
                    json!({ "a": { "b": [{ "c": 1 }, { "c": "x" }] }, "name": "ok" }),
                ),
                &DispatchOptions::default(),
            )
            .await;
        let error = error_of(&structural);
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(error.details["fields"], json!(["a.b[1].c"]));
        assert_eq!(error.details["method"], json!("test.nested"));
        let refinement = r
            .server
            .dispatch(
                request(
                    "test.nested",
                    json!({ "a": { "b": [{ "c": 1 }, { "c": 2 }] }, "name": "" }),
                ),
                &DispatchOptions::default(),
            )
            .await;
        let error = error_of(&refinement);
        assert_eq!(error.details["fields"], json!(["name"]));
        assert_eq!(error.param("fields"), Some(&json!("name")));
        assert_eq!(error.message.key, "error.api.invalidParams");
        r.server.dispose().await;
    });
}

#[test]
fn rejects_unknown_keys_of_strict_parameter_schemas() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                request("test.echo", json!({ "value": 1, "extra": true })),
                &DispatchOptions::default(),
            )
            .await;
        let error = error_of(&answer);
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(error.details["fields"], json!(["(root)"]));
        assert_eq!(
            error.details["issues"][0]["code"],
            json!("unrecognized_keys")
        );
        r.server.dispose().await;
    });
}

#[test]
fn rejects_missing_parameters() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                Envelope::Request {
                    id: "1".into(),
                    method: "test.nested".into(),
                    params: Payload::default(),
                    meta: None,
                },
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(code_of(&answer), ErrorCode::InvalidArgument);
        // A method without parameters (TS `z.object({}).strict()`) refuses null and stray keys.
        let none = r
            .server
            .dispatch(
                request("test.ctx", json!(null)),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(code_of(&none), ErrorCode::InvalidArgument);
        r.server.dispose().await;
    });
}

#[test]
fn refuses_non_request_envelopes() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                Envelope::Cancel { id: "7".into() },
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(answer.kind(), "error");
        assert_eq!(answer.id(), Some("7"));
        assert_eq!(code_of(&answer), ErrorCode::InvalidArgument);
        assert_eq!(error_of(&answer).message.key, "error.api.notRequest");
        let event = r
            .server
            .dispatch(
                Envelope::Event {
                    event: "x".into(),
                    payload: Payload::Json(json!(1)),
                },
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(event.id(), Some(""));
        r.server.dispose().await;
    });
}

#[test]
fn redacts_handler_errors_and_drops_their_cause() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let token = Secret::new("tok-SECRET-123");
        let stderr = format!(
            "{}\nfatal: auth failed for {}\n",
            "x".repeat(10_000),
            token.expose()
        );
        let answer = r
            .server
            .dispatch(
                request(
                    "test.fail",
                    json!({ "code": "GitFailed", "stderr": stderr }),
                ),
                &DispatchOptions::default(),
            )
            .await;
        let error = error_of(&answer);
        let text = serde_json::to_string(&error).unwrap();
        assert!(!text.contains("tok-SECRET-123"));
        assert!(!text.contains("internal cause"));
        assert!(serde_json::to_value(&error).unwrap().get("cause").is_none());
        let tail = error.details["stderrTail"].as_str().unwrap();
        assert!(tail.len() <= 4096);
        assert_eq!(error.details["exitCode"], json!(1));
        r.server.dispose().await;
    });
}

#[test]
fn converts_a_thrown_defect_to_internal_without_leaking_its_message() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let _logs = r.logger.install();
        let answer = r
            .server
            .dispatch(
                request("test.throw", json!({})),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(code_of(&answer), ErrorCode::Internal);
        assert_eq!(error_of(&answer).message.key, "error.api.internal");
        assert!(!serde_json::to_string(&answer).unwrap().contains("boom"));
        assert_eq!(r.logger.find("handler defect").len(), 1);
        assert!(!format!("{:?}", r.logger.records()).contains("hunter2"));
        r.server.dispose().await;
    });
}

#[test]
fn converts_a_thrown_aborted_error_back_to_its_error() {
    // Adapted: a Rust handler returns its abort reason (TS throws an AbortedError).
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                request("test.aborted", json!({})),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(code_of(&answer), ErrorCode::Timeout);
        r.server.dispose().await;
    });
}

#[test]
fn aborts_the_handler_on_the_caller_signal_and_answers_cancelled_at_once() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let cancel = CancellationToken::new();
        let answer = spawn_dispatch(
            &r,
            request("test.wait", json!({ "key": "k" })),
            Some(cancel.clone()),
        );
        flush().await;
        let wait = r.toy.wait_ctx("k").unwrap();
        assert!(!wait.cancel().is_cancelled());
        cancel.cancel();
        let answer = answer.await.unwrap();
        assert_eq!(code_of(&answer), ErrorCode::Cancelled);
        assert!(wait.cancel().is_cancelled());
        r.server.dispose().await;
    });
}

#[test]
fn answers_cancelled_for_an_already_aborted_signal_without_running_the_handler() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let answer = r
            .server
            .dispatch(
                request("test.wait", json!({ "key": "k" })),
                &DispatchOptions {
                    cancel: Some(cancel),
                },
            )
            .await;
        assert_eq!(code_of(&answer), ErrorCode::Cancelled);
        assert!(r.toy.waits.lock().unwrap().is_empty());
        r.server.dispose().await;
    });
}

#[test]
fn enforces_meta_timeout_ms_with_the_server_clock_timeout_not_cancelled() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = spawn_dispatch(
            &r,
            request_with(
                "test.wait",
                json!({ "key": "t" }),
                "1",
                Some(RequestMeta {
                    timeout_ms: Some(500),
                    ..RequestMeta::default()
                }),
            ),
            None,
        );
        flush().await;
        support::advance(&r.clock, 499).await;
        support::advance(&r.clock, 1).await;
        let answer = answer.await.unwrap();
        assert_eq!(code_of(&answer), ErrorCode::Timeout);
        assert_eq!(r.clock.pending_timers(), 0);
        r.server.dispose().await;
    });
}

#[test]
fn passes_correlation_id_and_priority_to_the_handler() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let custom = r
            .server
            .dispatch(
                request_with(
                    "test.ctx",
                    json!({}),
                    "9",
                    Some(RequestMeta {
                        correlation_id: Some("corr-1".into()),
                        priority: Some(Priority::Background),
                        timeout_ms: None,
                    }),
                ),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(
            result_of::<CtxResult>(&custom),
            CtxResult {
                correlation_id: "corr-1".into(),
                priority: "background".into()
            }
        );
        let fallback = r
            .server
            .dispatch(
                request_with("test.ctx", json!({}), "10", None),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(
            result_of::<CtxResult>(&fallback),
            CtxResult {
                correlation_id: "direct:10".into(),
                priority: "interactive".into()
            }
        );
        r.server.dispose().await;
    });
}

#[test]
fn refuses_requests_after_dispose() {
    run(|spawn| async move {
        let r = rig(&spawn);
        r.server.dispose().await;
        let answer = r
            .server
            .dispatch(
                request("test.echo", json!({ "value": 1 })),
                &DispatchOptions::default(),
            )
            .await;
        assert_eq!(code_of(&answer), ErrorCode::Cancelled);
        assert_eq!(error_of(&answer).message.key, "error.api.disposed");
    });
}

#[test]
fn answers_in_flight_direct_requests_with_cancelled_on_dispose() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = spawn_dispatch(&r, request("test.wait", json!({ "key": "d" })), None);
        flush().await;
        r.server.dispose().await;
        let answer = answer.await.unwrap();
        assert_eq!(code_of(&answer), ErrorCode::Cancelled);
        assert_eq!(error_of(&answer).message.key, "error.api.disposed");
    });
}

// --- composition ------------------------------------------------------------------------------

fn server_with(
    spawn: &gitaverse_api::Spawner,
    groups: Vec<MethodGroup>,
    limits: ApiLimits,
) -> gitaverse_kernel::Result<ApiServer> {
    ApiServer::new(ApiServerDeps {
        groups,
        clock: Arc::new(FakeClock::new()),
        limits,
        spawn: Arc::clone(spawn),
    })
}

fn reason(e: &AppError) -> String {
    format!("{:?}", e.message().param("reason"))
}

#[test]
fn throws_on_a_method_registered_twice() {
    run(|spawn| async move {
        let toy = support::Toy::default();
        let dup = MethodGroup::builder("dup")
            .method::<TestEcho, _, _>(|_ctx, p| async move { Ok(EchoResult { value: p.value }) })
            .build();
        let e = server_with(&spawn, vec![toy.group(), dup], ApiLimits::default()).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
        assert!(reason(&e).contains("test.echo"), "{}", reason(&e));
    });
}

#[test]
fn throws_on_an_event_registered_twice() {
    run(|spawn| async move {
        let toy = support::Toy::default();
        let dup = MethodGroup::builder("dup").event::<TestPing>().build();
        let e = server_with(&spawn, vec![toy.group(), dup], ApiLimits::default()).unwrap_err();
        assert!(reason(&e).contains("test.ping"), "{}", reason(&e));
    });
}

#[test]
fn rejects_a_window_limit_above_the_schema_bound() {
    run(|spawn| async move {
        let limits = ApiLimits {
            max_window_rows: 1001,
            ..ApiLimits::default()
        };
        let e = server_with(&spawn, vec![], limits).unwrap_err();
        assert!(reason(&e).contains("maxWindowRows"));
    });
}

#[test]
fn lists_methods_and_events_and_starts_stops_groups_once() {
    run(|spawn| async move {
        let r = rig(&spawn);
        assert!(r.server.method_names().contains(&"test.echo".to_owned()));
        assert_eq!(
            r.server.event_names(),
            ["graph.progress", "repo.changed", "test.ping"]
        );
        assert_eq!(r.toy.started(), 1);
        r.server.dispose().await;
        r.server.dispose().await;
        assert_eq!(r.toy.stopped(), 1);
    });
}

// --- issue paths / invalid_params -------------------------------------------------------------

#[test]
fn formats_paths() {
    let mut issues = Issues::new();
    issues.add(IssueCode::Custom, "root");
    issues.field("a", |i| {
        i.index(0, |i| {
            i.field("b", |i| {
                i.index(12, |i| {
                    i.add(IssueCode::Custom, "deep");
                });
            });
        });
    });
    issues.index(3, |i| {
        i.field("x", |i| {
            i.add(IssueCode::Custom, "x");
        });
    });
    let paths: Vec<String> = issues.into_vec().into_iter().map(|i| i.path).collect();
    assert_eq!(paths, ["(root)", "a[0].b[12]", "[3].x"]);
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Many(Vec<i64>);

impl Validate for Many {
    fn validate(&self, issues: &mut Issues) {
        for (i, _) in self.0.iter().enumerate() {
            issues.index(i, |issues| {
                issues.add(IssueCode::InvalidType, "Expected string, received number");
            });
        }
    }
}

#[test]
fn caps_the_number_of_reported_issues() {
    let issues =
        decode_params::<Many>(Payload::Json(json!((0..50).collect::<Vec<i64>>()))).unwrap_err();
    assert_eq!(issues.len(), 50);
    let e = invalid_params("m", &issues);
    let dto = ErrorDto::from_app_error(&e);
    assert_eq!(dto.details["fields"].as_array().unwrap().len(), 20);
}

// --- connections ------------------------------------------------------------------------------

#[test]
fn serves_requests_over_a_transport_and_correlates_per_connection() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let answer = c
            .client
            .call::<TestCtx>(support::StrictNone {}, &ApiCallOptions::default())
            .await
            .unwrap();
        assert_eq!(
            answer,
            CtxResult {
                correlation_id: "c1:r1".into(),
                priority: "interactive".into()
            }
        );
        r.server.dispose().await;
    });
}

#[test]
fn aborts_the_handler_when_the_client_sends_a_cancel_envelope() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let pending = c.client.call::<TestWait>(
            WaitParams { key: "w".into() },
            &ApiCallOptions {
                request_id: Some("req-w".into()),
                ..ApiCallOptions::default()
            },
        );
        flush().await;
        let wait = r.toy.wait_ctx("w").expect("handler running");
        c.client.cancel("req-w");
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Cancelled);
        flush().await;
        assert!(wait.cancel().is_cancelled());
        r.server.dispose().await;
    });
}

/// A raw client end: collects what the server sends.
fn raw(r: &support::Rig) -> (Arc<InProcessTransport>, Arc<Mutex<Vec<Envelope>>>, Release) {
    let (client_end, server_end) = InProcessTransport::pair();
    r.keep(r.server.attach(server_end as Arc<dyn Transport>));
    let frames: Arc<Mutex<Vec<Envelope>>> = Arc::default();
    let (into, reader) = (Arc::clone(&frames), Arc::clone(&client_end));
    let stop = CancellationToken::new();
    let stopped = stop.clone();
    (r.spawn)(Box::pin(async move {
        loop {
            let next = futures_lite::future::or(async { reader.recv().await }, async {
                stopped.cancelled().await;
                None
            })
            .await;
            match next {
                Some(f) => into.lock().unwrap().push(f),
                None => return,
            }
        }
    }));
    (client_end, frames, Release::new(move || stop.cancel()))
}

#[test]
fn ignores_a_cancel_envelope_for_an_unknown_id() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let (client_end, frames, _stop) = raw(&r);
        client_end
            .send(Envelope::Cancel { id: "nope".into() })
            .unwrap();
        client_end
            .send(request_with("test.echo", json!({ "value": 1 }), "a", None))
            .unwrap();
        flush().await;
        let got = frames.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind(), "response");
        assert_eq!(got[0].id(), Some("a"));
        assert_eq!(
            result_of::<EchoResult>(&got[0]).value,
            JsonValue::Number(1.0)
        );
        r.server.dispose().await;
    });
}

#[test]
fn ignores_responses_and_events_sent_by_a_client() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let _logs = r.logger.install();
        let (client_end, frames, _stop) = raw(&r);
        client_end
            .send(Envelope::Response {
                id: "x".into(),
                result: Payload::Json(json!(1)),
            })
            .unwrap();
        client_end
            .send(Envelope::Event {
                event: "test.ping".into(),
                payload: Payload::Json(json!({ "n": 1 })),
            })
            .unwrap();
        flush().await;
        assert!(frames.lock().unwrap().is_empty());
        assert_eq!(r.logger.find("ignored frame from client").len(), 2);
        r.server.dispose().await;
    });
}

#[test]
fn rejects_a_duplicate_in_flight_request_id() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let (client_end, frames, _stop) = raw(&r);
        client_end
            .send(request_with(
                "test.wait",
                json!({ "key": "dup" }),
                "same",
                None,
            ))
            .unwrap();
        flush().await;
        client_end
            .send(request_with(
                "test.echo",
                json!({ "value": 2 }),
                "same",
                None,
            ))
            .unwrap();
        flush().await;
        {
            let got = frames.lock().unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].id(), Some("same"));
            assert_eq!(code_of(&got[0]), ErrorCode::InvalidArgument);
            assert_eq!(error_of(&got[0]).message.key, "error.api.duplicateId");
        }
        r.toy.release("dup");
        flush().await;
        let got = frames.lock().unwrap().clone();
        assert_eq!(got[1].id(), Some("same"));
        assert!(result_of::<support::WaitResult>(&got[1]).done);
        r.server.dispose().await;
    });
}

#[test]
fn aborts_in_flight_requests_when_the_transport_closes() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let _pending = c.client.call::<TestWait>(
            WaitParams { key: "gone".into() },
            &ApiCallOptions::default(),
        );
        flush().await;
        let wait = r.toy.wait_ctx("gone").unwrap();
        c.client_end.close();
        assert!(wait.cancel().is_cancelled());
        assert_eq!(r.server.connection_count(), 0);
        r.server.dispose().await;
    });
}

#[test]
fn release_detaches_a_connection_without_closing_its_transport() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let (client_end, server_end) = InProcessTransport::pair();
        let handle = r.server.attach(server_end as Arc<dyn Transport>);
        flush().await;
        handle.release();
        client_end
            .send(request("test.echo", json!({ "value": 1 })))
            .unwrap();
        flush().await;
        assert_eq!(r.server.connection_count(), 0);
        let closed = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&closed);
        let _reg = client_end.on_close(Box::new(move || *flag.lock().unwrap() = true));
        assert!(!*closed.lock().unwrap());
        // Nothing answered the request: the server no longer reads this transport.
        let next =
            futures_lite::future::or(async { client_end.recv().await.map(|_| true) }, async {
                flush().await;
                Some(false)
            })
            .await;
        assert_eq!(next, Some(false));
        r.server.dispose().await;
    });
}

#[test]
fn closes_a_transport_attached_after_dispose() {
    run(|spawn| async move {
        let r = rig(&spawn);
        r.server.dispose().await;
        let (client_end, server_end) = InProcessTransport::pair();
        let closed = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&closed);
        let _reg = client_end.on_close(Box::new(move || *flag.lock().unwrap() = true));
        r.server.attach(server_end as Arc<dyn Transport>).release();
        assert!(*closed.lock().unwrap());
    });
}

#[test]
fn dispose_closes_transports_answers_in_flight_calls_and_releases_listeners() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let a = r.connect();
        let b = r.connect();
        let pending = a
            .client
            .call::<TestWait>(WaitParams { key: "x".into() }, &ApiCallOptions::default());
        flush().await;
        let closed = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&closed);
        let _reg = a
            .client_end
            .on_close(Box::new(move || *flag.lock().unwrap() = true));
        r.server.dispose().await;
        assert!(*closed.lock().unwrap());
        assert_eq!(r.server.connection_count(), 0);
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Io);
        assert!(
            b.client
                .call::<TestEcho>(
                    support::EchoParams {
                        value: JsonValue::Number(1.0)
                    },
                    &ApiCallOptions::default()
                )
                .await
                .is_err()
        );
        assert_eq!(r.toy.stopped(), 1);
    });
}

#[test]
fn answers_internal_when_the_transport_cannot_send_a_response() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let _logs = r.logger.install();
        let first = Mutex::new(true);
        let transport = support::ManualTransport::new(move |f, _| {
            let mut first = first.lock().unwrap();
            if *first && f.kind() == "response" {
                *first = false;
                return true;
            }
            false
        });
        r.keep(
            r.server
                .attach(Arc::clone(&transport) as Arc<dyn Transport>),
        );
        transport
            .inbox
            .0
            .try_send(request_with("test.echo", json!({ "value": 1 }), "q", None))
            .unwrap();
        flush().await;
        let sent = transport.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].id(), Some("q"));
        assert_eq!(code_of(&sent[0]), ErrorCode::Internal);
        assert_eq!(r.logger.find("transport send failed").len(), 1);
        r.server.dispose().await;
    });
}

#[test]
fn logs_when_the_transport_stays_unusable() {
    // Adapted: a Rust transport's `close` cannot fail, so only "transport unusable" is logged.
    run(|spawn| async move {
        let r = rig(&spawn);
        let _logs = r.logger.install();
        let transport = support::ManualTransport::new(|_, _| true);
        r.keep(
            r.server
                .attach(Arc::clone(&transport) as Arc<dyn Transport>),
        );
        transport
            .inbox
            .0
            .try_send(request_with("test.echo", json!({ "value": 1 }), "q", None))
            .unwrap();
        flush().await;
        assert_eq!(r.logger.find("transport unusable").len(), 1);
        r.server.dispose().await;
    });
}

// --- events -----------------------------------------------------------------------------------

type Got = Arc<Mutex<Vec<String>>>;

fn collect_pings(c: &support::Connected, label: &'static str, got: &Got) -> Release {
    let got = Arc::clone(got);
    c.client
        .on::<TestPing>(move |e| got.lock().unwrap().push(format!("{label}{}", e.n)))
}

#[test]
fn fans_unscoped_events_out_to_every_connection() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let a = r.connect();
        let b = r.connect();
        let got: Got = Arc::default();
        let _a = collect_pings(&a, "a", &got);
        let _b = collect_pings(&b, "b", &got);
        r.server
            .emit_event::<TestPing>(Ping { n: 1.0 }, EventScope::all());
        flush().await;
        let mut got = got.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, ["a1", "b1"]);
        r.server.dispose().await;
    });
}

#[test]
fn sends_repo_scoped_events_only_to_connections_watching_the_repository() {
    run(|spawn| async move {
        let r = rig_with(&spawn, limits(Some(0), Some(0)), vec![]);
        let a = r.connect();
        let b = r.connect();
        let got: Got = Arc::default();
        let _a = collect_pings(&a, "a", &got);
        let _b = collect_pings(&b, "b", &got);
        let watch = |on: bool| WatchParams {
            repo_id: "repo-1".into(),
            on,
        };
        a.client
            .call::<TestWatch>(watch(true), &ApiCallOptions::default())
            .await
            .unwrap();
        r.server
            .emit_event::<TestPing>(Ping { n: 1.0 }, EventScope::repo("repo-1"));
        r.server
            .emit_event::<TestPing>(Ping { n: 2.0 }, EventScope::repo("repo-2"));
        flush().await;
        assert_eq!(*got.lock().unwrap(), ["a1"]);
        a.client
            .call::<TestWatch>(watch(false), &ApiCallOptions::default())
            .await
            .unwrap();
        r.server
            .emit_event::<TestPing>(Ping { n: 3.0 }, EventScope::repo("repo-1"));
        flush().await;
        assert_eq!(*got.lock().unwrap(), ["a1"]);
        r.server.dispose().await;
    });
}

#[test]
fn lets_handlers_emit_through_the_request_context() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let got: Got = Arc::default();
        let _sub = collect_pings(&c, "", &got);
        c.client
            .call::<support::TestEmit>(
                support::EmitParams {
                    event: "test.ping".into(),
                    payload: JsonValue::object([("n", JsonValue::Number(5.0))]),
                    repo_id: None,
                },
                &ApiCallOptions::default(),
            )
            .await
            .unwrap();
        flush().await;
        assert_eq!(*got.lock().unwrap(), ["5"]);
        r.server.dispose().await;
    });
}

#[test]
fn drops_unknown_events_and_invalid_payloads_with_a_log_record() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let _logs = r.logger.install();
        let c = r.connect();
        let got: Got = Arc::default();
        let _sub = collect_pings(&c, "", &got);
        r.server
            .emit("test.unknown", Payload::Json(json!({})), EventScope::all());
        r.server.emit(
            "test.ping",
            Payload::Json(json!({ "n": "one" })),
            EventScope::all(),
        );
        flush().await;
        assert!(got.lock().unwrap().is_empty());
        assert_eq!(r.logger.find("unknown event dropped").len(), 1);
        assert_eq!(r.logger.find("invalid event payload dropped").len(), 1);
        r.server.dispose().await;
    });
}

fn gens(n: u64) -> Generations {
    Generations {
        refs: n,
        head: n,
        ..Generations::zero()
    }
}

fn changed(repo: &str, areas: &[ChangeArea], g: Generations, cause: &str) -> RepoChangedPayload {
    serde_json::from_value(json!({
        "repoId": repo,
        "areas": areas,
        "generations": g,
        "cause": cause,
    }))
    .unwrap()
}

#[test]
fn coalesces_repo_changed_per_repository_under_the_fake_clock() {
    run(|spawn| async move {
        let r = rig_with(&spawn, limits(Some(50), None), vec![]);
        let c = r.connect();
        for repo in ["r1", "r2"] {
            c.client
                .call::<TestWatch>(
                    WatchParams {
                        repo_id: repo.into(),
                        on: true,
                    },
                    &ApiCallOptions::default(),
                )
                .await
                .unwrap();
        }
        let got: Arc<Mutex<Vec<RepoChangedPayload>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = c
            .client
            .on::<events::RepoChanged>(move |e| into.lock().unwrap().push(e.clone()));
        let emit = |p: RepoChangedPayload| {
            let scope = EventScope::repo(p.repo_id.clone());
            r.server.emit_event::<events::RepoChanged>(p, scope);
        };
        emit(changed("r1", &[ChangeArea::Worktree], gens(1), "watcher"));
        emit(changed(
            "r1",
            &[ChangeArea::Refs, ChangeArea::Head],
            gens(2),
            "command",
        ));
        let mut seven = gens(7);
        seven.index = 0;
        emit(changed("r2", &[ChangeArea::Index], seven, "manual"));
        flush().await;
        assert!(got.lock().unwrap().is_empty());
        support::advance(&r.clock, 49).await;
        assert!(got.lock().unwrap().is_empty());
        support::advance(&r.clock, 1).await;
        let mut events = got.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        events.sort_by(|a, b| a.repo_id.cmp(&b.repo_id));
        assert_eq!(
            serde_json::to_value(&events[0]).unwrap(),
            json!({
                "repoId": "r1",
                "areas": ["refs", "head", "worktree"],
                "generations": {
                    "refs": 2, "head": 2, "index": 0, "worktree": 0, "stash": 0, "config": 0,
                    "opState": 0, "objects": 0
                },
                "cause": "command",
            })
        );
        assert_eq!(events[1].repo_id, "r2");
        assert_eq!(events[1].areas, [ChangeArea::Index]);
        emit(changed("r1", &[ChangeArea::Stash], gens(3), "watcher"));
        support::advance(&r.clock, 50).await;
        assert_eq!(got.lock().unwrap().len(), 3);
        r.server.dispose().await;
    });
}

#[test]
fn throttles_graph_progress_per_handle_and_flushes_completion_at_once() {
    use gitaverse_api::GraphProgressPayload;
    run(|spawn| async move {
        let r = rig_with(&spawn, limits(None, Some(100)), vec![]);
        let c = r.connect();
        let got: Arc<Mutex<Vec<GraphProgressPayload>>> = Arc::default();
        let into = Arc::clone(&got);
        let _sub = c
            .client
            .on::<events::GraphProgress>(move |e| into.lock().unwrap().push(e.clone()));
        let progress = |handle: &str, loaded: u64, complete: bool| {
            r.server.emit_event::<events::GraphProgress>(
                GraphProgressPayload {
                    repo_id: "r".into(),
                    handle: handle.into(),
                    loaded,
                    complete,
                },
                EventScope::all(),
            );
        };
        let seen = || -> Vec<String> {
            got.lock()
                .unwrap()
                .iter()
                .map(|e| format!("{}:{}", e.handle, e.loaded))
                .collect()
        };
        progress("g1", 100, false);
        progress("g1", 200, false);
        progress("g1", 300, false);
        progress("g2", 10, false);
        flush().await;
        assert_eq!(seen(), ["g1:100", "g2:10"]);
        support::advance(&r.clock, 100).await;
        assert_eq!(seen(), ["g1:100", "g2:10", "g1:300"]);
        progress("g1", 400, false);
        progress("g1", 500, true);
        flush().await;
        assert_eq!(
            got.lock().unwrap().last().cloned(),
            Some(GraphProgressPayload {
                repo_id: "r".into(),
                handle: "g1".into(),
                loaded: 500,
                complete: true
            })
        );
        assert!(!got.lock().unwrap().iter().any(|e| e.loaded == 400));
        support::advance(&r.clock, 1000).await;
        assert_eq!(got.lock().unwrap().len(), 4);
        r.server.dispose().await;
    });
}

#[test]
fn drops_events_after_dispose() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let got: Got = Arc::default();
        let _sub = collect_pings(&c, "", &got);
        r.server.dispose().await;
        r.server
            .emit_event::<TestPing>(Ping { n: 1.0 }, EventScope::all());
        flush().await;
        assert!(got.lock().unwrap().is_empty());
    });
}

// --- AppError details on the wire -------------------------------------------------------------

#[test]
fn keeps_exit_code_and_redacted_bounded_stderr_only() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let answer = r
            .server
            .dispatch(
                request(
                    "test.fail",
                    json!({ "code": "Conflict", "stderr": "CONFLICT (content): Merge conflict in a.txt" }),
                ),
                &DispatchOptions::default(),
            )
            .await;
        let error = serde_json::to_value(error_of(&answer)).unwrap();
        assert_eq!(error["code"], json!("Conflict"));
        assert_eq!(error["retryable"], json!(false));
        assert_eq!(error["message"]["key"], json!("test.fail"));
        assert_eq!(error["message"]["params"], json!({ "code": "Conflict" }));
        assert_eq!(
            error["details"],
            json!({ "exitCode": 1, "stderrTail": "CONFLICT (content): Merge conflict in a.txt" })
        );
        // The DTO is a well-formed error of the wire (TS `AppError.is` on the DTO).
        assert!(gitaverse_api::is_envelope(
            &serde_json::to_value(&answer).unwrap()
        ));
        r.server.dispose().await;
    });
}

#[test]
fn the_server_waits_for_typed_calls_in_order() {
    // Rust addition: typed in-process results arrive without a copy and decode as their type.
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let calls: Vec<_> = (0..5)
            .map(|i| {
                c.client.call::<TestEcho>(
                    support::EchoParams {
                        value: JsonValue::Number(f64::from(i)),
                    },
                    &ApiCallOptions::default(),
                )
            })
            .collect();
        for (i, call) in calls.into_iter().enumerate() {
            let got = call.await.unwrap();
            assert_eq!(got.value, JsonValue::Number(i as f64));
        }
        let _ = Duration::ZERO;
        r.server.dispose().await;
    });
}
