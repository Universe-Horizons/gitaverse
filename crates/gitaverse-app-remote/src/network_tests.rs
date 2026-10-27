//! Port of the `NetworkGate` half of `remote/internal/network.test.ts`; the
//! `runNetwork`/`withNetworkOptions` half uses the world fixture (`tests/network.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use futures_lite::future::{block_on, poll_once, zip};
use gitaverse_kernel::{CancellationToken, deferred};

use super::*;

fn order_of(order: &Mutex<Vec<String>>) -> Vec<String> {
    lock(order).clone()
}

#[test]
fn serialises_holders_of_one_key_in_fifo_order_and_lets_other_keys_run() {
    let gate = NetworkGate::new();
    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let (first, first_done) = deferred::<()>();
    let o = CallOptions::default();
    let log = |s: &str| lock(&order).push(s.to_owned());
    let mut a = Box::pin(gate.run(
        "r",
        || async {
            log("a start");
            first_done.await;
            log("a end");
            Ok("a")
        },
        &o,
    ));
    let mut b = Box::pin(gate.run(
        "r",
        || async {
            log("b");
            Ok("b")
        },
        &o,
    ));
    assert!(block_on(poll_once(&mut a)).is_none());
    assert!(block_on(poll_once(&mut b)).is_none());
    let other = block_on(gate.run(
        "s",
        || async {
            log("other");
            Ok("s")
        },
        &o,
    ));
    assert_eq!(other.unwrap(), "s");
    assert!(gate.busy("r"));
    first.resolve(());
    let (ra, rb) = block_on(zip(a, b));
    assert_eq!(ra.unwrap(), "a");
    assert_eq!(rb.unwrap(), "b");
    assert_eq!(order_of(&order), ["a start", "other", "a end", "b"]);
    assert!(!gate.busy("r"));
}

#[test]
fn a_waiter_whose_signal_aborts_leaves_the_queue_with_cancelled_and_never_runs() {
    let gate = NetworkGate::new();
    let (hold, held) = deferred::<()>();
    let o = CallOptions::default();
    let mut a = Box::pin(gate.run(
        "r",
        || async {
            held.await;
            Ok(1)
        },
        &o,
    ));
    let cancel = CancellationToken::new();
    let ran = Mutex::new(false);
    let ob = CallOptions::with_cancel(cancel.clone());
    let mut b = Box::pin(gate.run(
        "r",
        || async {
            *lock(&ran) = true;
            Ok(2)
        },
        &ob,
    ));
    let mut c = Box::pin(gate.run("r", || async { Ok(3) }, &o));
    assert!(block_on(poll_once(&mut a)).is_none());
    assert!(block_on(poll_once(&mut b)).is_none());
    assert!(block_on(poll_once(&mut c)).is_none());
    cancel.cancel();
    let rb = block_on(b);
    assert_eq!(rb.unwrap_err().code(), ErrorCode::Cancelled);
    hold.resolve(());
    let (ra, rc) = block_on(zip(a, c));
    assert_eq!(ra.unwrap(), 1);
    assert_eq!(rc.unwrap(), 3);
    assert!(!*lock(&ran));
}

#[test]
fn refuses_at_once_with_an_already_aborted_signal() {
    let gate = NetworkGate::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = block_on(gate.run("r", || async { Ok(1) }, &CallOptions::with_cancel(cancel)));
    assert!(r.is_err());
    assert!(!gate.busy("r"));
}

#[test]
fn releases_the_key_when_the_body_throws_a_defect() {
    let gate = NetworkGate::new();
    let o = CallOptions::default();
    let thrown = catch_unwind(AssertUnwindSafe(|| {
        block_on(gate.run(
            "r",
            || async {
                let defect = std::hint::black_box(true);
                assert!(!defect, "defect");
                Ok(0)
            },
            &o,
        ))
    }));
    assert!(thrown.is_err());
    assert_eq!(
        block_on(gate.run("r", || async { Ok("next") }, &o)).unwrap(),
        "next"
    );
}
