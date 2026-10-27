//! Port of `packages/api/src/transports/transports.test.ts` and `transports.prop.test.ts`. The
//! `MessagePortTransport` cases run against the channel transport (its replacement); the cases
//! about Node `worker_threads` types and Electron port mechanics are waived (PARITY.md).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code; the worker-thread case starts a real thread"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, ApiClientOptions, ChannelOptions, ChannelTransport, Envelope,
    ErrorDto, InProcessOptions, InProcessTransport, JsonValue, Payload, Transport, TypedArray,
    decode_payload, envelope_from_json, envelope_to_json, is_envelope,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, Release};
use proptest::prelude::*;
use serde_json::json;
use support::{EchoParams, TestEcho, TestWait, WaitParams, collect, flush, rig, run};

fn cancel(id: &str) -> Envelope {
    Envelope::Cancel { id: id.into() }
}

fn ids(frames: &Arc<Mutex<Vec<Envelope>>>) -> Vec<String> {
    frames
        .lock()
        .unwrap()
        .iter()
        .map(|f| f.id().unwrap_or_default().to_owned())
        .collect()
}

fn flag() -> (Arc<Mutex<u32>>, Box<dyn FnOnce() + Send>) {
    let count = Arc::new(Mutex::new(0));
    let c = Arc::clone(&count);
    (count, Box::new(move || *c.lock().unwrap() += 1))
}

// --- semantics every transport passes (rust-coding-standards.md §14.6) -------------------------

/// The transports under test: in process (by reference), in process through the JSON codec
/// (TS `clone: true`) and the channel transport (the port of `MessagePortTransport`).
#[derive(Debug, Clone, Copy)]
enum Kind {
    InProcess,
    InProcessJson,
    Channel,
}

const KINDS: [Kind; 3] = [Kind::InProcess, Kind::InProcessJson, Kind::Channel];

fn pair(kind: Kind) -> (Arc<dyn Transport>, Arc<dyn Transport>) {
    match kind {
        Kind::InProcess => {
            let (a, b) = InProcessTransport::pair();
            (a, b)
        }
        Kind::InProcessJson => {
            let (a, b) = InProcessTransport::pair_with(InProcessOptions { json: true });
            (a, b)
        }
        Kind::Channel => {
            let (a, b) = ChannelTransport::pair();
            (a, b)
        }
    }
}

#[test]
fn delivers_frames_asynchronously_and_in_order() {
    run(|spawn| async move {
        for kind in KINDS {
            let (a, b) = pair(kind);
            let (got, _stop) = collect(&spawn, &b);
            a.send(cancel("1")).unwrap();
            a.send(cancel("2")).unwrap();
            assert!(got.lock().unwrap().is_empty(), "{kind:?}");
            flush().await;
            assert_eq!(ids(&got), ["1", "2"], "{kind:?}");
            a.close();
        }
    });
}

#[test]
fn passes_frames_by_reference_by_default_and_clones_on_request() {
    run(|spawn| async move {
        let payload = Payload::value(JsonValue::object([(
            "bytes",
            JsonValue::Binary(TypedArray::Uint8(vec![1, 2])),
        )]));
        for kind in KINDS {
            let (a, b) = pair(kind);
            let (got, _stop) = collect(&spawn, &b);
            a.send(Envelope::Event {
                event: "e".into(),
                payload: payload.clone(),
            })
            .unwrap();
            flush().await;
            let frame = got.lock().unwrap()[0].clone();
            let Envelope::Event { payload: p, .. } = frame else {
                panic!("not an event");
            };
            assert_eq!(
                p.same_value(&payload),
                matches!(kind, Kind::InProcess),
                "{kind:?}"
            );
            assert_eq!(
                decode_payload::<JsonValue>(p).unwrap(),
                decode_payload::<JsonValue>(payload.clone()).unwrap(),
                "{kind:?}"
            );
            a.close();
        }
    });
}

#[test]
fn closing_one_end_closes_both_fires_on_close_once_and_drops_later_frames() {
    run(|spawn| async move {
        for kind in KINDS {
            let (a, b) = pair(kind);
            let (a_closed, fa) = flag();
            let (b_closed, fb) = flag();
            let _ra = a.on_close(fa);
            let sub = b.on_close(fb);
            let (got, _stop) = collect(&spawn, &b);
            a.send(cancel("in flight")).unwrap();
            b.close();
            b.close();
            a.close();
            assert_eq!(
                (*a_closed.lock().unwrap(), *b_closed.lock().unwrap()),
                (1, 1),
                "{kind:?}"
            );
            sub.release();
            a.send(cancel("late")).unwrap();
            flush().await;
            assert!(got.lock().unwrap().is_empty(), "{kind:?}");
            let (late, f) = flag();
            let _r = a.on_close(f);
            assert_eq!(*late.lock().unwrap(), 1, "{kind:?}");
            assert!(a.is_closed() && b.is_closed(), "{kind:?}");
        }
    });
}

#[test]
fn released_listeners_and_close_listeners_are_not_called() {
    run(|spawn| async move {
        for kind in KINDS {
            let (a, b) = pair(kind);
            let (got, stop) = collect(&spawn, &b);
            stop.release();
            flush().await;
            let (closed, f) = flag();
            b.on_close(f).release();
            a.send(cancel("1")).unwrap();
            flush().await;
            a.close();
            assert!(got.lock().unwrap().is_empty(), "{kind:?}");
            assert_eq!(*closed.lock().unwrap(), 0, "{kind:?}");
        }
    });
}

#[test]
fn closing_from_the_peer_notifies_on_close_once() {
    run(|_spawn| async move {
        for kind in KINDS {
            let (p1, p2) = pair(kind);
            let (closes, f1) = flag();
            let _r1 = p1.on_close(f1);
            let (released_count, f2) = flag();
            p1.on_close(f2).release();
            p2.close();
            p1.close();
            assert_eq!(*closes.lock().unwrap(), 1, "{kind:?}");
            assert_eq!(*released_count.lock().unwrap(), 0, "{kind:?}");
            let (late, f3) = flag();
            let _r3 = p1.on_close(f3);
            assert_eq!(*late.lock().unwrap(), 1, "{kind:?}");
            assert!(p1.recv().await.is_none(), "{kind:?}");
        }
    });
}

// --- ChannelTransport (the port of MessagePortTransport) --------------------------------------

fn binary_value() -> JsonValue {
    JsonValue::object([
        (
            "a",
            JsonValue::Binary(TypedArray::Uint32(vec![1, 0xffff_ffff])),
        ),
        ("f", JsonValue::Binary(TypedArray::Float64(vec![0.5, -0.0]))),
        ("s", JsonValue::from("ünï 🚀")),
    ])
}

#[test]
fn carries_requests_responses_and_typed_arrays_through_every_transport() {
    run(|spawn| async move {
        for kind in KINDS {
            let r = rig(&spawn);
            let (client_end, server_end) = pair(kind);
            r.keep(r.server.attach(server_end));
            let client = ApiClient::new(client_end, ApiClientOptions::new(Arc::clone(&spawn)));
            let answer = client
                .call::<TestEcho>(
                    EchoParams {
                        value: binary_value(),
                    },
                    &ApiCallOptions::default(),
                )
                .await
                .unwrap();
            assert_eq!(answer.value, binary_value(), "{kind:?}");
            let JsonValue::Binary(TypedArray::Float64(f)) = answer.value.get("f").unwrap() else {
                panic!("not a Float64Array");
            };
            assert!(f[1] == 0.0 && f[1].is_sign_negative(), "{kind:?}");
            client.dispose();
            r.server.dispose().await;
        }
    });
}

#[test]
fn closing_one_end_closes_the_peer_transport_and_fails_pending_calls() {
    run(|spawn| async move {
        for kind in KINDS {
            let r = rig(&spawn);
            let (client_end, server_end) = pair(kind);
            r.keep(r.server.attach(Arc::clone(&server_end)));
            let client = ApiClient::new(
                Arc::clone(&client_end),
                ApiClientOptions::new(Arc::clone(&spawn)),
            );
            let pending =
                client.call::<TestWait>(WaitParams { key: "k".into() }, &ApiCallOptions::default());
            flush().await;
            let ctx = r
                .toy
                .wait_ctx("k")
                .expect("the request reached the handler");
            server_end.close();
            assert_eq!(pending.await.unwrap_err().code, ErrorCode::Io, "{kind:?}");
            assert!(server_end.is_closed(), "{kind:?}");
            assert!(client_end.is_closed(), "{kind:?}");
            flush().await;
            assert_eq!(r.server.connection_count(), 0, "{kind:?}");
            // The server cancelled the connection's in-flight request.
            assert!(ctx.cancel().is_cancelled(), "{kind:?}");
            server_end.send(cancel("dropped")).unwrap();
            r.server.dispose().await;
        }
    });
}

#[test]
fn drops_malformed_messages_and_reports_them() {
    run(|spawn| async move {
        let (to_peer, _peer_rx) = async_channel::unbounded::<String>();
        let (peer_tx, from_peer) = async_channel::unbounded::<String>();
        let invalid: Arc<Mutex<Vec<String>>> = Arc::default();
        let into = Arc::clone(&invalid);
        let t = Arc::new(ChannelTransport::new(
            to_peer,
            from_peer,
            ChannelOptions {
                on_invalid: Some(Arc::new(move |m| into.lock().unwrap().push(m.to_owned()))),
            },
        ));
        let got: Arc<Mutex<Vec<Envelope>>> = Arc::default();
        let (into, reader) = (Arc::clone(&got), Arc::clone(&t));
        spawn(Box::pin(async move {
            while let Some(f) = reader.recv().await {
                into.lock().unwrap().push(f);
            }
        }));
        peer_tx.try_send(r#"{"kind":"nope"}"#.to_owned()).unwrap();
        peer_tx.try_send("text".to_owned()).unwrap();
        peer_tx
            .try_send(r#"{"kind":"cancel","id":"ok"}"#.to_owned())
            .unwrap();
        flush().await;
        assert_eq!(ids(&got), ["ok"]);
        assert_eq!(*invalid.lock().unwrap(), [r#"{"kind":"nope"}"#, "text"]);
        t.close();
    });
}

#[test]
fn round_trips_typed_arrays_through_a_real_worker_thread() {
    run(|spawn| async move {
        // The "worker" echoes every text frame back on its own thread.
        let (to_worker, worker_rx) = async_channel::unbounded::<String>();
        let (worker_tx, from_worker) = async_channel::unbounded::<String>();
        let worker = std::thread::spawn(move || {
            while let Ok(text) = worker_rx.recv_blocking() {
                if worker_tx.send_blocking(text).is_err() {
                    return;
                }
            }
        });
        let t = Arc::new(ChannelTransport::new(
            to_worker,
            from_worker,
            ChannelOptions::default(),
        ));
        let result = JsonValue::object([
            ("rows", JsonValue::Binary(TypedArray::Int32(vec![-1, 2]))),
            ("bytes", JsonValue::Binary(TypedArray::Uint8(vec![0, 255]))),
        ]);
        t.send(Envelope::Response {
            id: "w".into(),
            result: Payload::value(result.clone()),
        })
        .unwrap();
        let got = t.recv().await.unwrap();
        let Envelope::Response { id, result: back } = got else {
            panic!("not a response");
        };
        assert_eq!(id, "w");
        assert_eq!(decode_payload::<JsonValue>(back).unwrap(), result);
        t.close();
        worker.join().unwrap();
        let _ = spawn;
    });
}

#[test]
fn a_bridged_channel_end_notices_the_closed_channel_itself() {
    run(|_spawn| async move {
        // Two ends without shared state (a pipe bridge): the closed channel is seen by the peer.
        let (a_tx, b_rx) = async_channel::unbounded();
        let (b_tx, a_rx) = async_channel::unbounded();
        let a = ChannelTransport::new(a_tx, a_rx, ChannelOptions::default());
        let b = ChannelTransport::new(b_tx, b_rx, ChannelOptions::default());
        let (b_closed, fb) = flag();
        let _rb = b.on_close(fb);
        a.close();
        assert!(b.is_closed());
        assert_eq!(*b_closed.lock().unwrap(), 1);
        assert!(b.recv().await.is_none());
    });
}

// --- envelope round trip (transports.prop.test.ts) --------------------------------------------

fn typed_array() -> impl Strategy<Value = TypedArray> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..64).prop_map(TypedArray::Uint8),
        prop::collection::vec(any::<i8>(), 0..16).prop_map(TypedArray::Int8),
        prop::collection::vec(any::<u16>(), 0..16).prop_map(TypedArray::Uint16),
        prop::collection::vec(any::<i16>(), 0..16).prop_map(TypedArray::Int16),
        prop::collection::vec(any::<u32>(), 0..16).prop_map(TypedArray::Uint32),
        prop::collection::vec(any::<i32>(), 0..16).prop_map(TypedArray::Int32),
        prop::collection::vec(any::<f32>(), 0..16).prop_map(TypedArray::Float32),
        prop::collection::vec(any::<f64>(), 0..16).prop_map(TypedArray::Float64),
        prop::collection::vec(any::<i64>(), 0..4).prop_map(TypedArray::BigInt64),
        prop::collection::vec(any::<u64>(), 0..4).prop_map(TypedArray::BigUint64),
    ]
}

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[a-z$_]{0,8}",
        prop::string::string_regex("\\$\\$?[a-z]{0,4}").unwrap(),
    ]
}

fn payload() -> impl Strategy<Value = JsonValue> {
    let leaf = prop_oneof![
        text().prop_map(JsonValue::String),
        any::<f64>().prop_map(JsonValue::Number),
        any::<i32>().prop_map(|n| JsonValue::Number(f64::from(n))),
        any::<bool>().prop_map(JsonValue::Bool),
        Just(JsonValue::Null),
        typed_array().prop_map(JsonValue::Binary),
        any::<i64>().prop_map(|n| JsonValue::BigInt(n.to_string())),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(JsonValue::Array),
            prop::collection::btree_map(text(), inner, 0..4).prop_map(JsonValue::Object),
        ]
    })
}

const ERROR_CODES: [ErrorCode; 5] = [
    ErrorCode::Conflict,
    ErrorCode::GitFailed,
    ErrorCode::NotFound,
    ErrorCode::Cancelled,
    ErrorCode::Internal,
];
const KEYS: [&str; 3] = ["k", "error.x", "ünïcode.key"];

fn error_dto() -> impl Strategy<Value = ErrorDto> {
    (
        0..5usize,
        0..3usize,
        text(),
        text(),
        prop::option::of(0..5usize),
    )
        .prop_map(|(code, key, fallback, stderr, nested)| {
            let mut e = AppError::new(ERROR_CODES[code], Message::new(KEYS[key], fallback))
                .with_stderr_tail(stderr.clone())
                .with_exit_code(128);
            if let Some(n) = nested {
                let inner: BTreeMap<String, gitaverse_kernel::DetailValue> = [
                    ("code".to_owned(), ERROR_CODES[n].as_str().into()),
                    ("fallback".to_owned(), stderr.into()),
                ]
                .into_iter()
                .collect();
                e = e.with_detail("inner", inner);
            }
            ErrorDto::from_app_error(&e)
        })
}

fn envelope() -> impl Strategy<Value = Envelope> {
    let id = "[^\\u{0}]{1,32}";
    prop_oneof![
        (id, "[a-z.]{1,40}", payload()).prop_map(|(id, method, p)| Envelope::Request {
            id,
            method,
            params: Payload::value(p),
            meta: None,
        }),
        ("[^\\u{0}]{0,32}", payload()).prop_map(|(id, p)| Envelope::Response {
            id,
            result: Payload::value(p),
        }),
        ("[^\\u{0}]{0,32}", error_dto()).prop_map(|(id, error)| Envelope::Error { id, error }),
        ("[a-z.]{1,40}", payload()).prop_map(|(event, p)| Envelope::Event {
            event,
            payload: Payload::value(p),
        }),
        id.prop_map(|id| Envelope::Cancel { id }),
    ]
}

/// What two envelopes are compared on: kind, id, name, decoded payload, error.
fn canon(
    e: &Envelope,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<JsonValue>,
    Option<ErrorDto>,
) {
    let decode = |p: &Payload| decode_payload::<JsonValue>(p.clone()).ok();
    match e {
        Envelope::Request {
            id, method, params, ..
        } => (
            "request".into(),
            Some(id.clone()),
            Some(method.clone()),
            decode(params),
            None,
        ),
        Envelope::Response { id, result } => (
            "response".into(),
            Some(id.clone()),
            None,
            decode(result),
            None,
        ),
        Envelope::Error { id, error } => (
            "error".into(),
            Some(id.clone()),
            None,
            None,
            Some(error.clone()),
        ),
        Envelope::Event { event, payload } => (
            "event".into(),
            None,
            Some(event.clone()),
            decode(payload),
            None,
        ),
        Envelope::Cancel { id } => ("cancel".into(), Some(id.clone()), None, None, None),
    }
}

fn through(from: &Arc<dyn Transport>, to: &Arc<dyn Transport>, frame: Envelope) -> Vec<Envelope> {
    from.send(frame).unwrap();
    smol::block_on(async {
        let next = futures_lite::future::or(async { to.recv().await }, async {
            for _ in 0..64 {
                futures_lite::future::yield_now().await;
            }
            None
        })
        .await;
        next.into_iter().collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn every_generated_envelope_is_well_formed(e in envelope()) {
        prop_assert!(is_envelope(&serde_json::to_value(&e).unwrap()));
    }

    #[test]
    fn in_process_json_preserves_the_envelope(e in envelope()) {
        let (a, b) = InProcessTransport::pair_with(InProcessOptions { json: true });
        let (a, b): (Arc<dyn Transport>, Arc<dyn Transport>) = (a, b);
        let got = through(&a, &b, e.clone());
        a.close();
        prop_assert_eq!(got.len(), 1);
        prop_assert_eq!(canon(&got[0]), canon(&e));
    }

    #[test]
    fn in_process_by_reference_delivers_the_same_frame(e in envelope()) {
        let (a, b) = InProcessTransport::pair();
        let (a, b): (Arc<dyn Transport>, Arc<dyn Transport>) = (a, b);
        let got = through(&b, &a, e.clone());
        a.close();
        prop_assert_eq!(got.len(), 1);
        let same = match (&got[0], &e) {
            (Envelope::Request { params: x, .. }, Envelope::Request { params: y, .. })
            | (Envelope::Response { result: x, .. }, Envelope::Response { result: y, .. })
            | (Envelope::Event { payload: x, .. }, Envelope::Event { payload: y, .. }) => x.same_value(y),
            _ => canon(&got[0]) == canon(&e),
        };
        prop_assert!(same);
    }

    #[test]
    fn the_channel_transport_preserves_the_envelope(e in envelope()) {
        let (a, b) = ChannelTransport::pair();
        let (a, b): (Arc<dyn Transport>, Arc<dyn Transport>) = (a, b);
        let got = through(&a, &b, e.clone());
        a.close();
        prop_assert_eq!(got.len(), 1);
        prop_assert_eq!(canon(&got[0]), canon(&e));
    }

    #[test]
    fn the_json_codec_preserves_the_envelope_typed_arrays_as_base64(e in envelope()) {
        let decoded = envelope_from_json(&envelope_to_json(&e).unwrap()).unwrap();
        prop_assert_eq!(canon(&decoded), canon(&e));
    }
}

#[test]
fn a_frame_a_text_transport_cannot_encode_is_refused() {
    // Rust addition: a payload whose `Serialize` fails is the counterpart of a DataCloneError.
    #[derive(Debug)]
    struct Unencodable;
    impl serde::Serialize for Unencodable {
        fn serialize<S: serde::Serializer>(&self, _s: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot encode"))
        }
    }
    let (a, _b) = ChannelTransport::pair();
    let e = a
        .send(Envelope::Event {
            event: "e".into(),
            payload: Payload::value(Unencodable),
        })
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "error.api.sendFailed");
    let _ = json!(null);
    let _ = Release::noop();
}
