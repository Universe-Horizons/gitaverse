//! Port of `scripted/scripted-port.test.ts`.

use futures_lite::FutureExt;
use futures_lite::future::{block_on, poll_once};
use gitaverse_domain::Oid;
use gitaverse_kernel::{CancellationToken, Priority};

use super::*;
use crate::clock::FakeClock;

/// A small write port, shaped like the real ones.
trait CommitLikePort: Send + Sync {
    fn commit<'a>(
        &'a self,
        repo: &'a str,
        message: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>>;
    fn amend<'a>(&'a self, repo: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<Oid>>;
}

crate::scripted_port! {
    /// Scripted `CommitLikePort`.
    struct ScriptedCommit: CommitLikePort {
        fn commit<'a>(&'a self, repo: &'a str, message: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<Oid>>;
        fn amend<'a>(&'a self, repo: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<Oid>>;
    }
}

trait FirePort: Send + Sync {
    fn fire(&self) -> BoxFuture<'_, ()>;
    fn count(&self, n: u32) -> bool;
}

crate::scripted_port! {
    /// Scripted `FirePort`.
    struct ScriptedFire: FirePort {
        fn fire(&self) -> BoxFuture<'_, ()>;
        fn count(&self, n: u32) -> bool;
    }
}

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn o() -> CallOptions {
    CallOptions::default()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the scripted value is the method's `Result`"
)]
fn ok(c: char) -> Result<Oid> {
    Ok(oid(c))
}

fn panic_text(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn returns_scripted_values_for_expected_calls_and_records_them() {
    let p = ScriptedCommit::new("commit");
    p.expect_call("commit").returns(ok('1'));
    assert_eq!(block_on(p.commit("/r", "msg", &o())).unwrap(), oid('1'));
    let calls = p.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "commit");
    assert!(calls[0].expected);
    // Rust records every parameter, the `CallOptions` included.
    assert_eq!(calls[0].args.len(), 3);
    let to_commit = p.calls_to("commit");
    assert_eq!(
        to_commit[0].get::<String>(0).map(String::as_str),
        Some("/r")
    );
    assert_eq!(
        to_commit[0].get::<String>(1).map(String::as_str),
        Some("msg")
    );
    assert!(to_commit[0].call_options().is_some());
    p.verify_no_unexpected_calls();
    p.verify_all_expectations_met();
}

#[test]
fn an_unexpected_call_resolves_err_internal_no_throw_and_fails_verification() {
    let p = ScriptedCommit::new("commit");
    let r = block_on(p.amend("/r", &o()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Internal);
    assert!(!p.calls()[0].expected);
    let text = panic_text(|| p.verify_no_unexpected_calls());
    assert!(text.contains("commit.amend(\"/r\""), "{text}");
}

#[test]
fn matches_leading_arguments_deeply_or_with_a_predicate() {
    let p = ScriptedCommit::new("commit");
    p.expect_call("commit")
        .with_args(vec![ArgMatcher::str("/r"), ArgMatcher::str("second")])
        .returns(ok('2'));
    p.expect_call("commit")
        .when(|args| {
            args.get::<String>(1)
                .is_some_and(|message| message.starts_with("fi"))
        })
        .returns(ok('1'));
    assert_eq!(block_on(p.commit("/r", "first", &o())).unwrap(), oid('1'));
    let interactive = CallOptions {
        priority: Some(Priority::Interactive),
        ..CallOptions::default()
    };
    assert_eq!(
        block_on(p.commit("/r", "second", &interactive)).unwrap(),
        oid('2')
    );
    assert_eq!(
        block_on(p.commit("/other", "second", &o()))
            .unwrap_err()
            .code(),
        ErrorCode::Internal
    );
}

#[test]
fn expectations_are_consumed_in_declaration_order_times_and_persist() {
    let p = ScriptedCommit::new("c");
    p.expect_call("commit").returns(ok('1'));
    p.expect_call("commit").returns(ok('2')).times(2);
    p.expect_call("amend").returns(ok('1')).persist();
    let got: Vec<Oid> = (0..3)
        .map(|i| block_on(p.commit("/r", &i.to_string(), &o())).unwrap())
        .collect();
    assert_eq!(got, [oid('1'), oid('2'), oid('2')]);
    for _ in 0..5 {
        block_on(p.amend("/r", &o())).unwrap();
    }
    assert_eq!(
        block_on(p.commit("/r", "x", &o())).unwrap_err().code(),
        ErrorCode::Internal
    );
    p.verify_all_expectations_met();
}

#[test]
fn verify_all_expectations_met_reports_unused_expectations() {
    let p = ScriptedCommit::new("c");
    p.expect_call("commit").returns(ok('1')).times(2);
    p.expect_call("amend").returns(ok('1')).persist();
    block_on(p.commit("/r", "once", &o())).unwrap();
    let text = panic_text(|| p.verify_all_expectations_met());
    assert!(text.contains("c.commit: used 1 of 2"), "{text}");
    assert!(text.contains("c.amend: used 0 of at least 1"), "{text}");
}

#[test]
fn times_rejects_non_positive_and_fractional_counts() {
    // A fractional count is unrepresentable in `usize`.
    let p = ScriptedCommit::new("c");
    assert!(
        panic_text(|| {
            p.expect_call("commit").times(0);
        })
        .contains("positive integer")
    );
}

#[test]
fn defaults_to_resolving_undefined() {
    let p = ScriptedFire::new("x");
    p.expect_call("fire");
    block_on(p.fire());
    p.verify_all_expectations_met();
}

#[test]
fn throws_rejects_the_call_a_defect() {
    let p = ScriptedCommit::new("c");
    p.expect_call("commit").panics("defect");
    let outcome = block_on(std::panic::AssertUnwindSafe(p.commit("/r", "m", &o())).catch_unwind());
    let payload = outcome.unwrap_err();
    assert_eq!(
        payload.downcast_ref::<String>().map(String::as_str),
        Some("defect")
    );
}

#[test]
fn delays_waits_on_the_clock_and_ends_with_err_cancelled_when_aborted() {
    let clock = FakeClock::new();
    let p = ScriptedCommit::with_clock("c", Arc::new(clock.clone()));
    p.expect_call("commit")
        .returns(ok('1'))
        .delays_ms(100)
        .times(2);
    let opts = o();
    let mut first = p.commit("/r", "a", &opts);
    clock.advance_ms(99);
    assert!(block_on(poll_once(&mut first)).is_none());
    clock.advance_ms(1);
    assert_eq!(block_on(first).unwrap(), oid('1'));

    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let mut second = p.commit("/r", "b", &opts);
    assert!(block_on(poll_once(&mut second)).is_none());
    cancel.cancel();
    assert_eq!(block_on(second).unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(clock.pending_timers(), 0);
}

#[test]
fn delays_without_a_clock_waits_in_real_time_a_signal_that_never_aborts_is_fine() {
    let p = ScriptedCommit::new("c");
    p.expect_call("commit").returns(ok('1')).delays_ms(2);
    let opts = CallOptions::with_cancel(CancellationToken::new());
    assert_eq!(block_on(p.commit("/r", "a", &opts)).unwrap(), oid('1'));
}

#[test]
fn synchronous_methods_are_recorded_and_unexpected_ones_return_a_neutral_value() {
    // Rust-only: methods that do not return a future go through `invoke_sync`.
    let p = ScriptedFire::new("f");
    p.expect_call("count")
        .with_args(vec![ArgMatcher::eq(3u32)])
        .returns(true);
    assert!(p.count(3));
    assert!(!p.count(4));
    assert_eq!(p.calls_to("count")[1].get::<u32>(0), Some(&4));
    assert!(panic_text(|| p.verify_no_unexpected_calls()).contains("f.count(4)"));
}

#[test]
fn a_value_of_the_wrong_type_is_a_clear_panic() {
    // Rust-only: values are type-checked when the call returns them.
    let p = ScriptedCommit::new("c");
    p.expect_call("commit").returns(42u32);
    let payload = block_on(std::panic::AssertUnwindSafe(p.commit("/r", "m", &o())).catch_unwind())
        .unwrap_err();
    let text = payload
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(
        text.contains("does not have the method's return type"),
        "{text}"
    );
}
