//! Test helpers the view crates share (feature `test-support`, enabled only in
//! `[dev-dependencies]`; this crate's own tests always have them).
//!
//! - [`FakeBridge`]: the port of `apps/desktop/src/test/fakeBridge.ts`, a scripted
//!   [`GitBridge`] that records every call and lets a test emit [`BridgeEvent`]s.
//! - [`snapshot`] and [`oid`]: its small repository `shop` (TS `snapshot`, `oid`).
//! - [`ManualExecutor`]: a single-threaded executor driven by the test, the counterpart of the
//!   TS `settle()` helper (it runs every spawned future until none can make progress).
//!
//! The manual clock of `src/test/manualClock.ts` is `gitaverse_testing::FakeClock`.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, EventBus, Release};

use crate::bridge::{
    BridgeError, BridgeEvent, BridgeListener, BridgeResult, ChangedAreas, CommitDetail,
    CredentialAnswer, CredentialPrompt, DiffTarget, FileDiff, GitBridge, HeadState, LocalBranch,
    OpOutcome, OperationKind, RecentRepository, RemoteBranches, RepoGenerations, RepoOp,
    RepoOperation, RepoSnapshot, StatusSnapshot,
};
use crate::demo::utc_millis;
use crate::store::Spawner;
use crate::types::{
    Author, BranchRef, Churn, Commit, DiffLine, FileChange, FileStatus, Hunk, Lane, LaneKind,
    LineKind, StageState, Stash, WipFile,
};

/// The object id of fixture commit `n`: `n` in hex, padded to 40 digits (TS `oid`).
pub fn oid(n: u64) -> String {
    format!("{n:040x}")
}

/// A small repository `shop` (TS `snapshot()`): `main` (commits 1, 2 and 4) and the
/// remote-only `origin/topic` (commit 3), two working files, one stash.
pub fn snapshot() -> RepoSnapshot {
    let t0 = utc_millis(2026, 9, 1, 0, 0);
    let commit = |n: u64, lane: usize, parents: &[u64], msg: &str| Commit {
        id: oid(n),
        lane,
        parents: parents.iter().map(|p| oid(*p)).collect(),
        msg: msg.to_owned(),
        author: "ana@example.dev".to_owned(),
        col: u32::try_from(n - 1).unwrap_or(0),
        ts: t0 + i64::try_from(n).unwrap_or(0) * 86_400_000,
        tags: if n == 1 {
            vec!["v1.0".to_owned()]
        } else {
            Vec::new()
        },
        ..Commit::default()
    };
    RepoSnapshot {
        folds: Vec::new(),
        repo_id: "r1".to_owned(),
        path: "/home/ana/code/shop".to_owned(),
        name: "shop".to_owned(),
        commits: vec![
            commit(1, 0, &[], "Initial commit"),
            commit(2, 0, &[1], "Add cart"),
            commit(3, 1, &[2], "Topic work"),
            commit(4, 0, &[2], "Fix totals"),
        ],
        lanes: vec![
            Lane {
                name: "main".to_owned(),
                color: "#56B4E9".to_owned(),
                up: Some("origin/main".to_owned()),
                remote: Some(oid(2)),
                ahead: 1,
                kind: Some(LaneKind::Local),
                ref_name: Some("refs/heads/main".to_owned()),
                ..Lane::default()
            },
            Lane {
                name: "origin/topic".to_owned(),
                color: "#2BB589".to_owned(),
                kind: Some(LaneKind::Remote),
                ref_name: Some("refs/remotes/origin/topic".to_owned()),
                ..Lane::default()
            },
        ],
        head: 0,
        head_name: "main".to_owned(),
        head_state: HeadState::Branch,
        wip: vec![
            WipFile {
                p: "src/cart.ts".to_owned(),
                s: FileStatus::Modified,
                st: StageState::Unstaged,
            },
            WipFile {
                p: "README.md".to_owned(),
                s: FileStatus::Modified,
                st: StageState::Staged,
            },
        ],
        stashes: vec![Stash {
            base: oid(2),
            msg: "WIP on main: parked".to_owned(),
            files: Vec::new(),
        }],
        refs: Vec::new(),
        branches: vec![LocalBranch {
            name: "main".to_owned(),
            at: oid(4),
            current: true,
            upstream: Some("origin/main".to_owned()),
            ahead: 1,
            behind: 0,
            lane: Some(0),
        }],
        tags: vec![BranchRef {
            name: "v1.0".to_owned(),
            at: oid(1),
        }],
        remotes: vec![RemoteBranches {
            remote: "origin".to_owned(),
            branches: vec![
                BranchRef {
                    name: "origin/main".to_owned(),
                    at: oid(2),
                },
                BranchRef {
                    name: "origin/topic".to_owned(),
                    at: oid(3),
                },
            ],
        }],
        authors: [(
            "ana@example.dev".to_owned(),
            Author {
                name: "Ana Ruiz".to_owned(),
                color: "#B9A6FF".to_owned(),
                initials: Some("AR".to_owned()),
            },
        )]
        .into(),
        operation: RepoOperation {
            kind: OperationKind::None,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: Vec::new(),
        journal: Vec::new(),
        loaded: 4,
        complete: true,
        generations: None,
    }
}

/// A held call of a [`FakeBridge`]: its future waits until [`Gate::open`].
#[derive(Debug, Clone, Default)]
pub struct Gate(Arc<Mutex<(bool, Option<Waker>)>>);

impl Gate {
    /// Lets the held call answer.
    pub fn open(&self) {
        let waker = {
            let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            g.0 = true;
            g.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Resolves once opened.
    async fn wait(self) {
        std::future::poll_fn(|cx| {
            let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if g.0 {
                Poll::Ready(())
            } else {
                g.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
    }
}

/// Holds `result` behind a gate recorded in `held` when `hold` is set.
fn answer<T: Send + 'static>(hold: bool, held: &mut Vec<Gate>, result: T) -> BoxFuture<'static, T> {
    if !hold {
        return ready(result);
    }
    let gate = Gate::default();
    held.push(gate.clone());
    Box::pin(async move {
        gate.wait().await;
        result
    })
}

/// The calls a [`FakeBridge`] received and the answers it gives (TS `FakeBridge` fields and
/// `vi.fn` call records). Tests edit it through [`FakeBridge::lock`].
#[derive(Debug, Clone)]
pub struct FakeState {
    /// The repository every call answers with (TS `snap`).
    pub snap: RepoSnapshot,
    /// What `recents` returns (TS `recentList`).
    pub recent_list: Vec<RecentRepository>,
    /// What `launch_paths` returns (TS `launch`).
    pub launch: Vec<String>,
    /// What `pick_folder` returns (TS `folder`).
    pub folder: Option<String>,
    /// The next result of `run` (default: success with `snap`) (TS `nextRun`).
    pub next_run: Option<BridgeResult<OpOutcome>>,
    /// The result of every `open` (default: `snap` at the opened path) (TS `openResult`).
    pub open_result: Option<BridgeResult<RepoSnapshot>>,
    /// The next result of `diff` (TS `diff.mockResolvedValueOnce`).
    pub next_diff: Option<BridgeResult<FileDiff>>,
    /// The results of the next `refresh` calls, in order (default: `snap`).
    pub next_refreshes: VecDeque<BridgeResult<RepoSnapshot>>,
    /// While true, `open`, `refresh` and `run` answer (with what they would answer when called)
    /// only once their gate in `held` is opened.
    pub hold: bool,
    /// The gates of the held calls, in call order.
    pub held: Vec<Gate>,
    /// Operations run, in order (TS `ops`).
    pub ops: Vec<RepoOp>,
    /// Calls of `launch_paths`.
    pub launch_paths_calls: usize,
    /// Calls of `pick_folder`.
    pub pick_folder_calls: usize,
    /// Calls of `recents`.
    pub recents_calls: usize,
    /// Paths opened.
    pub opened: Vec<String>,
    /// Sessions closed.
    pub closed: Vec<String>,
    /// `refresh` calls: repository and limit.
    pub refreshes: Vec<(String, Option<usize>)>,
    /// `refresh_status` calls: repository. They answer from `next_refreshes` too (the status
    /// part of the snapshot), and are held like `refresh`.
    pub status_refreshes: Vec<String>,
    /// `details` calls: repository and commit.
    pub details_calls: Vec<(String, String)>,
    /// `churn` calls: repository and commits.
    pub churn_calls: Vec<(String, Vec<String>)>,
    /// `diff` calls: repository, target and path.
    pub diff_calls: Vec<(String, DiffTarget, String)>,
    /// Whether each `diff` call asked for the whole diff (its `full`).
    pub diff_full: Vec<bool>,
    /// Credential answers: request id and answer.
    pub credential_answers: Vec<(String, CredentialAnswer)>,
    /// Folders opened in a terminal.
    pub terminals: Vec<String>,
    /// `check` calls: repository.
    pub checks: Vec<String>,
    /// What every `check` answers: why live updates are degraded.
    pub check_result: Vec<String>,
    /// The "Show merged work" setting: what `show_merged_work` answers and
    /// `set_show_merged_work` sets.
    pub show_merged: bool,
    /// `set_show_merged_work` calls, in order.
    pub show_merged_sets: Vec<bool>,
    /// The cancellation token of every call that reaches the core, by method name (`open`,
    /// `refresh`, `details`, `churn`, `diff`, `run`, ...), in call order.
    pub tokens: Vec<(&'static str, CancellationToken)>,
}

impl FakeState {
    /// The tokens of the calls of `method`, in call order.
    pub fn tokens_of(&self, method: &str) -> Vec<CancellationToken> {
        self.tokens
            .iter()
            .filter(|(m, _)| *m == method)
            .map(|(_, t)| t.clone())
            .collect()
    }

    fn token(&mut self, method: &'static str, opts: &CallOptions) {
        self.tokens.push((method, opts.cancel.clone()));
    }
}

/// A scriptable [`GitBridge`] for tests of real-repository mode (TS `FakeBridge`). Every
/// future it returns is ready at once.
pub struct FakeBridge {
    state: Mutex<FakeState>,
    events: EventBus<BridgeEvent>,
}

impl std::fmt::Debug for FakeBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeBridge").finish_non_exhaustive()
    }
}

fn ready<T: Send + 'static>(value: T) -> BoxFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

impl FakeBridge {
    /// A bridge over [`snapshot`], with `shop` as its one recent repository and as the folder
    /// the picker returns.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeState {
                snap: snapshot(),
                recent_list: vec![RecentRepository {
                    path: "/home/ana/code/shop".to_owned(),
                    name: "shop".to_owned(),
                    last_opened_at: crate::demo::DEMO_NOW - 86_400_000,
                    missing: false,
                    favourite: true,
                }],
                launch: Vec::new(),
                folder: Some("/home/ana/code/shop".to_owned()),
                next_run: None,
                open_result: None,
                next_diff: None,
                next_refreshes: VecDeque::new(),
                hold: false,
                held: Vec::new(),
                ops: Vec::new(),
                launch_paths_calls: 0,
                pick_folder_calls: 0,
                recents_calls: 0,
                opened: Vec::new(),
                closed: Vec::new(),
                refreshes: Vec::new(),
                status_refreshes: Vec::new(),
                details_calls: Vec::new(),
                churn_calls: Vec::new(),
                diff_calls: Vec::new(),
                diff_full: Vec::new(),
                credential_answers: Vec::new(),
                terminals: Vec::new(),
                checks: Vec::new(),
                check_result: Vec::new(),
                show_merged: false,
                show_merged_sets: Vec::new(),
                tokens: Vec::new(),
            }),
            events: EventBus::new(),
        })
    }

    /// The bridge's state: what it answers and the calls it received. Do not hold the guard
    /// while calling the store.
    pub fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The operations run so far (TS `ops`).
    pub fn ops(&self) -> Vec<RepoOp> {
        self.lock().ops.clone()
    }

    /// The repository changed on disk (TS `emitChanged`).
    pub fn emit_changed(&self, repo_id: &str) {
        self.emit_changed_at(repo_id, None);
    }

    /// The repository changed, with the core's counters after the change.
    pub fn emit_changed_at(&self, repo_id: &str, generations: Option<RepoGenerations>) {
        self.emit_changed_in(repo_id, ChangedAreas::ALL, generations);
    }

    /// The repository changed in `areas`, with the core's counters after the change.
    pub fn emit_changed_in(
        &self,
        repo_id: &str,
        areas: ChangedAreas,
        generations: Option<RepoGenerations>,
    ) {
        self.events.emit(&BridgeEvent::Changed {
            repo_id: repo_id.to_owned(),
            generations,
            areas,
        });
    }

    /// The repository's live updates are degraded (the core's `repo.degraded`).
    pub fn emit_degraded(&self, repo_id: &str, reason: &str) {
        self.events.emit(&BridgeEvent::Degraded {
            repo_id: repo_id.to_owned(),
            reason: reason.to_owned(),
        });
    }

    /// Opens the gate of held call `i` (in call order).
    pub fn release(&self, i: usize) {
        let gate = self.lock().held[i].clone();
        gate.open();
    }

    /// git asks for a credential (TS `emitCredential`).
    pub fn emit_credential(&self, prompt: CredentialPrompt) {
        self.events.emit(&BridgeEvent::Credential(prompt));
    }

    /// Progress of the running network operation (TS `emitProgress`).
    pub fn emit_progress(&self, repo_id: &str, label: &str, pct: i32) {
        self.events.emit(&BridgeEvent::Progress {
            repo_id: repo_id.to_owned(),
            label: label.to_owned(),
            pct,
        });
    }

    /// The diff every `diff` call returns unless [`FakeState::next_diff`] is set.
    pub fn default_diff(path: &str) -> FileDiff {
        let line = |kind, old, new, text: &str| DiffLine {
            kind,
            old,
            new,
            text: text.to_owned(),
        };
        FileDiff {
            path: path.to_owned(),
            binary: false,
            note: None,
            truncated: false,
            hunks: vec![Hunk {
                h: "@@ -1,2 +1,2 @@".to_owned(),
                lines: vec![
                    line(
                        LineKind::Context,
                        Some(1),
                        Some(1),
                        "export const total = 0;",
                    ),
                    line(LineKind::Del, Some(2), None, "export const tax = 0.2;"),
                    line(LineKind::Add, None, Some(2), "export const tax = 0.21;"),
                ],
            }],
        }
    }

    /// The details every `details` call returns (TS `details`).
    pub fn default_details(id: &str) -> CommitDetail {
        CommitDetail {
            oid: id.to_owned(),
            body: "Body text".to_owned(),
            files: vec![FileChange {
                p: "src/cart.ts".to_owned(),
                s: FileStatus::Modified,
            }],
            churn: Churn {
                add: 12,
                del: 3,
                files: 1,
            },
            co_authors: vec!["kenji@example.dev".to_owned()],
            authors: [(
                "kenji@example.dev".to_owned(),
                Author {
                    name: "Kenji Mori".to_owned(),
                    color: "#6FD3C1".to_owned(),
                    initials: Some("KM".to_owned()),
                },
            )]
            .into(),
            signed: true,
        }
    }
}

impl GitBridge for FakeBridge {
    fn launch_paths(&self) -> BoxFuture<'static, Vec<String>> {
        let mut s = self.lock();
        s.launch_paths_calls += 1;
        ready(s.launch.clone())
    }

    fn pick_folder(&self) -> BoxFuture<'static, Option<String>> {
        let mut s = self.lock();
        s.pick_folder_calls += 1;
        ready(s.folder.clone())
    }

    fn recents(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<RecentRepository>>> {
        let mut s = self.lock();
        s.token("recents", &opts);
        s.recents_calls += 1;
        ready(Ok(s.recent_list.clone()))
    }

    fn open(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        let mut s = self.lock();
        s.token("open", &opts);
        s.opened.push(path.clone());
        let result = s.open_result.clone().unwrap_or_else(|| {
            Ok(RepoSnapshot {
                path,
                ..s.snap.clone()
            })
        });
        let s = &mut *s;
        answer(s.hold, &mut s.held, result)
    }

    fn close(&self, repo_id: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        let mut s = self.lock();
        s.token("close", &opts);
        s.closed.push(repo_id);
        ready(())
    }

    fn check(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        let mut s = self.lock();
        s.token("check", &opts);
        s.checks.push(repo_id);
        ready(Ok(s.check_result.clone()))
    }

    fn refresh(
        &self,
        repo_id: String,
        limit: Option<usize>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<RepoSnapshot>> {
        let mut s = self.lock();
        s.token("refresh", &opts);
        s.refreshes.push((repo_id, limit));
        let result = s.next_refreshes.pop_front().unwrap_or_else(|| {
            let mut snap = s.snap.clone();
            if let Some(limit) = limit {
                snap.loaded = limit.min(snap.commits.len());
            }
            Ok(snap)
        });
        let s = &mut *s;
        answer(s.hold, &mut s.held, result)
    }

    fn refresh_status(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<StatusSnapshot>> {
        let mut s = self.lock();
        s.token("refresh_status", &opts);
        s.status_refreshes.push(repo_id);
        let result = s
            .next_refreshes
            .pop_front()
            .unwrap_or_else(|| Ok(s.snap.clone()))
            .map(|snap| StatusSnapshot::of(&snap));
        let s = &mut *s;
        answer(s.hold, &mut s.held, result)
    }

    fn details(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CommitDetail>> {
        let detail = Self::default_details(&oid);
        let mut s = self.lock();
        s.token("details", &opts);
        s.details_calls.push((repo_id, oid));
        ready(Ok(detail))
    }

    fn churn(
        &self,
        repo_id: String,
        oids: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Churn>>> {
        let sizes = (0_u64..)
            .zip(&oids)
            .map(|(i, o)| {
                (
                    o.clone(),
                    Churn {
                        add: 10 + i,
                        del: i,
                        files: 1,
                    },
                )
            })
            .collect();
        let mut s = self.lock();
        s.token("churn", &opts);
        s.churn_calls.push((repo_id, oids));
        ready(Ok(sizes))
    }

    fn diff(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        full: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FileDiff>> {
        let mut s = self.lock();
        s.token("diff", &opts);
        let result = s
            .next_diff
            .take()
            .unwrap_or_else(|| Ok(Self::default_diff(&path)));
        s.diff_calls.push((repo_id, target, path));
        s.diff_full.push(full);
        ready(result)
    }

    fn run(
        &self,
        _repo_id: String,
        op: RepoOp,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<OpOutcome>> {
        let mut s = self.lock();
        s.token("run", &opts);
        s.ops.push(op);
        let result = s.next_run.take().unwrap_or_else(|| {
            Ok(OpOutcome {
                message: String::new(),
                warnings: Vec::new(),
                conflicts: false,
                snapshot: s.snap.clone(),
            })
        });
        let s = &mut *s;
        answer(s.hold, &mut s.held, result)
    }

    fn respond_credential(
        &self,
        request_id: String,
        answer: CredentialAnswer,
        opts: CallOptions,
    ) -> BoxFuture<'static, ()> {
        let mut s = self.lock();
        s.token("respond_credential", &opts);
        s.credential_answers.push((request_id, answer));
        ready(())
    }

    fn show_merged_work(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        let mut s = self.lock();
        s.token("showMergedWork", &opts);
        ready(Ok(s.show_merged))
    }

    fn set_show_merged_work(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("setShowMergedWork", &opts);
        s.show_merged = on;
        s.show_merged_sets.push(on);
        ready(Ok(()))
    }

    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>> {
        self.lock().terminals.push(path);
        ready(Ok(()))
    }

    fn subscribe(&self, listener: BridgeListener) -> Release {
        self.events.on(move |event| listener(event))
    }
}

/// A [`BridgeError`] with a code and message, for scripted failures.
pub fn bridge_error(code: &str, message: &str) -> BridgeError {
    BridgeError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

type Queue = Mutex<VecDeque<Arc<Task>>>;

struct Task {
    future: Mutex<Option<BoxFuture<'static, ()>>>,
    queue: Weak<Queue>,
}

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        if let Some(queue) = self.queue.upgrade() {
            queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(Arc::clone(&self));
        }
    }
}

/// A single-threaded executor the test drives (TS: the microtask queue that `settle()`
/// drained). [`spawner`](Self::spawner) is the store's [`Spawner`]; nothing runs until the
/// test calls [`settle`](Self::settle) or [`run`](Self::run).
#[derive(Clone, Default)]
pub struct ManualExecutor {
    queue: Arc<Queue>,
}

impl std::fmt::Debug for ManualExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManualExecutor").finish_non_exhaustive()
    }
}

/// How many polls [`ManualExecutor::settle`] makes at most (a future that keeps waking itself
/// never settles).
pub const SETTLE_LIMIT: usize = 100_000;

impl ManualExecutor {
    /// An executor with nothing queued.
    pub fn new() -> Self {
        Self::default()
    }

    /// A spawner that queues futures on this executor.
    pub fn spawner(&self) -> Spawner {
        let queue = Arc::downgrade(&self.queue);
        Arc::new(move |future| {
            if let Some(queue) = queue.upgrade() {
                let task = Arc::new(Task {
                    future: Mutex::new(Some(future)),
                    queue: Arc::downgrade(&queue),
                });
                queue
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(task);
            }
        })
    }

    /// Polls queued futures until none can make progress (TS `settle()`); returns the number
    /// of polls.
    pub fn settle(&self) -> usize {
        let mut polls = 0;
        while polls < SETTLE_LIMIT {
            let next = self
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front();
            let Some(task) = next else {
                break;
            };
            polls += 1;
            let waker = Waker::from(Arc::clone(&task));
            let mut cx = Context::from_waker(&waker);
            let mut slot = task.future.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(future) = slot.as_mut()
                && future.as_mut().poll(&mut cx).is_ready()
            {
                *slot = None;
            }
        }
        polls
    }

    /// Runs `future` and everything it spawns until nothing can make progress, and returns its
    /// output (TS `await action(); await settle()`); `None` when it did not finish.
    pub fn run<T: Send + 'static>(
        &self,
        future: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        let out = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&out);
        (self.spawner())(Box::pin(async move {
            let value = future.await;
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
        }));
        self.settle();
        out.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// True when a poll is pending.
    pub fn has_pending(&self) -> bool {
        !self
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }
}
