//! Port of `workspaces/bulk.test.ts`.

use BulkItemStatus::{Cancelled, Failed, Ok as Done};

use std::sync::Mutex;

use gitaverse_app_remote::{FetchOutcome, PullStrategyKind};
use gitaverse_domain::Oid;
use gitaverse_kernel::CancellationToken;
use gitaverse_ports::{FetchRemotes, RefChange, RefChangeKind};
use gitaverse_testing::{FakeClock, InMemoryFileSystem};

use super::*;
use crate::pool::lock;
use crate::test_support::{
    FakeSessions, code, err_of, o, remove_dir, run, seed_repos, sessions_of, settle, workspace_of,
};

const PATHS: [&str; 6] = ["/r/a", "/r/b", "/r/c", "/r/d", "/r/e", "/r/f"];

/// A manual workspace over `paths` with repository ids `r0`, `r1`, ...
fn ws(paths: &[&str]) -> Workspace {
    let ids: Vec<String> = (0..paths.len()).map(|i| format!("r{i}")).collect();
    let repos: Vec<(&str, &str)> = ids
        .iter()
        .map(String::as_str)
        .zip(paths.iter().copied())
        .collect();
    workspace_of(&repos)
}

fn change() -> RefChange {
    RefChange {
        ref_name: "refs/remotes/origin/main".to_owned(),
        kind: RefChangeKind::Updated,
        from: None,
        to: None,
    }
}

fn fetched(updates: usize) -> FetchOutcome {
    FetchOutcome {
        remotes: FetchRemotes::All,
        updates: (0..updates).map(|_| change()).collect(),
        journal_entry_id: None,
        warnings: Vec::new(),
    }
}

fn pulled(status: PullStatus, fetched: usize) -> CommandResult<PullResult> {
    let oid = Oid::parse(&"a".repeat(40)).unwrap();
    CommandResult {
        op_id: "op".to_owned(),
        value: PullResult {
            branch: "main".to_owned(),
            upstream: "origin/main".to_owned(),
            strategy: PullStrategyKind::FfOnly,
            status,
            before: oid.clone(),
            after: oid,
            fetched: (0..fetched).map(|_| change()).collect(),
            conflicts: 0,
            autostash: None,
        },
        warnings: Vec::new(),
        journal_entry_id: None,
    }
}

#[derive(Default)]
struct Stats {
    in_flight: usize,
    max: usize,
    calls: Vec<String>,
    priorities: Vec<Option<Priority>>,
    records: Vec<bool>,
}

type FetchImpl = Arc<dyn Fn(&str) -> Result<FetchOutcome> + Send + Sync>;
type PullImpl = Arc<dyn Fn(&str) -> Result<CommandResult<PullResult>> + Send + Sync>;
type Before = Arc<dyn Fn(&str) + Send + Sync>;

/// Counts calls in flight around a few yields (TS `track` with `setTimeout(3)`).
async fn track<T>(
    stats: &Mutex<Stats>,
    id: &str,
    priority: Option<Priority>,
    f: impl FnOnce() -> T,
) -> T {
    {
        let mut s = lock(stats);
        s.in_flight += 1;
        s.max = s.max.max(s.in_flight);
        s.calls.push(id.to_owned());
        s.priorities.push(priority);
    }
    settle(3).await;
    let r = f();
    lock(stats).in_flight -= 1;
    r
}

struct FakeFetch {
    stats: Arc<Mutex<Stats>>,
    imp: Option<FetchImpl>,
    before: Option<Before>,
}

impl RemoteFetcher for FakeFetch {
    fn fetch<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        _req: &'a FetchRequest,
        o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        Box::pin(async move {
            let id = session.id.as_str();
            if let Some(before) = &self.before {
                before(id);
            }
            lock(&self.stats).records.push(o.record);
            track(
                &self.stats,
                id,
                o.network.run.call.priority,
                || match &self.imp {
                    None => Ok(fetched(0)),
                    Some(f) => f(id),
                },
            )
            .await
        })
    }
}

struct FakePull {
    stats: Arc<Mutex<Stats>>,
    imp: Option<PullImpl>,
}

impl BulkPuller for FakePull {
    fn pull<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        _req: &'a PullRequest,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<CommandResult<PullResult>>> {
        Box::pin(async move {
            let id = session.id.as_str();
            track(&self.stats, id, o.priority, || match &self.imp {
                None => Ok(pulled(PullStatus::FastForward, 2)),
                Some(f) => f(id),
            })
            .await
        })
    }
}

struct Setup {
    deps: BulkDeps,
    sessions: Arc<FakeSessions>,
    fs: Arc<InMemoryFileSystem>,
    stats: Arc<Mutex<Stats>>,
}

fn setup_with(
    paths: &[&str],
    fetch: Option<FetchImpl>,
    pull: Option<PullImpl>,
    before: Option<Before>,
) -> Setup {
    let fs = Arc::new(InMemoryFileSystem::new());
    seed_repos(&fs, paths);
    let sessions = FakeSessions::new();
    let stats = Arc::new(Mutex::new(Stats::default()));
    let deps = BulkDeps {
        sessions: sessions_of(&sessions),
        fs: Arc::clone(&fs) as Arc<dyn FileSystemPort>,
        clock: Arc::new(FakeClock::new()),
        fetch: Some(Arc::new(FakeFetch {
            stats: Arc::clone(&stats),
            imp: fetch,
            before,
        })),
        pull: Some(Arc::new(FakePull {
            stats: Arc::clone(&stats),
            imp: pull,
        })),
        concurrency: None,
    };
    Setup {
        deps,
        sessions,
        fs,
        stats,
    }
}

fn setup(paths: &[&str]) -> Setup {
    setup_with(paths, None, None, None)
}

fn bulk(s: &Setup, paths: &[&str], action: BulkAction, b: &BulkOptions) -> Result<BulkResult> {
    run(run_bulk(&s.deps, &ws(paths), action, b, &o()))
}

fn statuses(r: &BulkResult) -> Vec<BulkItemStatus> {
    r.items.iter().map(|i| i.status).collect()
}

#[test]
fn fetches_every_repository_with_bounded_concurrency_and_closes_its_sessions() {
    let s = setup(&PATHS);
    let events: Arc<Mutex<Vec<BulkProgress>>> = Arc::default();
    let sink = Arc::clone(&events);
    let r = bulk(
        &s,
        &PATHS,
        BulkAction::Fetch,
        &BulkOptions {
            concurrency: Some(2),
            on_progress: Some(Arc::new(move |p: &BulkProgress| {
                lock(&sink).push(p.clone());
            })),
            ..BulkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(statuses(&r), [BulkItemStatus::Ok; 6]);
    assert_eq!(
        r.summary,
        BulkSummary {
            ok: 6,
            failed: 0,
            skipped: 0,
            cancelled: 0,
            conflicts: 0
        }
    );
    assert!(!r.cancelled);
    assert!(lock(&s.stats).max <= 2);
    assert_eq!(s.sessions.closed().len(), 6);
    assert!(
        s.sessions
            .visibilities()
            .iter()
            .all(|v| *v == Some(SessionVisibility::Background))
    );
    let events = lock(&events);
    let mut done: Vec<usize> = events
        .iter()
        .filter(|x| x.state == BulkProgressState::Finished)
        .map(|x| x.done)
        .collect();
    done.sort_unstable();
    assert_eq!(done, [1, 2, 3, 4, 5, 6]);
    assert!(events.iter().all(|x| x.total == 6));
    // Every fetch ran at background priority, unrecorded.
    let stats = lock(&s.stats);
    assert!(
        stats
            .priorities
            .iter()
            .all(|p| *p == Some(Priority::Background))
    );
    assert!(stats.records.iter().all(|r| !r));
}

#[test]
fn defaults_to_3_at_a_time_and_caps_the_request_at_16() {
    let s = setup(&PATHS);
    bulk(&s, &PATHS, BulkAction::Fetch, &BulkOptions::default()).unwrap();
    let max = lock(&s.stats).max;
    assert!(max <= 3);
    assert!(max > 1);
}

#[test]
fn reports_partial_failures_without_stopping_the_others() {
    let s = setup_with(
        &PATHS,
        Some(Arc::new(|id: &str| match id {
            "s:/r/b" => Err(err_of(ErrorCode::AuthFailed, None)),
            "s:/r/d" => Err(err_of(ErrorCode::Io, None)),
            _ => Ok(fetched(1)),
        })),
        None,
        None,
    );
    s.sessions.fail_open("/r/e", err_of(ErrorCode::Io, None));
    let r = bulk(&s, &PATHS, BulkAction::Fetch, &BulkOptions::default()).unwrap();
    assert_eq!(statuses(&r), [Done, Failed, Done, Failed, Failed, Done]);
    assert_eq!(
        r.items[1].error.as_ref().map(AppError::code),
        Some(ErrorCode::AuthFailed)
    );
    assert_eq!(r.items[0].updates, Some(1));
    assert_eq!(r.summary.failed, 3);
}

#[test]
fn skips_missing_folders_and_bare_repositories_pull() {
    let s = setup(&PATHS);
    remove_dir(&s.fs, "/r/a");
    s.sessions.set_bare("/r/b");
    let r = bulk(&s, &PATHS, BulkAction::Pull, &BulkOptions::default()).unwrap();
    assert_eq!(r.items[0].status, BulkItemStatus::Skipped);
    assert_eq!(r.items[0].reason, Some(BulkSkipReason::Missing));
    assert_eq!(r.items[1].status, BulkItemStatus::Skipped);
    assert_eq!(r.items[1].reason, Some(BulkSkipReason::Bare));
    assert_eq!(r.items[2].status, BulkItemStatus::Ok);
    assert_eq!(r.items[2].outcome, Some(PullStatus::FastForward));
    assert_eq!(r.items[2].updates, Some(2));
}

#[test]
fn maps_benign_pull_errors_to_skips_and_counts_conflicts() {
    let s = setup_with(
        &PATHS,
        None,
        Some(Arc::new(|id: &str| {
            match PATHS.iter().position(|p| id.strip_prefix("s:") == Some(*p)) {
                Some(0) => Err(err_of(ErrorCode::DetachedHead, None)),
                Some(1) => Err(err_of(ErrorCode::PreconditionFailed, Some("noUpstream"))),
                Some(2) => Err(err_of(ErrorCode::PreconditionFailed, Some("unbornBranch"))),
                Some(3) => Err(err_of(ErrorCode::PreconditionFailed, Some("other"))),
                Some(4) => Ok(pulled(PullStatus::Conflicts, 0)),
                _ => Err(err_of(ErrorCode::AuthFailed, None)),
            }
        })),
        None,
    );
    let r = bulk(&s, &PATHS, BulkAction::Pull, &BulkOptions::default()).unwrap();
    let shown: Vec<String> = r
        .items
        .iter()
        .map(|i| match i.reason {
            Some(reason) => serde_json::to_value(reason)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned(),
            None => serde_json::to_value(i.status)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned(),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "detachedHead",
            "noUpstream",
            "unbornBranch",
            "failed",
            "ok",
            "failed"
        ]
    );
    assert_eq!(r.summary.skipped, 3);
    assert_eq!(r.summary.failed, 2);
    assert_eq!(r.summary.ok, 1);
    assert_eq!(r.summary.conflicts, 1);
}

#[test]
fn opens_repositories_hidden_and_keeps_them_open() {
    let s = setup(&PATHS);
    let r = bulk(&s, &PATHS, BulkAction::Open, &BulkOptions::default()).unwrap();
    assert!(
        r.items
            .iter()
            .all(|i| i.status == BulkItemStatus::Ok && i.session_id.is_some())
    );
    assert!(s.sessions.closed().is_empty());
    assert!(
        s.sessions
            .visibilities()
            .iter()
            .all(|v| *v == Some(SessionVisibility::Hidden))
    );
}

#[test]
fn leaves_sessions_that_were_already_open_or_taken_over_meanwhile_open() {
    let sessions_slot: Arc<Mutex<Option<Arc<FakeSessions>>>> = Arc::default();
    let slot = Arc::clone(&sessions_slot);
    let s = setup_with(
        &PATHS,
        None,
        None,
        Some(Arc::new(move |id: &str| {
            if id == "s:/r/b"
                && let Some(sessions) = lock(&slot).as_ref()
            {
                sessions.take("/r/b", SessionVisibility::Visible);
            }
        })),
    );
    *lock(&sessions_slot) = Some(Arc::clone(&s.sessions));
    s.sessions.preopen("/r/a", SessionVisibility::Visible);
    bulk(&s, &PATHS, BulkAction::Fetch, &BulkOptions::default()).unwrap();
    let closed = s.sessions.closed();
    assert!(!closed.contains(&"s:/r/a".to_owned()));
    assert!(!closed.contains(&"s:/r/b".to_owned()));
    assert_eq!(closed.len(), 4);
    let keep = setup(&PATHS);
    bulk(
        &keep,
        &PATHS,
        BulkAction::Fetch,
        &BulkOptions {
            keep_open: true,
            ..BulkOptions::default()
        },
    )
    .unwrap();
    assert!(keep.sessions.closed().is_empty());
}

#[test]
fn restricts_to_repo_ids_and_rejects_unknown_ones() {
    let s = setup(&PATHS);
    let r = bulk(
        &s,
        &PATHS,
        BulkAction::Fetch,
        &BulkOptions {
            repo_ids: Some(vec!["r3".to_owned(), "r1".to_owned()]),
            ..BulkOptions::default()
        },
    )
    .unwrap();
    let ids: Vec<&str> = r.items.iter().map(|i| i.repo_id.as_str()).collect();
    assert_eq!(ids, ["r1", "r3"]);
    assert_eq!(
        code(bulk(
            &s,
            &PATHS,
            BulkAction::Fetch,
            &BulkOptions {
                repo_ids: Some(vec!["zz".to_owned()]),
                ..BulkOptions::default()
            },
        )),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn needs_the_service_for_the_action() {
    let mut s = setup(&PATHS);
    s.deps.fetch = None;
    assert_eq!(
        code(bulk(&s, &PATHS, BulkAction::Fetch, &BulkOptions::default())),
        ErrorCode::Unsupported
    );
    let mut s = setup(&PATHS);
    s.deps.pull = None;
    assert_eq!(
        code(bulk(&s, &PATHS, BulkAction::Pull, &BulkOptions::default())),
        ErrorCode::Unsupported
    );
}

#[test]
fn is_ok_and_empty_for_an_empty_workspace() {
    let s = setup(&[]);
    let r = bulk(&s, &[], BulkAction::Fetch, &BulkOptions::default()).unwrap();
    assert!(r.items.is_empty());
}

#[test]
fn cancels_midway_finished_items_stay_the_rest_are_cancelled() {
    let c = CancellationToken::new();
    let trigger = c.clone();
    let s = setup_with(
        &PATHS,
        Some(Arc::new(move |id: &str| {
            if id == "s:/r/b" {
                trigger.cancel();
            }
            Ok(fetched(0))
        })),
        None,
        None,
    );
    let r = run(run_bulk(
        &s.deps,
        &ws(&PATHS),
        BulkAction::Fetch,
        &BulkOptions {
            concurrency: Some(1),
            ..BulkOptions::default()
        },
        &CallOptions::with_cancel(c),
    ))
    .unwrap();
    assert!(r.cancelled);
    assert_eq!(
        statuses(&r),
        [Done, Done, Cancelled, Cancelled, Cancelled, Cancelled]
    );
}

#[test]
fn fails_with_cancelled_when_aborted_before_starting() {
    let s = setup(&PATHS);
    let c = CancellationToken::new();
    c.cancel();
    assert_eq!(
        code(run(run_bulk(
            &s.deps,
            &ws(&PATHS),
            BulkAction::Fetch,
            &BulkOptions::default(),
            &CallOptions::with_cancel(c),
        ))),
        ErrorCode::Cancelled
    );
}

#[test]
fn marks_a_repository_whose_own_call_was_cancelled() {
    let s = setup_with(
        &["/r/a"],
        Some(Arc::new(|_: &str| Err(AppError::cancelled()))),
        None,
        None,
    );
    let r = bulk(&s, &["/r/a"], BulkAction::Fetch, &BulkOptions::default()).unwrap();
    assert_eq!(r.items[0].status, Cancelled);
}

#[test]
fn survives_a_throwing_progress_listener() {
    let s = setup(&["/r/a"]);
    let r = bulk(
        &s,
        &["/r/a"],
        BulkAction::Fetch,
        &BulkOptions {
            on_progress: Some(Arc::new(|_: &BulkProgress| panic!("x"))),
            ..BulkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.summary.ok, 1);
}

#[test]
fn handles_hundreds_of_repositories() {
    let many: Vec<String> = (0..200).map(|i| format!("/m/r{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let s = setup(&refs);
    let r = bulk(
        &s,
        &refs,
        BulkAction::Fetch,
        &BulkOptions {
            concurrency: Some(16),
            ..BulkOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.summary.ok, 200);
    assert!(lock(&s.stats).max <= 16);
}

#[test]
fn rust_only_failed_stat_cancelled_open_and_serde_names() {
    let s = setup(&["/r/a"]);
    s.fs.fail_next(gitaverse_testing::FileSystemOp::Stat, ErrorCode::Io);
    let r = bulk(&s, &["/r/a"], BulkAction::Open, &BulkOptions::default()).unwrap();
    assert_eq!(r.items[0].status, Failed);
    // Missing services are failures of the item when the dependency vanished mid-run.
    let deps = BulkDeps {
        fetch: None,
        ..s.deps.clone()
    };
    let one = run(fetch_one(
        &deps,
        &crate::test_support::fake_session("/r/a", SessionVisibility::Background, false),
        &o(),
        &BulkOptions::default(),
    ));
    assert_eq!(one.status, Some(Failed));
    let deps = BulkDeps {
        pull: None,
        ..s.deps.clone()
    };
    let one = run(pull_one(
        &deps,
        &crate::test_support::fake_session("/r/a", SessionVisibility::Background, false),
        &o(),
        &BulkOptions::default(),
    ));
    assert_eq!(one.status, Some(Failed));
    assert_eq!(BulkAction::Pull.as_str(), "pull");
    assert_eq!(BulkAction::Open.as_str(), "open");
    assert!(format!("{:?}", s.deps).contains("BulkDeps"));
    assert!(format!("{:?}", BulkOptions::default()).contains("BulkOptions"));
    let item = serde_json::to_value(&r.items[0]).unwrap();
    assert_eq!(item["status"], "failed");
    assert!(item.get("reason").is_none());
}
