//! Port of `packages/api/src/client.test.ts`.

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

use futures_lite::StreamExt as _;
use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, Envelope, InProcessTransport, JsonValue, Payload,
    RequestMeta, Transport, decode_payload,
};
use gitaverse_kernel::{AppError, CancellationToken, ErrorCode, Priority, Release};
use gitaverse_testing::FakeClock;
use serde_json::json;
use support::{
    EchoParams, EchoResult, FailCode, FailParams, ManualTransport, Ping, TestEcho, TestFail,
    TestPing, TestWait, WaitParams, collect, flush, rig, run,
};

fn echo(value: JsonValue) -> EchoParams {
    EchoParams { value }
}

fn wait(key: &str) -> WaitParams {
    WaitParams { key: key.into() }
}

/// A client whose frames the test answers by hand (TS `manual`).
struct Manual {
    client: ApiClient,
    peer: Arc<InProcessTransport>,
    client_end: Arc<InProcessTransport>,
    sent: Arc<Mutex<Vec<Envelope>>>,
    _reader: Release,
}

fn manual(spawn: &gitaverse_api::Spawner, clock: Option<FakeClock>) -> Manual {
    let (client_end, peer) = InProcessTransport::pair();
    let (sent, reader) = collect(spawn, &peer);
    let client = ApiClient::new(
        Arc::clone(&client_end) as Arc<dyn Transport>,
        ApiClientOptions {
            id_prefix: clock.is_none().then(|| "q".to_owned()),
            clock: clock.map(|c| Arc::new(c) as Arc<dyn gitaverse_kernel::TimerSource>),
            spawn: Arc::clone(spawn),
        },
    );
    Manual {
        client,
        peer,
        client_end,
        sent,
        _reader: reader,
    }
}

fn kinds(sent: &Arc<Mutex<Vec<Envelope>>>) -> Vec<&'static str> {
    sent.lock().unwrap().iter().map(Envelope::kind).collect()
}

fn response(id: &str, result: serde_json::Value) -> Envelope {
    Envelope::Response {
        id: id.into(),
        result: Payload::Json(result),
    }
}

#[test]
fn resolves_with_the_result() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let value = JsonValue::from(json!([1, "two", { "three": 3 }]));
        let got = c
            .client
            .call::<TestEcho>(echo(value.clone()), &ApiCallOptions::default())
            .await
            .unwrap();
        assert_eq!(got, EchoResult { value });
        assert_eq!(c.client.pending_count(), 0);
        r.server.dispose().await;
    });
}

#[test]
fn resolves_with_the_server_error_dto() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let e = c
            .client
            .call::<TestFail>(
                FailParams {
                    code: FailCode::NotFound,
                    stderr: None,
                },
                &ApiCallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(!e.retryable);
        r.server.dispose().await;
    });
}

#[test]
fn generates_distinct_request_ids_with_the_prefix_and_sends_meta_only_when_given() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let _first = m
            .client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &ApiCallOptions::default());
        let _second = m.client.call::<TestEcho>(
            echo(JsonValue::Number(2.0)),
            &ApiCallOptions {
                timeout: Some(Duration::from_millis(100)),
                priority: Some(Priority::Background),
                correlation_id: Some("c-9".into()),
                ..ApiCallOptions::default()
            },
        );
        flush().await;
        let sent: Vec<serde_json::Value> = m
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|f| serde_json::to_value(f).unwrap())
            .collect();
        assert_eq!(
            sent,
            [
                json!({ "kind": "request", "id": "q1", "method": "test.echo", "params": { "value": 1 } }),
                json!({
                    "kind": "request", "id": "q2", "method": "test.echo", "params": { "value": 2 },
                    "meta": { "timeoutMs": 100, "priority": "background", "correlationId": "c-9" }
                }),
            ]
        );
        m.peer.send(response("q2", json!({ "value": 2 }))).unwrap();
        m.peer.send(response("unknown", json!(0))).unwrap();
        m.peer
            .send(Envelope::Request {
                id: "x".into(),
                method: "m".into(),
                params: Payload::Json(json!({})),
                meta: None,
            })
            .unwrap();
        m.peer.send(Envelope::Cancel { id: "q1".into() }).unwrap();
        flush().await;
        assert_eq!(m.client.pending_count(), 1);
    });
}

#[test]
fn aborting_the_signal_answers_cancelled_at_once_and_sends_a_cancel_envelope() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let cancel = CancellationToken::new();
        let pending = m.client.call::<TestWait>(
            wait("k"),
            &ApiCallOptions {
                cancel: Some(cancel.clone()),
                ..ApiCallOptions::default()
            },
        );
        cancel.cancel();
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Cancelled);
        flush().await;
        assert_eq!(kinds(&m.sent), ["request", "cancel"]);
    });
}

#[test]
fn keeps_the_app_error_reason_of_an_aborted_signal_timeout() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let cancel = CancellationToken::new();
        let pending = m.client.call::<TestWait>(
            wait("k"),
            &ApiCallOptions {
                cancel: Some(cancel.clone()),
                ..ApiCallOptions::default()
            },
        );
        cancel.cancel_with(AppError::timeout(Duration::from_millis(10)));
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Timeout);
    });
}

#[test]
fn enforces_timeout_ms_on_the_client_when_it_has_a_clock_timeout_cancel_sent() {
    run(|spawn| async move {
        let clock = FakeClock::new();
        let m = manual(&spawn, Some(clock.clone()));
        let timeout = |ms| ApiCallOptions {
            timeout: Some(Duration::from_millis(ms)),
            ..ApiCallOptions::default()
        };
        let pending = m.client.call::<TestWait>(wait("k"), &timeout(100));
        support::advance(&clock, 99).await;
        assert_eq!(m.client.pending_count(), 1);
        support::advance(&clock, 1).await;
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Timeout);
        flush().await;
        assert_eq!(kinds(&m.sent), ["request", "cancel"]);
        let first = m.sent.lock().unwrap()[0].clone();
        let Envelope::Request { meta, .. } = &first else {
            panic!("not a request");
        };
        assert_eq!(
            meta.clone(),
            Some(RequestMeta {
                timeout_ms: Some(100),
                ..RequestMeta::default()
            })
        );
        assert_eq!(clock.pending_timers(), 0);

        // An answered call releases its timer; a caller token still wins when it fires first.
        let answered = m
            .client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &timeout(100));
        flush().await;
        m.peer.send(response("r2", json!({ "value": 1 }))).unwrap();
        assert_eq!(
            answered.await.unwrap(),
            EchoResult {
                value: JsonValue::Number(1.0)
            }
        );
        assert_eq!(clock.pending_timers(), 0);
        let cancel = CancellationToken::new();
        let both = m.client.call::<TestWait>(
            wait("k"),
            &ApiCallOptions {
                cancel: Some(cancel.clone()),
                ..timeout(100)
            },
        );
        cancel.cancel();
        assert_eq!(both.await.unwrap_err().code, ErrorCode::Cancelled);
        assert_eq!(clock.pending_timers(), 0);
        let zero = m
            .client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &timeout(0))
            .await;
        assert_eq!(zero.unwrap_err().code, ErrorCode::Timeout);
        m.client.dispose();
    });
}

#[test]
fn does_not_send_a_request_for_an_already_aborted_signal() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let answer = m
            .client
            .call::<TestEcho>(
                echo(JsonValue::Number(1.0)),
                &ApiCallOptions {
                    cancel: Some(cancel),
                    ..ApiCallOptions::default()
                },
            )
            .await;
        assert_eq!(answer.unwrap_err().code, ErrorCode::Cancelled);
        flush().await;
        assert!(m.sent.lock().unwrap().is_empty());
    });
}

#[test]
fn cancel_id_answers_cancelled_a_late_response_is_ignored_unknown_ids_are_ignored() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let pending = m.client.call::<TestWait>(
            wait("k"),
            &ApiCallOptions {
                request_id: Some("mine".into()),
                ..ApiCallOptions::default()
            },
        );
        m.client.cancel("mine");
        m.client.cancel("mine");
        m.client.cancel("never-sent");
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Cancelled);
        m.peer
            .send(response("mine", json!({ "done": true })))
            .unwrap();
        flush().await;
        let cancels: Vec<Option<String>> = m
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f.kind() == "cancel")
            .map(|f| f.id().map(str::to_owned))
            .collect();
        assert_eq!(cancels, [Some("mine".to_owned())]);
    });
}

#[test]
fn refuses_a_request_id_that_is_still_pending() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let same = ApiCallOptions {
            request_id: Some("same".into()),
            ..ApiCallOptions::default()
        };
        let _first = m.client.call::<TestWait>(wait("a"), &same);
        let second = m.client.call::<TestWait>(wait("b"), &same).await;
        let e = second.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.message.key, "error.api.duplicateId");
    });
}

#[test]
fn answers_invalid_argument_when_the_transport_refuses_the_frame() {
    run(|spawn| async move {
        let transport = ManualTransport::new(|_, _| true);
        let client = ApiClient::new(
            transport as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&spawn)),
        );
        let answer = client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &ApiCallOptions::default())
            .await;
        let e = answer.unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.message.key, "error.api.sendFailed");
        assert_eq!(client.pending_count(), 0);
    });
}

#[test]
fn ignores_a_failing_cancel_send() {
    run(|spawn| async move {
        let transport = ManualTransport::new(|f, _| f.kind() == "cancel");
        let client = ApiClient::new(
            Arc::clone(&transport) as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&spawn)),
        );
        let pending = client.call::<TestWait>(
            wait("k"),
            &ApiCallOptions {
                request_id: Some("z".into()),
                ..ApiCallOptions::default()
            },
        );
        client.cancel("z");
        assert_eq!(pending.await.unwrap_err().code, ErrorCode::Cancelled);
        assert_eq!(*transport.sends.lock().unwrap(), 2);
    });
}

#[test]
fn delivers_events_to_subscribers_until_released() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let got: Arc<Mutex<Vec<f64>>> = Arc::default();
        let into = Arc::clone(&got);
        let sub = m
            .client
            .on::<TestPing>(move |e| into.lock().unwrap().push(e.n));
        let ping = |n: i64| Envelope::Event {
            event: "test.ping".into(),
            payload: Payload::Json(json!({ "n": n })),
        };
        m.peer.send(ping(1)).unwrap();
        flush().await;
        sub.release();
        m.peer.send(ping(2)).unwrap();
        flush().await;
        assert_eq!(*got.lock().unwrap(), [1.0]);
    });
}

#[test]
fn dispose_answers_pending_calls_closes_the_transport_and_is_idempotent() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let closed = Arc::new(Mutex::new(false));
        let flag = Arc::clone(&closed);
        let _reg = m
            .client_end
            .on_close(Box::new(move || *flag.lock().unwrap() = true));
        let pending = m
            .client
            .call::<TestWait>(wait("k"), &ApiCallOptions::default());
        m.client.dispose();
        m.client.dispose();
        let e = pending.await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled);
        assert_eq!(e.message.key, "error.api.clientDisposed");
        assert!(*closed.lock().unwrap());
        let later = m
            .client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &ApiCallOptions::default())
            .await;
        assert_eq!(later.unwrap_err().code, ErrorCode::Cancelled);
    });
}

#[test]
fn a_peer_close_answers_pending_calls_with_io_and_later_calls_fail_fast() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let pending = m
            .client
            .call::<TestWait>(wait("k"), &ApiCallOptions::default());
        m.peer.close();
        let e = pending.await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Io);
        assert_eq!(e.message.key, "error.api.connectionClosed");
        let later = m
            .client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &ApiCallOptions::default())
            .await;
        assert_eq!(later.unwrap_err().code, ErrorCode::Io);
    });
}

#[test]
fn works_with_a_transport_without_on_close() {
    run(|spawn| async move {
        let transport = ManualTransport::new(|f, inbox| {
            if let Envelope::Request { id, .. } = f {
                drop(inbox.try_send(response(id, json!({ "value": "ok" }))));
            }
            false
        });
        let client = ApiClient::new(
            transport as Arc<dyn Transport>,
            ApiClientOptions::new(Arc::clone(&spawn)),
        );
        let got = client
            .call::<TestEcho>(echo(JsonValue::Number(1.0)), &ApiCallOptions::default())
            .await
            .unwrap();
        assert_eq!(got.value, JsonValue::from("ok"));
        client.dispose();
    });
}

// --- Rust additions ---------------------------------------------------------------------------

#[test]
fn dropping_a_call_cancels_it_and_tells_the_server() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let pending = c
            .client
            .call::<TestWait>(wait("dropped"), &ApiCallOptions::default());
        flush().await;
        let ctx = r.toy.wait_ctx("dropped").unwrap();
        drop(pending);
        flush().await;
        assert!(ctx.cancel().is_cancelled());
        assert_eq!(c.client.pending_count(), 0);
        r.server.dispose().await;
    });
}

#[test]
fn subscribe_streams_typed_payloads_and_drops_undecodable_ones() {
    run(|spawn| async move {
        let m = manual(&spawn, None);
        let mut stream = m.client.subscribe::<TestPing>();
        m.peer
            .send(Envelope::Event {
                event: "test.ping".into(),
                payload: Payload::Json(json!({ "n": "not a number" })),
            })
            .unwrap();
        m.peer
            .send(Envelope::Event {
                event: "test.ping".into(),
                payload: Payload::value(Ping { n: 7.0 }),
            })
            .unwrap();
        assert_eq!(stream.next().await, Some(Ping { n: 7.0 }));
    });
}

#[test]
fn call_payload_serves_dynamic_callers_and_typed_results_need_no_copy() {
    run(|spawn| async move {
        let r = rig(&spawn);
        let c = r.connect();
        let got = c
            .client
            .call_payload(
                "test.echo",
                Payload::Json(json!({ "value": [1, 2] })),
                &ApiCallOptions::default(),
            )
            .await
            .unwrap();
        let echoed: EchoResult = decode_payload(got).unwrap();
        assert_eq!(echoed.value, JsonValue::from(json!([1, 2])));
        let undecodable = c
            .client
            .call_payload("test.nope", Payload::default(), &ApiCallOptions::default())
            .await
            .unwrap_err();
        assert_eq!(undecodable.code, ErrorCode::NotFound);
        r.server.dispose().await;
    });
}
