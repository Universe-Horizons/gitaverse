//! Port of `workspaces/sessions.test.ts`.

use futures_lite::future::{poll_once, zip};
use gitaverse_kernel::{Deferred, ErrorCode, deferred};

use super::*;
use crate::test_support::{FakeSessions, o, run, sessions_of};

fn gate() -> (gitaverse_kernel::Resolver<()>, Deferred<()>) {
    deferred::<()>()
}

#[test]
fn closes_a_session_it_opened_once_the_last_concurrent_user_is_done() {
    let s = FakeSessions::new();
    let ws = sessions_of(&s);
    let (open_first, first) = gate();
    let (open_second, second) = gate();
    let call = o();
    let a = with_session(
        &ws,
        "/r/a",
        WithSessionOptions::default(),
        &call,
        |_, _| async move {
            first.await;
            Ok("a".to_owned())
        },
    );
    let probe = Arc::clone(&s);
    let b = with_session(
        &ws,
        "/r/a",
        WithSessionOptions::default(),
        &call,
        |session, _| async move {
            second.await;
            // Still usable: the other user finished but must not have closed it.
            assert!(probe.closed().is_empty());
            Ok(session.id.as_str().to_owned())
        },
    );
    let (ra, rb) = run(async {
        let mut a = Box::pin(a);
        let mut b = Box::pin(b);
        assert!(poll_once(&mut a).await.is_none());
        assert!(poll_once(&mut b).await.is_none());
        open_first.resolve(());
        let ra = a.await;
        assert!(s.closed().is_empty());
        open_second.resolve(());
        (ra, b.await)
    });
    assert_eq!(ra.unwrap(), "a");
    assert_eq!(rb.unwrap(), "s:/r/a");
    assert_eq!(s.closed(), ["s:/r/a"]);
    assert_eq!(s.open_count(), 0);
}

#[test]
fn never_closes_a_session_that_was_open_before() {
    let s = FakeSessions::new();
    s.preopen("/r/a", SessionVisibility::Background);
    let r = run(with_session(
        &sessions_of(&s),
        "/r/a",
        WithSessionOptions::default(),
        &o(),
        |_, opened| async move { Ok(opened) },
    ));
    assert!(!r.unwrap());
    assert!(s.closed().is_empty());
}

#[test]
fn keeps_the_session_when_any_concurrent_user_asked_for_keep_open() {
    let s = FakeSessions::new();
    let ws = sessions_of(&s);
    let (open, g) = gate();
    let call = o();
    let a = with_session(
        &ws,
        "/r/a",
        WithSessionOptions::default(),
        &call,
        |_, _| async move {
            g.await;
            Ok(1)
        },
    );
    let b = with_session(
        &ws,
        "/r/a",
        WithSessionOptions {
            visibility: Some(SessionVisibility::Hidden),
            keep_open: true,
        },
        &call,
        |_, _| async { Ok(2) },
    );
    run(async {
        let mut a = Box::pin(a);
        assert!(poll_once(&mut a).await.is_none());
        assert_eq!(b.await.unwrap(), 2);
        open.resolve(());
        assert_eq!(a.await.unwrap(), 1);
    });
    assert!(s.closed().is_empty());
}

#[test]
fn leaves_a_session_the_user_took_over_and_closes_after_a_panicking_callback() {
    let s = FakeSessions::new();
    let ws = sessions_of(&s);
    let taker = Arc::clone(&s);
    run(with_session(
        &ws,
        "/r/a",
        WithSessionOptions::default(),
        &o(),
        |_, _| async move {
            taker.take("/r/a", SessionVisibility::Visible);
            Ok(())
        },
    ))
    .unwrap();
    assert!(s.closed().is_empty());
    let thrown: Result<()> = run(with_session(
        &ws,
        "/r/b",
        WithSessionOptions::default(),
        &o(),
        |_, _| async { panic!("boom") },
    ));
    let e = thrown.unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert_eq!(e.message().key, "error.workspaces.unexpected");
    assert_eq!(s.closed(), ["s:/r/b"]);
}

#[test]
fn rust_only_a_dropped_call_gives_its_lease_back_and_keeps_the_session() {
    let s = FakeSessions::new();
    let ws = sessions_of(&s);
    let (_never, g) = gate();
    let call = o();
    run(async {
        let mut a = Box::pin(with_session(
            &ws,
            "/r/a",
            WithSessionOptions::default(),
            &call,
            |_, _| async move {
                g.await;
                Ok(())
            },
        ));
        assert!(poll_once(&mut a).await.is_none());
        drop(a);
    });
    assert!(lock(&ws.leases).is_empty());
    assert!(s.closed().is_empty());
    assert_eq!(s.open_count(), 1);
    // The open error is returned as is.
    s.fail_open(
        "/r/x",
        crate::test_support::err_of(ErrorCode::NotARepository, None),
    );
    let r: Result<()> = run(with_session(
        &ws,
        "/r/x",
        WithSessionOptions::default(),
        &o(),
        |_, _| async { Ok(()) },
    ));
    assert_eq!(r.unwrap_err().code(), ErrorCode::NotARepository);
    let (r1, r2) = run(zip(
        with_session(
            &ws,
            "/r/y",
            WithSessionOptions::default(),
            &call,
            |_, opened| async move { Ok(opened) },
        ),
        with_session(
            &ws,
            "/r/y",
            WithSessionOptions::default(),
            &call,
            |_, opened| async move { Ok(opened) },
        ),
    ));
    assert!(r1.unwrap());
    // The first call closed the session it opened before the second one listed the sessions.
    assert!(r2.unwrap());
    assert!(format!("{ws:?}").contains("WorkspaceSessions"));
}
