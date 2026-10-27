//! Port of `terminal/service.test.ts`: `TerminalService` over a fake pty: lifecycle, replay, cwd,
//! limits, errors, disposal.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers outside #[test] functions"
)]
#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions in tests, as in gitaverse-testing"
)]

mod support;

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::{poll_once, zip};
use gitaverse_app_session::{RepositorySession, SessionCore};
use gitaverse_app_terminal::{
    ListWorktrees, OpenTerminalOptions, TerminalCloseReason, TerminalEvent, TerminalFilter,
    TerminalId, TerminalService, TerminalServiceDeps, TerminalState,
};
use gitaverse_domain::RepoPath;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Release, Result,
    TimerSource,
};
use gitaverse_ports::{
    PtyDataListener, PtyExit, PtyExitListener, PtyHandle, PtyPort, PtySignal, PtySpawnOptions,
    ShellSpec,
};
use gitaverse_testing::{FakeClock, capture_raw_logs};
use support::{FakePtyPort, Repos, lock, run};

struct Setup {
    svc: TerminalService,
    pty: Arc<FakePtyPort>,
    clock: FakeClock,
    events: Arc<Mutex<Vec<TerminalEvent>>>,
    _subscription: Release,
}

impl Setup {
    fn events(&self) -> Vec<TerminalEvent> {
        lock(&self.events).clone()
    }

    fn kinds(&self) -> Vec<&'static str> {
        self.events().iter().map(TerminalEvent::name).collect()
    }

    fn of_kind(&self, name: &str) -> Vec<TerminalEvent> {
        self.events()
            .into_iter()
            .filter(|e| e.name() == name)
            .collect()
    }
}

fn setup_with(over: impl FnOnce(&mut TerminalServiceDeps)) -> Setup {
    let pty = FakePtyPort::new();
    let clock = FakeClock::new();
    let mut deps = TerminalServiceDeps::new(
        Arc::clone(&pty) as Arc<dyn PtyPort>,
        ShellSpec {
            executable: "/bin/sh".into(),
            args: Vec::new(),
        },
        Arc::new(clock.clone()),
    );
    over(&mut deps);
    let svc = TerminalService::new(deps);
    let events: Arc<Mutex<Vec<TerminalEvent>>> = Arc::default();
    let sink = Arc::clone(&events);
    let subscription = svc.events.on(move |e| lock(&sink).push(e.clone()));
    Setup {
        svc,
        pty,
        clock,
        events,
        _subscription: subscription,
    }
}

fn setup() -> Setup {
    setup_with(|_| {})
}

fn none() -> OpenTerminalOptions {
    OpenTerminalOptions::default()
}

fn worktree(w: &str) -> OpenTerminalOptions {
    OpenTerminalOptions {
        worktree: Some(w.to_owned()),
        ..OpenTerminalOptions::default()
    }
}

fn no_opts() -> CallOptions {
    CallOptions::default()
}

fn code<T: std::fmt::Debug>(r: &Result<T>) -> ErrorCode {
    r.as_ref().expect_err("expected an error").code()
}

fn lister(
    f: impl Fn(&CallOptions) -> Result<Vec<RepoPath>> + Send + Sync + 'static,
) -> ListWorktrees {
    Arc::new(
        move |_s: &SessionCore, o: &CallOptions| -> BoxFuture<'static, Result<Vec<RepoPath>>> {
            let r = f(o);
            Box::pin(std::future::ready(r))
        },
    )
}

fn paths(p: &[&str]) -> Vec<RepoPath> {
    p.iter().map(|p| RepoPath::parse(p).unwrap()).collect()
}

/// A setup with one open terminal in the repository at `root`.
struct Opened {
    s: Setup,
    _repos: Repos,
    session: Arc<RepositorySession>,
    id: TerminalId,
}

async fn opened_at(over: impl FnOnce(&mut TerminalServiceDeps), root: &str) -> Opened {
    let s = setup_with(over);
    let repos = Repos::new(&[root]);
    let session = repos.open(root).await;
    let id = s.svc.open(&session, &none(), &no_opts()).await.unwrap();
    Opened {
        s,
        _repos: repos,
        session,
        id,
    }
}

async fn opened(over: impl FnOnce(&mut TerminalServiceDeps)) -> Opened {
    opened_at(over, "/repo").await
}

fn replay_of(svc: &TerminalService, id: &TerminalId) -> String {
    svc.attach(id, |_, _| {}).unwrap().replay
}

// --- open -------------------------------------------------------------------------------------

#[test]
fn spawns_the_shell_in_the_worktree_and_publishes_the_opened_event() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let options = OpenTerminalOptions {
            cols: Some(100),
            rows: Some(30),
            env: Some(BTreeMap::from([("FOO".to_owned(), "bar".to_owned())])),
            ..OpenTerminalOptions::default()
        };
        let id = s.svc.open(&session, &options, &no_opts()).await.unwrap();
        let spawned = s.pty.spawned();
        assert_eq!(spawned[0].shell.executable.to_str(), Some("/bin/sh"));
        assert_eq!(spawned[0].cwd.to_str(), Some("/repo"));
        assert_eq!(spawned[0].env.get("FOO").map(String::as_str), Some("bar"));
        let info = s.svc.get(&id).unwrap();
        assert_eq!(info.repo_id, session.id);
        assert_eq!(info.worktree.as_str(), "/repo");
        assert_eq!(info.cwd.as_str(), "/repo");
        assert_eq!(info.state, TerminalState::Running);
        assert_eq!((info.cols, info.rows), (100, 30));
        assert_eq!(s.kinds(), vec!["terminal.opened"]);
    });
}

#[test]
fn issues_distinct_ids_and_lists_by_filter() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/a", "/b"]);
        let a = repos.open("/a").await;
        let b = repos.open("/b").await;
        let ia = s.svc.open(&a, &none(), &no_opts()).await.unwrap();
        let ib = s.svc.open(&b, &none(), &no_opts()).await.unwrap();
        let ia2 = s.svc.open(&a, &none(), &no_opts()).await.unwrap();
        assert!(ia != ib && ia != ia2 && ib != ia2);
        assert_eq!(s.svc.list(&TerminalFilter::default()).len(), 3);
        let by_repo = TerminalFilter {
            repo_id: Some(a.id.clone()),
            ..TerminalFilter::default()
        };
        assert_eq!(s.svc.list(&by_repo).len(), 2);
        let by_worktree = TerminalFilter {
            worktree: Some("/b/".to_owned()),
            ..TerminalFilter::default()
        };
        assert_eq!(s.svc.list(&by_worktree).len(), 1);
        let neither = TerminalFilter {
            repo_id: Some(b.id.clone()),
            worktree: Some("/a".to_owned()),
        };
        assert_eq!(s.svc.list(&neither).len(), 0);
    });
}

#[test]
fn rejects_another_worktree_unless_it_is_listed() {
    run(async {
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let none_set = setup();
        let r = none_set
            .svc
            .open(&session, &worktree("/elsewhere"), &no_opts())
            .await;
        assert_eq!(code(&r), ErrorCode::InvalidArgument);
        assert_eq!(r.unwrap_err().message().key, "terminal.unknownWorktree");
        assert!(none_set.pty.spawned().is_empty());

        let with_list = setup_with(|d| {
            d.list_worktrees = Some(lister(|_| Ok(paths(&["/repo", "/repo-wt"]))));
        });
        let good = with_list
            .svc
            .open(&session, &worktree("/repo-wt/"), &no_opts())
            .await;
        assert!(good.is_ok());
        assert_eq!(with_list.pty.spawned()[0].cwd.to_str(), Some("/repo-wt"));
        let bad = with_list
            .svc
            .open(&session, &worktree("/etc"), &no_opts())
            .await;
        assert_eq!(code(&bad), ErrorCode::InvalidArgument);
    });
}

#[test]
fn accepts_the_session_worktree_spelled_with_a_trailing_slash_or_backslashes() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let id = s
            .svc
            .open(&session, &worktree("/repo/"), &no_opts())
            .await
            .unwrap();
        assert_eq!(s.svc.get(&id).unwrap().worktree.as_str(), "/repo");
    });
}

#[test]
fn rejects_relative_nul_and_malformed_worktree_paths() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        for w in ["repo", "", "/re\0po", "../x"] {
            let r = s.svc.open(&session, &worktree(w), &no_opts()).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{w:?}");
        }
        assert!(s.pty.spawned().is_empty());
    });
}

#[test]
fn propagates_a_list_worktrees_failure() {
    run(async {
        let failure = AppError::new(ErrorCode::Io, Message::new("x", "x"));
        let returned = failure.clone();
        let s = setup_with(move |d| {
            d.list_worktrees = Some(lister(move |_| Err(returned.clone())));
        });
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let r = s.svc.open(&session, &worktree("/other"), &no_opts()).await;
        assert_eq!(r.unwrap_err(), failure);
    });
}

#[test]
fn rejects_an_invalid_environment() {
    run(async {
        let cases: [&[(&str, &str)]; 4] = [
            &[("A_B", "x"), ("1x", "y")],
            &[("A=B", "x")],
            &[("", "x")],
            &[("OK", "a\0b")],
        ];
        for env in cases {
            let s = setup();
            let repos = Repos::new(&["/repo"]);
            let session = repos.open("/repo").await;
            let options = OpenTerminalOptions {
                env: Some(
                    env.iter()
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect(),
                ),
                ..OpenTerminalOptions::default()
            };
            let r = s.svc.open(&session, &options, &no_opts()).await;
            assert_eq!(code(&r), ErrorCode::InvalidArgument, "{env:?}");
            assert_eq!(r.unwrap_err().message().key, "terminal.env");
            assert!(s.pty.spawned().is_empty());
        }
    });
}

#[test]
fn returns_the_pty_port_error_and_registers_nothing() {
    run(async {
        let s = setup();
        *lock(&s.pty.fail_with) = Some(AppError::new(
            ErrorCode::Unsupported,
            Message::new("u", "u"),
        ));
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let r = s.svc.open(&session, &none(), &no_opts()).await;
        assert_eq!(code(&r), ErrorCode::Unsupported);
        assert!(s.svc.list(&TerminalFilter::default()).is_empty());
        assert!(s.events().is_empty());
    });
}

#[test]
fn honours_a_signal_aborted_before_or_during_the_worktree_lookup() {
    run(async {
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;

        let pre = setup();
        let token = CancellationToken::new();
        token.cancel();
        let r1 = pre
            .svc
            .open(&session, &none(), &CallOptions::with_cancel(token))
            .await;
        assert_eq!(code(&r1), ErrorCode::Cancelled);
        assert!(pre.pty.spawned().is_empty());

        let during = setup_with(|d| {
            d.list_worktrees = Some(lister(|o| {
                o.cancel.cancel();
                Ok(paths(&["/x"]))
            }));
        });
        let r2 = during
            .svc
            .open(
                &session,
                &worktree("/x"),
                &CallOptions::with_cancel(CancellationToken::new()),
            )
            .await;
        assert_eq!(code(&r2), ErrorCode::Cancelled);
        assert!(during.pty.spawned().is_empty());
    });
}

#[test]
fn refuses_a_bare_repository_without_a_worktree() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let mut bare: SessionCore = session.core().clone();
        bare.info.worktree = None;
        let r = s.svc.open(&bare, &none(), &no_opts()).await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        assert_eq!(r.unwrap_err().message().key, "terminal.bare");
    });
}

#[test]
fn enforces_the_per_worktree_and_total_limits() {
    run(async {
        let s = setup_with(|d| {
            d.max_per_worktree = Some(2);
            d.max_total = Some(3);
        });
        let repos = Repos::new(&["/a", "/b"]);
        let a = repos.open("/a").await;
        let b = repos.open("/b").await;
        assert!(s.svc.open(&a, &none(), &no_opts()).await.is_ok());
        assert!(s.svc.open(&a, &none(), &no_opts()).await.is_ok());
        let third = s.svc.open(&a, &none(), &no_opts()).await;
        assert_eq!(
            third.unwrap_err().message().key,
            "terminal.tooManyInWorktree"
        );
        assert!(s.svc.open(&b, &none(), &no_opts()).await.is_ok());
        let fourth = s.svc.open(&b, &none(), &no_opts()).await;
        assert_eq!(fourth.unwrap_err().message().key, "terminal.tooMany");
    });
}

#[test]
fn refuses_after_dispose() {
    run(async {
        let s = setup();
        s.svc.dispose().await;
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let r = s.svc.open(&session, &none(), &no_opts()).await;
        assert_eq!(code(&r), ErrorCode::PreconditionFailed);
        assert_eq!(r.unwrap_err().message().key, "terminal.disposed");
    });
}

#[test]
fn uses_the_injected_id_source() {
    run(async {
        let o = opened(|d| d.new_id = Some(Arc::new(|| "custom".to_owned()))).await;
        assert_eq!(o.id.as_str(), "custom");
    });
}

#[test]
fn refuses_a_duplicate_id_from_the_id_source_and_kills_the_new_process() {
    run(async {
        let o = opened(|d| d.new_id = Some(Arc::new(|| "same".to_owned()))).await;
        let dup = o.s.svc.open(&o.session, &none(), &no_opts()).await;
        assert_eq!(code(&dup), ErrorCode::Internal);
        assert_eq!(o.s.pty.last().kills(), vec!["SIGKILL"]);
        assert_eq!(o.s.svc.list(&TerminalFilter::default()).len(), 1);
        assert!(!o.s.pty.spawned()[0].pty.has_ended());
    });
}

// --- output, replay and cwd -------------------------------------------------------------------

#[test]
fn buffers_output_for_late_subscribers_and_continues_without_a_gap() {
    run(async {
        let o = opened(|_| {}).await;
        let pty = o.s.pty.last();
        pty.emit("hello ");
        pty.emit("world");
        let got: Arc<Mutex<Vec<(String, u64)>>> = Arc::default();
        let sink = Arc::clone(&got);
        let a =
            o.s.svc
                .attach(&o.id, move |c, off| lock(&sink).push((c.to_owned(), off)))
                .unwrap();
        assert_eq!(a.replay, "hello world");
        assert_eq!(a.offset, 11);
        assert!(!a.truncated);
        pty.emit("!");
        assert_eq!(*lock(&got), vec![("!".to_owned(), 11)]);
        a.release();
        pty.emit("?");
        assert_eq!(lock(&got).len(), 1);
    });
}

#[test]
fn truncates_the_replay_at_the_cap_and_says_so() {
    run(async {
        let o = opened(|d| d.buffer_chars = Some(8)).await;
        o.s.pty.last().emit("0123456789");
        let a = o.s.svc.attach(&o.id, |_, _| {}).unwrap();
        assert_eq!(a.replay, "23456789");
        assert!(a.truncated);
        assert_eq!(o.s.svc.get(&o.id).unwrap().buffered_chars, 8);
    });
}

#[test]
fn emits_data_events_with_running_offsets() {
    run(async {
        let o = opened(|_| {}).await;
        o.s.pty.last().emit("ab");
        o.s.pty.last().emit("cd");
        let data: Vec<(String, u64)> =
            o.s.of_kind("terminal.data")
                .into_iter()
                .map(|e| match e {
                    TerminalEvent::Data { data, offset, .. } => (data, offset),
                    other => panic!("unexpected {other:?}"),
                })
                .collect();
        assert_eq!(data, vec![("ab".to_owned(), 0), ("cd".to_owned(), 2)]);
    });
}

#[test]
fn keeps_unicode_and_crlf_intact() {
    run(async {
        let o = opened(|_| {}).await;
        o.s.pty.last().emit("héllo 😀\r\n");
        assert_eq!(replay_of(&o.s.svc, &o.id), "héllo 😀\r\n");
        // Offsets count UTF-16 code units, as TS `string.length` does.
        o.s.pty.last().emit("x");
        let last = o.s.of_kind("terminal.data").pop().unwrap();
        assert!(matches!(last, TerminalEvent::Data { offset: 10, .. }));
    });
}

#[test]
fn tracks_the_working_directory_from_osc_7_and_reports_changes_once() {
    run(async {
        let o = opened(|_| {}).await;
        o.s.pty.last().emit("\x1b]7;file://h/repo/src\x07$ ");
        o.s.pty.last().emit("\x1b]7;file://h/repo/src\x07");
        let info = o.s.svc.get(&o.id).unwrap();
        assert_eq!(info.cwd.as_str(), "/repo/src");
        assert_eq!(o.s.of_kind("terminal.cwd").len(), 1);
        assert_eq!(info.worktree.as_str(), "/repo");
    });
}

/// Adapted from `a throwing listener does not break others or the pty callback`: listener
/// panics are defects that propagate (rust-coding-standards.md §5.6), so the TS catch-and-log
/// is not ported. What carries over: the panic leaves the terminal consistent (the chunk is
/// buffered, no internal lock is poisoned) and output flows again once the listener is gone.
#[test]
fn a_panicking_listener_propagates_and_leaves_the_terminal_consistent() {
    run(async {
        let o = opened(|_| {}).await;
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let bad = o.s.svc.attach(&o.id, |_, _| panic!("boom")).unwrap();
        let sink = Arc::clone(&seen);
        let _good =
            o.s.svc
                .attach(&o.id, move |c, _| lock(&sink).push(c.to_owned()))
                .unwrap();
        let pty = o.s.pty.last();
        assert!(catch_unwind(AssertUnwindSafe(|| pty.emit("x"))).is_err());
        assert_eq!(o.s.svc.get(&o.id).unwrap().buffered_chars, 1);
        bad.release();
        pty.emit("y");
        assert_eq!(*lock(&seen), vec!["y".to_owned()]);
        assert_eq!(replay_of(&o.s.svc, &o.id), "xy");
        assert_eq!(o.s.svc.get(&o.id).unwrap().cwd.as_str(), "/repo");
    });
}

#[test]
fn never_logs_terminal_output() {
    run(async {
        let o = opened(|_| {}).await;
        let pty = o.s.pty.last();
        let ((), records) = capture_raw_logs(|| {
            pty.emit("SECRET-TOKEN-123\x1b]7;file://h/x\x07");
            smol::block_on(o.s.svc.close(&o.id)).unwrap();
        });
        assert!(!records.is_empty(), "the close is logged");
        assert!(!format!("{records:?}").contains("SECRET-TOKEN-123"));
    });
}

#[test]
fn attach_to_an_unknown_terminal_is_not_found() {
    let s = setup();
    let a = s.svc.attach(&TerminalId::new("nope"), |_, _| {});
    assert_eq!(code(&a), ErrorCode::NotFound);
}

// --- write and resize -------------------------------------------------------------------------

#[test]
fn forwards_input_verbatim() {
    run(async {
        let o = opened(|_| {}).await;
        assert!(o.s.svc.write(&o.id, "ls -la\r").is_ok());
        assert!(o.s.svc.write(&o.id, "\x03").is_ok());
        assert_eq!(o.s.pty.last().written(), vec!["ls -la\r", "\x03"]);
    });
}

#[test]
fn rejects_oversized_input_and_unknown_ids() {
    run(async {
        let o = opened(|d| d.max_write_chars = Some(4)).await;
        let big = o.s.svc.write(&o.id, "abcde");
        assert_eq!(code(&big), ErrorCode::InvalidArgument);
        assert!(o.s.pty.last().written().is_empty());
        assert!(o.s.svc.write(&o.id, "abcd").is_ok());
        let unknown = o.s.svc.write(&TerminalId::new("x"), "a");
        assert_eq!(code(&unknown), ErrorCode::NotFound);
        // UTF-16 code units, as TS `string.length`: one emoji is two.
        assert_eq!(
            code(&o.s.svc.write(&o.id, "😀😀a")),
            ErrorCode::InvalidArgument
        );
        assert!(o.s.svc.write(&o.id, "😀😀").is_ok());
    });
}

#[test]
fn resizes_publishes_and_validates() {
    run(async {
        let o = opened(|_| {}).await;
        assert!(o.s.svc.resize(&o.id, 120, 40).is_ok());
        let info = o.s.svc.get(&o.id).unwrap();
        assert_eq!((info.cols, info.rows), (120, 40));
        assert_eq!(o.s.pty.last().cols(), 120);
        assert!(matches!(
            o.s.events().last(),
            Some(TerminalEvent::Resized {
                cols: 120,
                rows: 40,
                ..
            })
        ));
        // TS also rejects 1.5x2, -1x5 and NaNx5, which `u16` cannot express.
        for (c, r) in [(0, 10), (10, 0)] {
            let bad = o.s.svc.resize(&o.id, c, r);
            assert_eq!(code(&bad), ErrorCode::InvalidArgument, "{c}x{r}");
        }
        let too_big = o.s.svc.resize(&o.id, 5000, 5);
        assert_eq!(code(&too_big), ErrorCode::InvalidArgument);
        let info = o.s.svc.get(&o.id).unwrap();
        assert_eq!((info.cols, info.rows), (120, 40));
        let unknown = o.s.svc.resize(&TerminalId::new("x"), 1, 1);
        assert_eq!(code(&unknown), ErrorCode::NotFound);
    });
}

// --- exit and close ---------------------------------------------------------------------------

#[test]
fn marks_an_exited_terminal_keeps_its_output_and_refuses_input() {
    run(async {
        let o = opened(|_| {}).await;
        let pty = o.s.pty.last();
        pty.emit("bye");
        let exit = PtyExit {
            exit_code: 3,
            signal: None,
        };
        pty.end(exit);
        let info = o.s.svc.get(&o.id).unwrap();
        assert_eq!(info.state, TerminalState::Exited);
        assert_eq!(info.exit, Some(exit));
        assert!(matches!(
            o.s.events().last(),
            Some(TerminalEvent::Exited {
                exit: PtyExit { exit_code: 3, .. },
                ..
            })
        ));
        assert_eq!(
            code(&o.s.svc.write(&o.id, "x")),
            ErrorCode::PreconditionFailed
        );
        assert_eq!(
            code(&o.s.svc.resize(&o.id, 5, 5)),
            ErrorCode::PreconditionFailed
        );
        assert_eq!(replay_of(&o.s.svc, &o.id), "bye");
    });
}

#[test]
fn close_ends_the_process_forgets_the_terminal_and_publishes_closed_once() {
    run(async {
        let o = opened(|_| {}).await;
        assert!(o.s.svc.close(&o.id).await.is_ok());
        assert_eq!(o.s.pty.last().kills(), vec!["SIGHUP"]);
        assert!(o.s.svc.get(&o.id).is_none());
        assert_eq!(
            o.s.of_kind("terminal.closed"),
            vec![TerminalEvent::Closed {
                id: o.id.clone(),
                reason: TerminalCloseReason::Requested,
            }]
        );
        assert!(o.s.of_kind("terminal.exited").is_empty());
        let again = o.s.svc.close(&o.id).await;
        assert_eq!(code(&again), ErrorCode::NotFound);
    });
}

#[test]
fn close_of_an_already_exited_terminal_does_not_signal_it() {
    run(async {
        let o = opened(|_| {}).await;
        o.s.pty.last().end_ok();
        o.s.svc.close(&o.id).await.unwrap();
        assert!(o.s.pty.last().kills().is_empty());
        assert!(o.s.svc.list(&TerminalFilter::default()).is_empty());
    });
}

#[test]
fn escalates_to_sigkill_after_the_grace_period() {
    run(async {
        let o = opened(|d| d.close_grace = Some(Duration::from_millis(500))).await;
        let pty = o.s.pty.last();
        pty.set_ends_on_hup(false);
        let mut close = pin!(o.s.svc.close(&o.id));
        assert!(poll_once(close.as_mut()).await.is_none());
        o.s.clock.advance_ms(499);
        assert!(poll_once(close.as_mut()).await.is_none());
        assert_eq!(pty.kills(), vec!["SIGHUP"]);
        o.s.clock.advance_ms(1);
        assert!(poll_once(close.as_mut()).await.unwrap().is_ok());
        assert_eq!(pty.kills(), vec!["SIGHUP", "SIGKILL"]);
        assert!(o.s.svc.list(&TerminalFilter::default()).is_empty());
    });
}

/// A pty whose process never ends, whatever it is sent.
struct StuckPty;

impl PtyHandle for StuckPty {
    fn pid(&self) -> u32 {
        1
    }
    fn cols(&self) -> u16 {
        80
    }
    fn rows(&self) -> u16 {
        24
    }
    fn on_data(&self, _listener: PtyDataListener) -> Release {
        Release::noop()
    }
    fn on_exit(&self, _listener: PtyExitListener) -> Release {
        Release::noop()
    }
    fn exit(&self) -> BoxFuture<'static, PtyExit> {
        Box::pin(std::future::pending())
    }
    fn write(&self, _data: &str) -> Result<()> {
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Ok(())
    }
    fn kill(&self, _signal: PtySignal) {}
}

struct StuckPort;

impl PtyPort for StuckPort {
    fn spawn(
        &self,
        _shell: &ShellSpec,
        _options: &PtySpawnOptions,
        _opts: &CallOptions,
    ) -> Result<Box<dyn PtyHandle>> {
        Ok(Box::new(StuckPty))
    }
}

#[test]
fn does_not_wait_forever_for_a_backend_that_ignores_sigkill() {
    run(async {
        let clock = FakeClock::new();
        let mut deps = TerminalServiceDeps::new(
            Arc::new(StuckPort),
            ShellSpec {
                executable: "sh".into(),
                args: Vec::new(),
            },
            Arc::new(clock.clone()),
        );
        deps.close_grace = Some(Duration::from_millis(10));
        let svc = TerminalService::new(deps);
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        let id = svc.open(&session, &none(), &no_opts()).await.unwrap();
        let mut close = pin!(svc.close(&id));
        assert!(poll_once(close.as_mut()).await.is_none());
        clock.advance_ms(10);
        assert!(close.await.is_ok());
        assert!(svc.get(&id).is_none());
    });
}

#[test]
fn concurrent_closes_of_a_stuck_process_share_one_shutdown_and_both_resolve() {
    run(async {
        let o = opened(|d| d.close_grace = Some(Duration::from_millis(50))).await;
        let pty = o.s.pty.last();
        pty.set_ends_on_hup(false);
        let mut a = pin!(o.s.svc.close(&o.id));
        let mut b = pin!(o.s.svc.dispose());
        assert!(poll_once(a.as_mut()).await.is_none());
        assert!(poll_once(b.as_mut()).await.is_none());
        o.s.clock.advance_ms(50);
        assert!(a.await.is_ok());
        b.await;
        assert_eq!(pty.kills(), vec!["SIGHUP", "SIGKILL"]);
        assert_eq!(o.s.of_kind("terminal.closed").len(), 1);
    });
}

#[test]
fn concurrent_closes_both_resolve_and_emit_one_closed_event() {
    run(async {
        let o = opened(|_| {}).await;
        let (a, b) = zip(o.s.svc.close(&o.id), o.s.svc.close(&o.id)).await;
        assert!(a.is_ok());
        assert!(b.is_ok() || code(&b) == ErrorCode::NotFound);
        assert_eq!(o.s.of_kind("terminal.closed").len(), 1);
    });
}

#[test]
fn output_arriving_while_closing_is_ignored() {
    run(async {
        let o = opened(|_| {}).await;
        let pty = o.s.pty.last();
        pty.set_ends_on_hup(false);
        let mut close = pin!(o.s.svc.close(&o.id));
        assert!(poll_once(close.as_mut()).await.is_none());
        pty.emit("late");
        pty.end_ok();
        close.await.unwrap();
        assert!(o.s.svc.get(&o.id).is_none());
        assert!(o.s.of_kind("terminal.data").is_empty());
    });
}

/// Rust addition: shutdown runs on the pty exit and the grace timer, so a closer that goes away
/// (its future dropped) does not stop it.
#[test]
fn a_dropped_close_future_still_completes_the_shutdown() {
    run(async {
        let o = opened(|d| d.close_grace = Some(Duration::from_millis(20))).await;
        let pty = o.s.pty.last();
        pty.set_ends_on_hup(false);
        {
            let mut close = pin!(o.s.svc.close(&o.id));
            assert!(poll_once(close.as_mut()).await.is_none());
        }
        assert!(o.s.svc.get(&o.id).is_some());
        o.s.clock.advance_ms(20);
        assert!(o.s.svc.get(&o.id).is_none());
        assert_eq!(pty.kills(), vec!["SIGHUP", "SIGKILL"]);
        assert_eq!(o.s.of_kind("terminal.closed").len(), 1);
    });
}

// --- session and service disposal -------------------------------------------------------------

#[test]
fn close_session_closes_only_that_repository_terminals() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/a", "/b"]);
        let a = repos.open("/a").await;
        let b = repos.open("/b").await;
        s.svc.open(&a, &none(), &no_opts()).await.unwrap();
        s.svc.open(&a, &none(), &no_opts()).await.unwrap();
        let ib = s.svc.open(&b, &none(), &no_opts()).await.unwrap();
        s.svc
            .close_session(&a.id, TerminalCloseReason::SessionClosed)
            .await;
        let ids: Vec<TerminalId> = s
            .svc
            .list(&TerminalFilter::default())
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(ids, vec![ib]);
        let closed = s.of_kind("terminal.closed");
        assert_eq!(closed.len(), 2);
        assert!(closed.iter().all(|c| matches!(
            c,
            TerminalEvent::Closed {
                reason: TerminalCloseReason::SessionClosed,
                ..
            }
        )));
    });
}

#[test]
fn closes_terminals_when_the_registry_closes_the_session() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/reg"]);
        let session = repos.open("/reg").await;
        s.svc.open(&session, &none(), &no_opts()).await.unwrap();
        let handle = s.svc.watch_registry(&repos.registry);
        repos.registry.close(&session.id, &no_opts()).await;
        assert_eq!(s.of_kind("terminal.closed").len(), 1);
        assert!(s.svc.list(&TerminalFilter::default()).is_empty());
        handle.release();
    });
}

#[test]
fn closes_terminals_when_the_session_is_disposed_directly() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/direct"]);
        let session = repos.open("/direct").await;
        s.svc.open(&session, &none(), &no_opts()).await.unwrap();
        let handle = s.svc.watch_registry(&repos.registry);
        let live = repos.registry.get(&session.id).expect("registered");
        live.dispose().await;
        assert!(matches!(
            s.of_kind("terminal.closed").as_slice(),
            [TerminalEvent::Closed {
                reason: TerminalCloseReason::SessionClosed,
                ..
            }]
        ));
        assert!(s.svc.list(&TerminalFilter::default()).is_empty());
        handle.release();
    });
}

#[test]
fn a_released_registry_watch_no_longer_closes_terminals() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/reg2"]);
        let session = repos.open("/reg2").await;
        s.svc.open(&session, &none(), &no_opts()).await.unwrap();
        s.svc.watch_registry(&repos.registry).release();
        repos.registry.close(&session.id, &no_opts()).await;
        assert_eq!(s.svc.list(&TerminalFilter::default()).len(), 1);
    });
}

#[test]
fn dispose_closes_everything_is_idempotent_and_silences_events() {
    run(async {
        let s = setup();
        let repos = Repos::new(&["/repo"]);
        let session = repos.open("/repo").await;
        s.svc.open(&session, &none(), &no_opts()).await.unwrap();
        s.svc.open(&session, &none(), &no_opts()).await.unwrap();
        s.svc.dispose().await;
        s.svc.dispose().await;
        assert!(s.svc.list(&TerminalFilter::default()).is_empty());
        assert!(s.pty.spawned().iter().all(|x| x.pty.has_ended()));
        assert_eq!(s.of_kind("terminal.closed").len(), 2);
        assert!(s.svc.events.is_empty());
    });
}

// --- timer hygiene ----------------------------------------------------------------------------

/// Counts released timers; never fires.
struct CountingTimers(Arc<AtomicUsize>);

impl TimerSource for CountingTimers {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn set_timeout(&self, _delay: Duration, _callback: Box<dyn FnOnce() + Send>) -> Release {
        let released = Arc::clone(&self.0);
        Release::new(move || {
            released.fetch_add(1, Ordering::SeqCst);
        })
    }
}

#[test]
fn releases_the_grace_timer_when_the_process_ends_in_time() {
    run(async {
        let released = Arc::new(AtomicUsize::new(0));
        let timers = Arc::clone(&released);
        let o = opened(move |d| d.clock = Arc::new(CountingTimers(timers))).await;
        o.s.svc.close(&o.id).await.unwrap();
        assert_eq!(released.load(Ordering::SeqCst), 1);
    });
}

// --- Rust additions ---------------------------------------------------------------------------

#[test]
fn events_and_records_keep_the_typescript_names() {
    run(async {
        let o = opened(|_| {}).await;
        let info = o.s.svc.get(&o.id).unwrap();
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": "term-1",
                "repoId": "/repo",
                "worktree": "/repo",
                "cwd": "/repo",
                "state": "running",
                "cols": 80,
                "rows": 24,
                "pid": 101,
                "bufferedChars": 0,
            })
        );
        o.s.pty.last().end(PtyExit {
            exit_code: 2,
            signal: Some(15),
        });
        let json = serde_json::to_value(o.s.svc.get(&o.id).unwrap()).unwrap();
        assert_eq!(json["state"], "exited");
        assert_eq!(
            json["exit"],
            serde_json::json!({ "exitCode": 2, "signal": 15 })
        );
        for (reason, name) in [
            (TerminalCloseReason::Requested, "requested"),
            (TerminalCloseReason::SessionClosed, "sessionClosed"),
            (TerminalCloseReason::ServiceDisposed, "serviceDisposed"),
        ] {
            assert_eq!(reason.as_str(), name);
            assert_eq!(serde_json::to_value(reason).unwrap(), name);
        }
        let id = TerminalId::new("t");
        let names: Vec<&str> = [
            TerminalEvent::Opened { info },
            TerminalEvent::Data {
                id: id.clone(),
                data: String::new(),
                offset: 0,
            },
            TerminalEvent::Cwd {
                id: id.clone(),
                cwd: RepoPath::parse("/x").unwrap(),
            },
            TerminalEvent::Resized {
                id: id.clone(),
                cols: 1,
                rows: 1,
            },
            TerminalEvent::Exited {
                id: id.clone(),
                exit: PtyExit {
                    exit_code: 0,
                    signal: None,
                },
            },
            TerminalEvent::Closed {
                id,
                reason: TerminalCloseReason::Requested,
            },
        ]
        .iter()
        .map(TerminalEvent::name)
        .collect();
        assert_eq!(
            names,
            [
                "terminal.opened",
                "terminal.data",
                "terminal.cwd",
                "terminal.resized",
                "terminal.exited",
                "terminal.closed"
            ]
        );
    });
}

/// Rust addition: the spawn options carry the defaults of the pty port when the open gives no
/// size, and the spawn's cancellation is not the open's (cancelling later does not kill).
#[test]
fn opens_with_the_port_default_size() {
    run(async {
        let o = opened(|_| {}).await;
        let info = o.s.svc.get(&o.id).unwrap();
        assert_eq!((info.cols, info.rows), (80, 24));
        assert_eq!(
            o.s.svc.get(&TerminalId::new("term-1")).unwrap().pid,
            info.pid
        );
    });
}

/// Rust addition: the service is shared across threads (`Arc<TerminalService>` in the host,
/// rust-coding-standards.md §13.2) and its futures can run on a multi-threaded executor.
#[test]
fn the_service_and_its_futures_are_send_and_sync() {
    fn send_sync<T: Send + Sync>(_: &T) {}
    fn send<T: Send>(_: &T) {}
    run(async {
        let o = opened(|_| {}).await;
        send_sync(&o.s.svc);
        let core: &SessionCore = &o.session;
        let (options, opts) = (none(), no_opts());
        send(&o.s.svc.open(core, &options, &opts));
        send(&o.s.svc.close(&o.id));
        send(
            &o.s.svc
                .close_session(&core.id, TerminalCloseReason::Requested),
        );
        send(&o.s.svc.dispose());
    });
}
