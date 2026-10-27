//! Port of `queries/internal/internal.test.ts`.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_lite::future::{block_on, yield_now};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Priority, Result, ResultStream,
    StreamSummary, TimerSource, deferred,
};
use gitaverse_testing::FakeClock;
use gitaverse_testing::read_model::{ScenarioBuilder, files};
use serde::Serialize;

use super::call::{aborted, call_scope, map_limit, scoped, session_token, stable_key};
use super::cursor::{decode_cursor, encode_cursor, page_size, parse_count};
use super::revs::oid_revspec;
use super::stream::collect;
use crate::test_support::core_of;

fn failure(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("k", "x"))
}

// --- callScope / scoped ------------------------------------------------------------------------

#[test]
fn passes_options_through_without_a_clock_timeout_to_every_child_call() {
    let c = CancellationToken::new();
    let o = CallOptions {
        cancel: c.clone(),
        priority: None,
        timeout: Some(Duration::from_millis(5)),
        correlation_id: Some("x".into()),
    };
    let scope = call_scope(&o, None, Priority::Visible);
    assert!(scope.options.cancel.same_as(&c));
    assert_eq!(scope.options.priority, Some(Priority::Visible));
    assert_eq!(scope.options.timeout, Some(Duration::from_millis(5)));
    assert_eq!(scope.options.correlation_id.as_deref(), Some("x"));
    let plain = call_scope(&CallOptions::default(), None, Priority::Background);
    assert_eq!(plain.options.priority, Some(Priority::Background));
    assert_eq!(plain.options.timeout, None);
    assert_eq!(plain.options.correlation_id, None);
}

#[test]
fn turns_timeout_into_one_deadline_with_a_clock() {
    let clock = FakeClock::new();
    let c = CancellationToken::new();
    let o = CallOptions {
        cancel: c,
        priority: Some(Priority::Interactive),
        timeout: Some(Duration::from_millis(100)),
        correlation_id: None,
    };
    let scope = call_scope(&o, Some(&clock as &dyn TimerSource), Priority::Visible);
    assert_eq!(scope.options.timeout, None);
    assert_eq!(scope.options.priority, Some(Priority::Interactive));
    assert!(!scope.cancel().is_cancelled());
    clock.advance(Duration::from_millis(100));
    assert!(scope.cancel().is_cancelled());
    assert_eq!(
        aborted(scope.cancel()).map(|e| e.code()),
        Some(ErrorCode::Timeout)
    );
    drop(scope);
    // The caller's own cancellation also cancels the scope.
    let c2 = CancellationToken::new();
    let s2 = call_scope(
        &CallOptions {
            cancel: c2.clone(),
            timeout: Some(Duration::from_millis(100)),
            ..CallOptions::default()
        },
        Some(&clock as &dyn TimerSource),
        Priority::Visible,
    );
    c2.cancel();
    assert_eq!(
        aborted(s2.cancel()).map(|e| e.code()),
        Some(ErrorCode::Cancelled)
    );
    drop(s2);
    assert!(aborted(&CancellationToken::new()).is_none());
    // Dropping a scope releases its timer.
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn scoped_short_circuits_a_cancelled_call_and_releases_on_failure() {
    block_on(async {
        let c = CancellationToken::new();
        c.cancel();
        let mut ran = false;
        let r: Result<i32> = scoped(
            &CallOptions::with_cancel(c),
            None,
            Priority::Visible,
            |_| {
                ran = true;
                async { Ok(1) }
            },
        )
        .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert!(!ran);
        // TS: a throwing body still releases the scope. Rust bodies fail with `Err` (panics are
        // defects); the deadline timer is released either way.
        let fake = FakeClock::new();
        let clock: Arc<dyn TimerSource> = Arc::new(fake.clone());
        let r: Result<i32> = scoped(
            &CallOptions {
                timeout: Some(Duration::from_millis(10)),
                ..CallOptions::default()
            },
            Some(&clock),
            Priority::Visible,
            |_| async { Err(failure(ErrorCode::Internal)) },
        )
        .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Internal);
        assert_eq!(fake.pending_timers(), 0);
    });
}

// --- mapLimit ----------------------------------------------------------------------------------

#[test]
fn map_limit_keeps_order_and_the_concurrency_bound() {
    block_on(async {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let r = map_limit(&[1, 2, 3, 4, 5, 6, 7], 3, |x, _| {
            let active = &active;
            let peak = &peak;
            async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(x * 10)
            }
        })
        .await;
        assert_eq!(r.unwrap(), [10, 20, 30, 40, 50, 60, 70]);
        assert_eq!(peak.load(Ordering::SeqCst), 3);
        let empty: Vec<i32> = Vec::new();
        assert_eq!(
            map_limit(&empty, 4, |_, _| async { Ok(1) }).await.unwrap(),
            Vec::<i32>::new()
        );
    });
}

#[test]
fn map_limit_stops_starting_work_after_the_first_failure() {
    block_on(async {
        let started = Mutex::new(Vec::new());
        let r = map_limit(&[1, 2, 3, 4, 5], 1, |x, _| {
            let started = &started;
            async move {
                started.lock().unwrap().push(x);
                if x == 2 {
                    Err(failure(ErrorCode::GitFailed))
                } else {
                    Ok(x)
                }
            }
        })
        .await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::GitFailed);
        assert_eq!(*started.lock().unwrap(), [1, 2]);
    });
}

// --- tokenOf / stableKey -----------------------------------------------------------------------

#[test]
fn gives_each_object_a_distinct_stable_token() {
    let data = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
    let a = core_of(&data);
    let b = core_of(&data);
    assert_eq!(session_token(&a), session_token(&a));
    assert_eq!(session_token(&a), session_token(&a.clone()));
    assert_ne!(session_token(&a), session_token(&b));
}

#[test]
fn is_independent_of_key_order_and_undefined_fields() {
    #[derive(Serialize)]
    struct Ab {
        b: i32,
        a: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        c: Option<i32>,
    }
    #[derive(Serialize)]
    struct Ba {
        a: &'static str,
        b: i32,
    }
    #[derive(Serialize)]
    struct One {
        a: i32,
    }
    assert_eq!(
        stable_key(&Ab {
            b: 1,
            a: "x",
            c: None
        }),
        stable_key(&Ba { a: "x", b: 1 })
    );
    assert_ne!(stable_key(&One { a: 1 }), stable_key(&One { a: 2 }));
}

// --- cursors -----------------------------------------------------------------------------------

#[test]
fn cursors_round_trip_and_reject_anything_malformed() {
    let c = encode_cursor("t1", &["abc".into(), "12".into()]);
    assert_eq!(decode_cursor(&c, "t1", 2).unwrap(), ["abc", "12"]);
    let long = format!("t1.{}.1", "a".repeat(5000));
    for bad in [
        "",
        "t1",
        "t1.abc",
        "t2.abc.12",
        "t1.a b.12",
        "t1.abc.12.3",
        long.as_str(),
    ] {
        assert_eq!(
            decode_cursor(bad, "t1", 2).unwrap_err().code(),
            ErrorCode::InvalidArgument,
            "{bad:?}"
        );
    }
}

#[test]
fn parse_count_accepts_canonical_non_negative_integers_only() {
    assert_eq!(parse_count("0"), Some(0));
    assert_eq!(parse_count("42"), Some(42));
    for bad in ["", "-1", "01", "1.5", "1e3", " 1", "9999999999999999"] {
        assert_eq!(parse_count(bad), None, "{bad:?}");
    }
}

#[test]
fn page_size_validates_the_range() {
    assert_eq!(page_size(None, 10, 20).unwrap(), 10);
    assert_eq!(page_size(Some(20), 10, 20).unwrap(), 20);
    assert!(page_size(Some(21), 10, 20).is_err());
    assert!(page_size(Some(0), 10, 20).is_err());
}

#[test]
fn oid_revspec_accepts_full_sha1_and_sha256_ids_only() {
    assert!(oid_revspec(&"a".repeat(40)).is_ok());
    assert!(oid_revspec(&"b".repeat(64)).is_ok());
    for bad in [
        "a".repeat(39),
        "A".repeat(40),
        "HEAD".into(),
        "a".repeat(50),
    ] {
        assert_eq!(
            oid_revspec(&bad).unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
    }
}

// --- collect -----------------------------------------------------------------------------------

fn numbers(n: u64, end: Result<StreamSummary>) -> ResultStream<u64> {
    ResultStream::new(move |push, _token| async move {
        for i in 0..n {
            push.push(i).await;
        }
        end
    })
}

#[expect(clippy::unnecessary_wraps, reason = "the producer's completion type")]
fn done(n: u64) -> Result<StreamSummary> {
    Ok(StreamSummary {
        count: n,
        partial: false,
    })
}

#[test]
fn takes_a_prefix_and_cancels_the_rest_reads_short_streams_to_their_end() {
    block_on(async {
        let never = CancellationToken::new();
        assert_eq!(
            collect(numbers(10, done(10)), 3, &never).await.unwrap(),
            [0, 1, 2]
        );
        assert_eq!(
            collect(numbers(2, done(2)), 3, &never).await.unwrap(),
            [0, 1]
        );
        assert_eq!(
            collect(numbers(5, done(5)), 0, &never).await.unwrap(),
            Vec::<u64>::new()
        );
    });
}

#[test]
fn returns_the_stream_failure_and_the_callers_cancellation() {
    block_on(async {
        let never = CancellationToken::new();
        let e = collect(numbers(2, Err(failure(ErrorCode::ParseError))), 5, &never)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError);
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(json["details"]["partial"], true);
        assert_eq!(json["details"]["count"], 2);

        let c = CancellationToken::new();
        let (open, gate) = deferred::<()>();
        let stream = ResultStream::new(move |push, _token| async move {
            push.push(1_u64).await;
            let _ = gate.await;
            done(1)
        });
        let pending = collect(stream, 5, &c);
        let canceller = async {
            yield_now().await;
            c.cancel();
            open.resolve(());
        };
        let (r, ()) = futures_lite::future::zip(pending, canceller).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    });
}
