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

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, EventBus, Release, Secret};

use crate::analysis::{
    Analysis, AnalysisError, AnalysisPlan, AnalysisSettingChange, AnalysisSettings, AnalysisTarget,
    Backend, CliLogin, CliStatus, ConsentAsk, ConsentReason, Cuts, Effort, Enabled, ExcludeReason,
    ExcludedFile, KeyBackend, KeySource, KeyStatus, Mark, Phase, PlannedFile,
};

use crate::architecture::{
    ArchAges, ArchBaseline, ArchBaselines, ArchCachedFlows, ArchDiscovery, ArchDocument,
    ArchExportPlan, ArchExportRequest, ArchFlows, ArchFlowsPlan, ArchModel, ArchPhase,
    ArchRemovals, ArchRootSummary, ElementId, Excerpt, FlowWindow,
};
use crate::bridge::{
    BridgeError, BridgeEvent, BridgeListener, BridgeResult, ChangedAreas, CommitDetail,
    CredentialAnswer, CredentialPrompt, DiffTarget, FileDiff, FilePickRequest, GitBridge,
    HeadState, LocalBranch, OpOutcome, OperationKind, RecentRepository, RemoteBranches,
    RepoGenerations, RepoOp, RepoOperation, RepoSnapshot, StatusSnapshot,
};
use crate::demo::utc_millis;
use crate::folder_repos::{FolderRepo, FolderRepoSummaries, FolderRepoSummary, FolderScan};
use crate::init::{FolderSummary, InitDone, InitError, InitRequest, InitTemplates};
use crate::profile::{
    GitIdentity, ProfileEdit, ProfileSaveError, ProfileView, RepoIdentityOverride, SshKeyChoice,
    SshKeyFileCheck, SshKeyFileKind, SshKeyFiles, initials_of,
};
use crate::state::FileArea;
use crate::store::Spawner;
use crate::types::{
    Author, BranchRef, Churn, Commit, DiffLine, FileChange, FileStat, FileStatus, Hunk, Lane,
    LaneKind, LineKind, StageState, Stash, WipFile,
};
use crate::worktrees::{Worktree, WorktreeLoss};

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
        seq: u32::try_from(n - 1).unwrap_or(0),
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a switch of its own that a test turns"
)]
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
    /// The repository of each operation run, in order.
    pub op_repos: Vec<String>,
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
    /// The commits whose size can't be read: `churn` leaves them out.
    pub churn_fails: Vec<String>,
    /// While true, `churn` answers only once its gate in `churn_held` is opened.
    pub hold_churn: bool,
    /// The gates of the held sizes, in call order.
    pub churn_held: Vec<Gate>,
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
    /// What `wip_stats` answers for the staged files.
    pub staged_stats: Vec<FileStat>,
    /// What `wip_stats` answers for the unstaged files.
    pub unstaged_stats: Vec<FileStat>,
    /// `wip_stats` calls: repository and side, in order.
    pub wip_stats_calls: Vec<(String, FileArea)>,
    /// What `diff_layers` answers.
    pub diff_layers: Vec<(String, Vec<String>)>,
    /// `diff_layers` calls, by repository.
    pub diff_layers_calls: Vec<String>,
    /// The "Tests under code" setting: what `tests_nested` answers and `set_tests_nested` sets.
    pub tests_nested: bool,
    /// `set_tests_nested` calls, in order.
    pub tests_nested_sets: Vec<bool>,
    /// The cancellation token of every call that reaches the core, by method name (`open`,
    /// `refresh`, `details`, `churn`, `diff`, `run`, ...), in call order.
    pub tokens: Vec<(&'static str, CancellationToken)>,
    /// "Analyse with Claude": its answers and calls.
    pub analysis: FakeAnalysis,
    /// What `file_versions` answers (default: `Unsupported`, as the trait's default).
    pub versions: Option<crate::bridge::FileVersions>,
    /// `file_versions` calls: repository, target and path.
    pub versions_calls: Vec<(String, DiffTarget, String)>,
    /// The active profile: its answers and calls.
    pub profile: FakeProfile,
    /// Folders without git and `init.create`: answers and calls.
    pub init: FakeInit,
    /// The repositories below a folder (F-195): answers and calls.
    pub folder_repos: FakeFolderRepos,
    /// What `load_session` answers (Rust addition, F-020).
    pub session: Option<crate::session::SessionState>,
    /// When set, `load_session` fails with it.
    pub session_load_error: Option<BridgeError>,
    /// The sessions saved, with the `previous` each save was given.
    pub session_saves: Vec<(
        crate::session::SessionState,
        Option<crate::session::SessionState>,
    )>,
    /// What `open` answers per path, checked before `open_result`.
    pub open_by_path: BTreeMap<String, BridgeResult<RepoSnapshot>>,
    /// What `whats_new_seen` answers (Rust addition, F-148; default `Ok(None)`).
    pub whats_new_seen: BridgeResult<Option<crate::whats_new::SeenNotes>>,
    /// The records written by `record_whats_new` (each also becomes `whats_new_seen`).
    pub whats_new_records: Vec<crate::whats_new::SeenNotes>,
    /// The worktrees of the repositories (F-066): answers and calls.
    pub worktrees: FakeWorktrees,
    /// Architecture (F-197, F-198): its answers and calls.
    pub architecture: FakeArchitecture,
}

/// The Architecture half of a [`FakeBridge`]: what its methods answer and the calls they
/// received.
#[derive(Debug, Clone)]
pub struct FakeArchitecture {
    /// What `architecture_discover` answers, by root (default: [`fake_discovery`]).
    pub discoveries: BTreeMap<String, BridgeResult<ArchDiscovery>>,
    /// `architecture_discover` calls: root and repository id.
    pub discover_calls: Vec<(String, Option<String>)>,
    /// Whether each `architecture_discover` call asked to read every file again, in call order.
    pub discover_fresh: Vec<bool>,
    /// While true, `architecture_discover` answers only once its gate in `discover_held` is
    /// opened ([`FakeBridge::release_discovery`]).
    pub hold_discoveries: bool,
    /// The gates of the held discoveries, in call order.
    pub discover_held: Vec<Gate>,
    /// What `architecture_save` answers (default: success).
    pub save_result: BridgeResult<()>,
    /// `architecture_save` calls: root and document.
    pub saves: Vec<(String, ArchDocument)>,
    /// What `architecture_export_preview` answers (default: [`fake_export_plan`]).
    pub preview_result: BridgeResult<ArchExportPlan>,
    /// `architecture_export_preview` calls: root and request.
    pub previews: Vec<(String, ArchExportRequest)>,
    /// The models `architecture_export_preview` was asked to export, in call order.
    pub preview_models: Vec<Arc<ArchModel>>,
    /// While true, `architecture_export_preview` answers only once its gate in
    /// `preview_held` is opened ([`FakeBridge::release_preview`]).
    pub hold_previews: bool,
    /// The gates of the held previews, in call order.
    pub preview_held: Vec<Gate>,
    /// What `architecture_export_write` answers (default: the paths of the plan).
    pub write_result: BridgeResult<Vec<String>>,
    /// `architecture_export_write` calls: root and request.
    pub writes: Vec<(String, ArchExportRequest)>,
    /// What `architecture_excerpt` answers (default: two lines of the cited file).
    pub excerpt_result: BridgeResult<Excerpt>,
    /// `architecture_excerpt` calls: root, path, first line and lines.
    pub excerpts: Vec<(String, String, u32, u32)>,
    /// What `architecture_at` answers, by repository and revision (default: `Unsupported`).
    pub at: BTreeMap<(String, String), BridgeResult<ArchBaseline>>,
    /// `architecture_at` calls: repository and revision.
    pub at_calls: Vec<(String, String)>,
    /// While true, `architecture_at` answers only once its gate in `at_held` is opened
    /// ([`FakeBridge::release_architecture_at`]).
    pub hold_at: bool,
    /// The gates of the held `architecture_at` calls, in call order.
    pub at_held: Vec<Gate>,
    /// What `architecture_baselines` answers, by repository (default: `Unsupported`).
    pub baselines: BTreeMap<String, BridgeResult<ArchBaselines>>,
    /// `architecture_baselines` calls: repository.
    pub baselines_calls: Vec<String>,
    /// What `architecture_ages` answers, by repository (default: `Unsupported`).
    pub ages: BTreeMap<String, BridgeResult<ArchAges>>,
    /// `architecture_ages` calls: repository.
    pub ages_calls: Vec<String>,
    /// What `architecture_removals` answers, by repository and baseline (default:
    /// `Unsupported`).
    pub removals: BTreeMap<(String, String), BridgeResult<ArchRemovals>>,
    /// `architecture_removals` calls: repository, baseline and the ids asked about.
    pub removals_calls: Vec<(String, String, Vec<ElementId>)>,
    /// What `architecture_summaries` answers per root (a root without an entry is left out of
    /// the answer).
    pub summaries: BTreeMap<String, ArchRootSummary>,
    /// When set, every `architecture_summaries` call fails with it.
    pub summaries_error: Option<BridgeError>,
    /// `architecture_summaries` calls: the roots of each call.
    pub summaries_calls: Vec<Vec<String>>,
    /// What `architecture_excerpt_at` answers (default: two lines of the cited file).
    pub excerpt_at_result: BridgeResult<Excerpt>,
    /// `architecture_excerpt_at` calls: repository, revision, path, first line and lines.
    pub excerpts_at: Vec<(String, String, String, u32, u32)>,
    /// Flows with Claude (F-200): answers and calls.
    pub flows: FakeFlows,
}

/// The flows half of a [`FakeBridge`]'s Architecture: what its four methods answer and the
/// calls they received. Nothing is ever sent anywhere.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of a test fake"
)]
pub struct FakeFlows {
    /// Every flows call, by method name (`prepare`, `preview`, `run`, `cached`), in order.
    pub calls: Vec<&'static str>,
    /// `architecture_flows_prepare` calls: repository path and the user's exclusions.
    pub prepares: Vec<(String, Vec<String>)>,
    /// `architecture_flows_preview` calls: plan id.
    pub previews: Vec<String>,
    /// `architecture_flows_run` calls: plan id and whether consent was accepted.
    pub runs: Vec<(String, bool)>,
    /// `architecture_flows_cached` calls: repository path.
    pub cached_calls: Vec<String>,
    /// The next `prepare` answer (default: [`fake_flows_plan`], consent asked unless
    /// `cached_answer`).
    pub next_prepare: Option<Result<ArchFlowsPlan, AnalysisError>>,
    /// The next `run` answer (default: [`fake_flows`]).
    pub next_run: Option<Result<ArchFlows, AnalysisError>>,
    /// What `architecture_flows_cached` answers (default: nothing found).
    pub cached: Option<ArchCachedFlows>,
    /// While true, `run` answers only once its gate in `held` is opened
    /// ([`FakeBridge::release_flows_run`]).
    pub hold_run: bool,
    /// The gates of held runs.
    pub held: Vec<Gate>,
    /// While true, `prepare` answers only once its gate in `prepare_held` is opened
    /// ([`FakeBridge::release_flows_prepare`]).
    pub hold_prepare: bool,
    /// The gates of held prepares.
    pub prepare_held: Vec<Gate>,
    /// Consent was given once: as the core, later plans still ask, with
    /// [`ConsentReason::EveryRequest`] (flows ask before every request, ADR-0009).
    pub consented: bool,
    /// Plans always ask for consent.
    pub always_ask: bool,
    /// Plans are answered from the cache (the core's `cached`): they send nothing and need no
    /// consent.
    pub cached_answer: bool,
}

/// The flows plan a [`FakeBridge`] prepares: the windows of two source files of the demo
/// model, the `.env.example` file never sent, with the API key backend.
pub fn fake_flows_plan(consent: ConsentAsk) -> ArchFlowsPlan {
    let window = |id: &str, path: &str, start: u32, lines: u32| FlowWindow {
        id: id.into(),
        path: path.into(),
        start,
        lines,
        whole_file: false,
    };
    ArchFlowsPlan {
        plan_id: "f1a2b3".into(),
        included: vec![
            PlannedFile {
                path: "services/api/src/routes/orders.ts".into(),
                bytes: 900,
                est_tokens: 260,
                layer: "Other".into(),
            },
            PlannedFile {
                path: "services/worker/src/index.ts".into(),
                bytes: 300,
                est_tokens: 90,
                layer: "Other".into(),
            },
        ],
        excluded: vec![ExcludedFile {
            path: ".env.example".into(),
            reason: ExcludeReason::SecretPath,
            rule: Some("secret-path".into()),
            line: None,
            overridable: false,
        }],
        windows: vec![
            window("W1", "services/api/src/routes/orders.ts", 5, 4),
            window("W2", "services/api/src/routes/orders.ts", 10, 8),
            window("W3", "services/worker/src/index.ts", 5, 1),
        ],
        bytes: 6_400,
        est_input_tokens: 1_900,
        est_output_tokens: (2_000, 12_000),
        est_cost_usd: Some((0.052, 0.27)),
        model: "claude-opus-5-5".into(),
        effort: Effort::Medium,
        max_tokens: 12_000,
        backend: Backend::ApiKey,
        budget_usd: None,
        consent,
        enabled: Enabled::On,
    }
}

/// The flows a [`FakeBridge`] answers: the demo's two flows over the demo model
/// ([`demo_flows`](crate::architecture::demo_flows)), with the API key backend.
pub fn fake_flows() -> ArchFlows {
    ArchFlows {
        backend: Backend::ApiKey,
        cost_reported: false,
        result_key: "fake-flows".into(),
        ..crate::architecture::demo_flows()
    }
}

/// What a [`FakeBridge`] discovers in a folder without a scripted answer: the demo model,
/// with nothing saved.
pub fn fake_discovery() -> ArchDiscovery {
    ArchDiscovery {
        model: Arc::new(crate::architecture::demo_model()),
        saved: crate::architecture::SavedFile::Missing,
        saved_document: None,
    }
}

/// The plan a [`FakeBridge`] previews: `docs/architecture.md` as a new file of 214 lines and
/// one link line added to `README.md`.
pub fn fake_export_plan() -> ArchExportPlan {
    use crate::architecture::{ExportChange, ExportChoice, ExportFile};
    ArchExportPlan {
        files: vec![
            ExportFile {
                path: "docs/architecture.md".to_owned(),
                exists: false,
                change: ExportChange::NewFile,
                lines: 214,
                region_lines: 214,
            },
            ExportFile {
                path: "README.md".to_owned(),
                exists: true,
                change: ExportChange::LinkAdded,
                lines: 341,
                region_lines: 1,
            },
        ],
        preview: Arc::from("## Architecture\n"),
        recommended: ExportChoice::Docs,
        readme_lines: Some(340),
    }
}

impl Default for FakeArchitecture {
    fn default() -> Self {
        Self {
            discoveries: BTreeMap::new(),
            discover_calls: Vec::new(),
            discover_fresh: Vec::new(),
            hold_discoveries: false,
            discover_held: Vec::new(),
            save_result: Ok(()),
            saves: Vec::new(),
            preview_result: Ok(fake_export_plan()),
            previews: Vec::new(),
            preview_models: Vec::new(),
            hold_previews: false,
            preview_held: Vec::new(),
            write_result: Ok(vec![
                "docs/architecture.md".to_owned(),
                "README.md".to_owned(),
            ]),
            writes: Vec::new(),
            excerpt_result: Ok(Excerpt {
                path: "docker-compose.yml".to_owned(),
                first_line: 13,
                lines: vec![
                    "  worker:".to_owned(),
                    "    build: ./services/worker".to_owned(),
                ],
                cited_start: 13,
                cited_lines: 2,
                masked: false,
            }),
            excerpts: Vec::new(),
            at: BTreeMap::new(),
            at_calls: Vec::new(),
            hold_at: false,
            at_held: Vec::new(),
            baselines: BTreeMap::new(),
            baselines_calls: Vec::new(),
            ages: BTreeMap::new(),
            ages_calls: Vec::new(),
            removals: BTreeMap::new(),
            removals_calls: Vec::new(),
            summaries: BTreeMap::new(),
            summaries_error: None,
            summaries_calls: Vec::new(),
            excerpt_at_result: Ok(Excerpt {
                path: "services/mailer/index.ts".to_owned(),
                first_line: 1,
                lines: vec!["import mailgun from 'mailgun.js';".to_owned()],
                cited_start: 1,
                cited_lines: 1,
                masked: false,
            }),
            excerpts_at: Vec::new(),
            flows: FakeFlows::default(),
        }
    }
}

/// The error a [`FakeBridge`] answers for an Architecture method without a scripted answer.
fn fake_arch_unsupported() -> BridgeError {
    BridgeError {
        code: "Unsupported".to_owned(),
        message: "Architecture needs the desktop app.".to_owned(),
    }
}

/// The folder and init half of a [`FakeBridge`] (F-028): what it answers and the calls it
/// received.
#[derive(Debug, Clone)]
pub struct FakeInit {
    /// What `init_templates` answers (default: [`fake_templates`]).
    pub templates: BridgeResult<InitTemplates>,
    /// `init_templates` calls.
    pub template_calls: usize,
    /// The next `init_repository` answer (default: success at the request's path, which then
    /// opens: `open` of an initialised path answers `snap` whatever `open_result` says).
    pub next_init: Option<Result<InitDone, InitError>>,
    /// `init_repository` calls.
    pub inits: Vec<InitRequest>,
    /// Paths initialised successfully.
    pub initialised: Vec<String>,
    /// What `folder_summary` answers, by path (default: an empty [`FolderSummary`]).
    pub summaries: BTreeMap<String, BridgeResult<FolderSummary>>,
    /// `folder_summary` calls: path.
    pub summary_calls: Vec<String>,
    /// `remember_folder` calls: path.
    pub remembered: Vec<String>,
}

impl Default for FakeInit {
    fn default() -> Self {
        Self {
            templates: Ok(fake_templates()),
            template_calls: 0,
            next_init: None,
            inits: Vec::new(),
            initialised: Vec::new(),
            summaries: BTreeMap::new(),
            summary_calls: Vec::new(),
            remembered: Vec::new(),
        }
    }
}

/// The folder-scan half of a [`FakeBridge`] (F-195): what `scan_folder_repos` and
/// `folder_repo_summaries` answer and the calls they received.
#[derive(Debug, Clone, Default)]
pub struct FakeFolderRepos {
    /// What `scan_folder_repos` answers, by folder (default: an empty scan of that folder, so a
    /// folder home lists nothing).
    pub scans: BTreeMap<String, BridgeResult<FolderScan>>,
    /// `scan_folder_repos` calls: folder, scan id and `deeper`.
    pub scan_calls: Vec<(String, String, u8)>,
    /// While true, `scan_folder_repos` answers (with what it would answer when called) only
    /// once its gate in `scan_held` is opened ([`FakeBridge::release_scan`]).
    pub hold_scans: bool,
    /// The gates of the held scans, in call order.
    pub scan_held: Vec<Gate>,
    /// What `folder_repo_summaries` answers per repository: its summary, or why it could not
    /// be read (default: on branch `main`, clean, no commit).
    pub summaries: BTreeMap<String, Result<FolderRepoSummary, String>>,
    /// When set, every `folder_repo_summaries` call fails with it.
    pub summaries_error: Option<BridgeError>,
    /// `folder_repo_summaries` calls: the paths of each batch.
    pub summary_calls: Vec<Vec<String>>,
    /// While true, `folder_repo_summaries` answers only once its gate in `summary_held` is
    /// opened ([`FakeBridge::release_summaries`]).
    pub hold_summaries: bool,
    /// The gates of the held summary calls, in call order.
    pub summary_held: Vec<Gate>,
}

/// The worktree half of a [`FakeBridge`] (F-066).
#[derive(Debug, Clone, Default)]
pub struct FakeWorktrees {
    /// What `worktrees` answers, by repository id (default: none).
    pub lists: BTreeMap<String, BridgeResult<Vec<Worktree>>>,
    /// `worktrees` calls: repository.
    pub list_calls: Vec<String>,
    /// The changed files `worktree_changes` answers, by folder (default: can't be read).
    pub changes: BTreeMap<String, u32>,
    /// `worktree_changes` calls: the folders of each.
    pub changes_calls: Vec<Vec<String>>,
    /// While true, `worktree_changes` answers only once its gate in `changes_held` is opened.
    pub hold_changes: bool,
    /// The gates of the held counts, in call order.
    pub changes_held: Vec<Gate>,
    /// The answers of `worktree_loss`, in order; the last one repeats (default: nothing lost).
    pub losses: VecDeque<BridgeResult<WorktreeLoss>>,
    /// `worktree_loss` calls: the folders.
    pub loss_calls: Vec<String>,
    /// While true, `worktree_loss` answers (with what it would answer when called) only once its
    /// gate in `losses_held` is opened.
    pub hold_losses: bool,
    /// The gates of the held answers, in call order.
    pub losses_held: Vec<Gate>,
    /// The folders `free_folder` finds something at.
    pub occupied: Vec<String>,
    /// The folders that `worktree_gone` finds gone.
    pub gone: Vec<String>,
    /// The folders that worktrees were moved to, by their old one.
    pub moved: BTreeMap<String, String>,
    /// `worktree_gone` calls: the folders.
    pub gone_calls: Vec<String>,
}

/// The summary a [`FakeBridge`] answers for a repository without a scripted one: on branch
/// `main`, clean, without commits.
pub fn fake_folder_repo_summary(path: &str) -> FolderRepoSummary {
    FolderRepoSummary {
        path: path.to_owned(),
        branch: Some("main".to_owned()),
        ..FolderRepoSummary::default()
    }
}

/// The template catalogue a [`FakeBridge`] answers: `.gitignore` sets `Node` and `Rust`,
/// licences `Apache-2.0` and `MIT`.
pub fn fake_templates() -> InitTemplates {
    InitTemplates {
        gitignore: vec!["Node".to_owned(), "Rust".to_owned()],
        licences: vec!["Apache-2.0".to_owned(), "MIT".to_owned()],
    }
}

/// The profile half of a [`FakeBridge`] (F-141): what it answers and the calls it received.
#[derive(Debug, Clone)]
pub struct FakeProfile {
    /// What `profile` answers (default: [`fake_profile`]).
    pub view: BridgeResult<ProfileView>,
    /// The next `save_profile` answer (default: the draft applied to `view`, which is then
    /// stored there).
    pub next_save: Option<Result<ProfileView, ProfileSaveError>>,
    /// `profile` calls.
    pub calls: usize,
    /// While true, `profile` answers (with what it would answer when called) only once its
    /// gate in `held` is opened.
    pub hold_load: bool,
    /// The gates of held `profile` calls, in call order.
    pub held: Vec<Gate>,
    /// `save_profile` calls: profile id and draft.
    pub saves: Vec<(String, ProfileEdit)>,
    /// What `repo_identity_override` answers.
    pub repo_override: Option<RepoIdentityOverride>,
    /// `repo_identity_override` calls: repository.
    pub override_calls: Vec<String>,
    /// The next `pick_file` answers, in order (then `Ok(None)`, a cancel).
    pub picked_file: VecDeque<BridgeResult<Option<String>>>,
    /// `pick_file` calls.
    pub pick_file_calls: Vec<FilePickRequest>,
    /// What `ssh_keys` answers (default: [`fake_ssh_keys`]).
    pub ssh_keys: BridgeResult<Vec<SshKeyChoice>>,
    /// The files `inspect_ssh_key_files` knows, by absolute path (`~/` is `/home/alex/`);
    /// any other path is `Missing` (default: [`fake_ssh_files`]).
    pub ssh_files: BTreeMap<String, SshKeyFileCheck>,
    /// The file next to each file (`id_ed25519` and `id_ed25519.pub`, both ways).
    pub siblings: BTreeMap<String, String>,
    /// Private and public key paths that are not the same key (`same_key` false); other pairs
    /// of a private and a public key are the same key.
    pub mismatched: Vec<(String, String)>,
    /// While set, `inspect_ssh_key_files` fails with it.
    pub inspect_error: Option<BridgeError>,
    /// `inspect_ssh_key_files` calls: private and public values as passed.
    pub inspect_calls: Vec<(Option<String>, Option<String>)>,
}

/// The fictional home folder of the fake SSH keys.
pub const FAKE_HOME: &str = "/home/alex";

/// The two fictional keys a [`FakeBridge`] lists: `id_ed25519` (with its private key) and
/// `work` (a public key only).
pub fn fake_ssh_keys() -> Vec<SshKeyChoice> {
    vec![
        SshKeyChoice {
            name: "id_ed25519".to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            comment: "alex@example.com".to_owned(),
            public_key: format!("{FAKE_HOME}/.ssh/id_ed25519.pub"),
            private_key: Some(format!("{FAKE_HOME}/.ssh/id_ed25519")),
        },
        SshKeyChoice {
            name: "work".to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            comment: "work laptop".to_owned(),
            public_key: format!("{FAKE_HOME}/.ssh/work.pub"),
            private_key: None,
        },
    ]
}

/// The files of the fake `~/.ssh`: the two keys of [`fake_ssh_keys`], and the siblings map.
pub fn fake_ssh_files() -> (BTreeMap<String, SshKeyFileCheck>, BTreeMap<String, String>) {
    let public = |path: String, comment: &str| SshKeyFileCheck {
        path,
        kind: SshKeyFileKind::PublicKey,
        key_type: Some("ssh-ed25519".to_owned()),
        comment: Some(comment.to_owned()),
    };
    let private = format!("{FAKE_HOME}/.ssh/id_ed25519");
    let pub_path = format!("{private}.pub");
    let work = format!("{FAKE_HOME}/.ssh/work.pub");
    let files = BTreeMap::from([
        (
            private.clone(),
            SshKeyFileCheck {
                path: private.clone(),
                kind: SshKeyFileKind::PrivateKey,
                key_type: None,
                comment: None,
            },
        ),
        (
            pub_path.clone(),
            public(pub_path.clone(), "alex@example.com"),
        ),
        (work.clone(), public(work, "work laptop")),
    ]);
    let siblings = BTreeMap::from([(private.clone(), pub_path.clone()), (pub_path, private)]);
    (files, siblings)
}

impl FakeProfile {
    /// Adds a file to the fake `~/.ssh` world.
    pub fn add_ssh_file(&mut self, path: &str, kind: SshKeyFileKind) {
        self.ssh_files.insert(
            path.to_owned(),
            SshKeyFileCheck {
                path: path.to_owned(),
                kind,
                key_type: (kind == SshKeyFileKind::PublicKey).then(|| "ssh-ed25519".to_owned()),
                comment: None,
            },
        );
    }

    /// Makes `a` and `b` the files next to each other.
    pub fn add_siblings(&mut self, a: &str, b: &str) {
        self.siblings.insert(a.to_owned(), b.to_owned());
        self.siblings.insert(b.to_owned(), a.to_owned());
    }

    /// What `inspect_ssh_key_files` answers for these values.
    fn inspect(&self, private: Option<&str>, public: Option<&str>) -> SshKeyFiles {
        let resolve = |v: &str| {
            let v = v.trim();
            v.strip_prefix("~/")
                .map_or_else(|| v.to_owned(), |rest| format!("{FAKE_HOME}/{rest}"))
        };
        let check = |v: &str, line_ok: bool| {
            let path = resolve(v);
            if line_ok && crate::profile::looks_like_public_key_line(&path) {
                return SshKeyFileCheck {
                    path,
                    kind: SshKeyFileKind::PublicKeyLine,
                    key_type: None,
                    comment: None,
                };
            }
            if !path.starts_with('/') {
                return SshKeyFileCheck {
                    path,
                    kind: SshKeyFileKind::NotAbsolute,
                    key_type: None,
                    comment: None,
                };
            }
            self.ssh_files
                .get(&path)
                .cloned()
                .unwrap_or(SshKeyFileCheck {
                    path,
                    kind: SshKeyFileKind::Missing,
                    key_type: None,
                    comment: None,
                })
        };
        let private = private
            .filter(|v| !v.trim().is_empty())
            .map(|v| check(v, false));
        let public = public
            .filter(|v| !v.trim().is_empty())
            .map(|v| check(v, true));
        let sibling = |c: &Option<SshKeyFileCheck>| {
            c.as_ref().and_then(|c| self.siblings.get(&c.path).cloned())
        };
        let same_key = match (&private, &public) {
            (Some(k), Some(p))
                if k.kind == SshKeyFileKind::PrivateKey && p.kind == SshKeyFileKind::PublicKey =>
            {
                Some(!self.mismatched.contains(&(k.path.clone(), p.path.clone())))
            }
            _ => None,
        };
        SshKeyFiles {
            sibling_public: sibling(&private),
            sibling_private: sibling(&public),
            private_key: private,
            public_key: public,
            same_key,
        }
    }
}

impl Default for FakeProfile {
    fn default() -> Self {
        Self {
            view: Ok(fake_profile()),
            next_save: None,
            calls: 0,
            hold_load: false,
            held: Vec::new(),
            saves: Vec::new(),
            repo_override: None,
            override_calls: Vec::new(),
            picked_file: VecDeque::new(),
            pick_file_calls: Vec::new(),
            ssh_keys: Ok(fake_ssh_keys()),
            ssh_files: fake_ssh_files().0,
            siblings: fake_ssh_files().1,
            mismatched: Vec::new(),
            inspect_error: None,
            inspect_calls: Vec::new(),
        }
    }
}

/// The fictional profile a [`FakeBridge`] answers: "Alex Example" <alex@example.com>, synced to
/// the global git config, which holds the same identity.
pub fn fake_profile() -> ProfileView {
    let identity = GitIdentity {
        name: Some("Alex Example".to_owned()),
        email: Some("alex@example.com".to_owned()),
        signing_key: None,
    };
    ProfileView {
        id: "default".to_owned(),
        display_name: "Alex Example".to_owned(),
        initials: "AE".to_owned(),
        color: "#56B4E9".to_owned(),
        identity: identity.clone(),
        gitconfig_sync: true,
        global: identity,
        ssh_private_key: None,
        ssh_public_key: None,
        signing: crate::profile::SigningChoice::None,
    }
}

/// `edit` applied to `view` the way the backend stores it (trimmed, blanks unset; the global
/// identity follows when the sync is on).
pub fn apply_profile_edit(view: &ProfileView, edit: &ProfileEdit) -> ProfileView {
    let opt = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_owned())
    };
    let identity = GitIdentity {
        name: opt(&edit.git_name),
        email: opt(&edit.git_email),
        signing_key: opt(&edit.signing_key),
    };
    let display_name = edit.display_name.trim().to_owned();
    ProfileView {
        id: view.id.clone(),
        initials: initials_of(&display_name),
        display_name,
        color: view.color.clone(),
        global: if edit.gitconfig_sync {
            identity.clone()
        } else {
            view.global.clone()
        },
        identity,
        gitconfig_sync: edit.gitconfig_sync,
        ssh_private_key: opt(&edit.ssh_private_key),
        ssh_public_key: opt(&edit.ssh_public_key),
        signing: edit.signing,
    }
}

/// The analysis half of a [`FakeBridge`]: what it answers and the calls it received. The key
/// is never kept, only that one was set.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of a test fake"
)]
pub struct FakeAnalysis {
    /// Every analysis call, by method name (`prepare`, `preview`, `run`, `cachedCommit`,
    /// `cachedWip`, `keyStatus`, `cliStatus`, `setKey`, `clearKey`, `setMark`, `marks`,
    /// `cacheCount`, `clearCache`, `settings`, `setSetting`), in order.
    pub calls: Vec<&'static str>,
    /// `prepare` calls: target and the user's exclusions.
    pub prepares: Vec<(AnalysisTarget, Vec<String>)>,
    /// `run` calls: plan id and whether consent was accepted.
    pub runs: Vec<(String, bool)>,
    /// The next `prepare` answer (default: [`fake_plan`] of the target).
    pub next_prepare: Option<Result<AnalysisPlan, AnalysisError>>,
    /// The next `run` answer (default: the demo analysis of the target's fixture files).
    pub next_run: Option<Result<Analysis, AnalysisError>>,
    /// While true, `run` answers only once its gate in `held` is opened.
    pub hold_run: bool,
    /// The gates of held runs.
    pub held: Vec<Gate>,
    /// Consent was given once (later plans need none, unless `always_ask`).
    pub consented: bool,
    /// Plans always ask for consent.
    pub always_ask: bool,
    /// The model of the next plans (a change from the consented one asks again).
    pub model: Option<String>,
    /// What `analysis_cached_commit` answers.
    pub cached_commit: Option<Analysis>,
    /// What `analysis_cached_wip` answers.
    pub cached_wip: Option<Analysis>,
    /// What `analysis_key_status` answers (default: stored in "Fake keychain").
    pub key_status: Option<KeyStatus>,
    /// What `analysis_cli_status` answers (default: found, logged in).
    pub cli_status: Option<CliStatus>,
    /// `analysis_set_key` was called (the value is not kept).
    pub key_set: bool,
    /// Marks saved: result key, claim id, mark.
    pub marks: Vec<(String, String, Mark)>,
    /// What `analysis_settings` answers.
    pub settings: Option<AnalysisSettings>,
    /// Setting changes saved, in order.
    pub changes: Vec<AnalysisSettingChange>,
    /// What `analysis_cache_count` answers.
    pub cache_count: u64,
}

/// The plan a [`FakeBridge`] prepares for `target` in its repository: two included files and
/// one excluded `.env`, consent asked the first time, sent with the API key backend.
pub fn fake_plan(target: AnalysisTarget, consent: ConsentAsk, model: &str) -> AnalysisPlan {
    AnalysisPlan {
        plan_id: "0a1b2c".into(),
        target,
        included: vec![
            PlannedFile {
                path: "src/cart.ts".into(),
                bytes: 1_200,
                est_tokens: 343,
                layer: "Other".into(),
            },
            PlannedFile {
                path: "README.md".into(),
                bytes: 400,
                est_tokens: 115,
                layer: "Docs".into(),
            },
        ],
        excluded: vec![ExcludedFile {
            path: ".env".into(),
            reason: ExcludeReason::SecretPath,
            rule: Some("secret-path".into()),
            line: None,
            overridable: false,
        }],
        bytes: 9_800,
        est_input_tokens: 2_800,
        est_output_tokens: (3_000, 16_000),
        est_cost_usd: Some((0.071, 0.331)),
        model: model.into(),
        effort: Effort::Medium,
        max_tokens: 16_000,
        backend: Backend::ApiKey,
        budget_usd: None,
        consent,
        enabled: Enabled::On,
        key: Some(KeyStatus {
            source: KeySource::Stored,
            backend: KeyBackend::Keychain("Fake keychain".into()),
        }),
        cached: false,
        cuts: Cuts::default(),
    }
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
                op_repos: Vec::new(),
                launch_paths_calls: 0,
                pick_folder_calls: 0,
                recents_calls: 0,
                opened: Vec::new(),
                closed: Vec::new(),
                refreshes: Vec::new(),
                status_refreshes: Vec::new(),
                details_calls: Vec::new(),
                churn_calls: Vec::new(),
                churn_fails: Vec::new(),
                hold_churn: false,
                churn_held: Vec::new(),
                diff_calls: Vec::new(),
                diff_full: Vec::new(),
                credential_answers: Vec::new(),
                terminals: Vec::new(),
                checks: Vec::new(),
                check_result: Vec::new(),
                show_merged: false,
                show_merged_sets: Vec::new(),
                staged_stats: vec![FileStat::new("README.md", FileStatus::Modified, 2, 1)],
                unstaged_stats: vec![FileStat::new("src/cart.ts", FileStatus::Modified, 5, 2)],
                wip_stats_calls: Vec::new(),
                diff_layers: Vec::new(),
                diff_layers_calls: Vec::new(),
                tests_nested: true,
                tests_nested_sets: Vec::new(),
                tokens: Vec::new(),
                analysis: FakeAnalysis::default(),
                versions: None,
                versions_calls: Vec::new(),
                profile: FakeProfile::default(),
                init: FakeInit::default(),
                folder_repos: FakeFolderRepos::default(),
                session: None,
                session_load_error: None,
                session_saves: Vec::new(),
                open_by_path: BTreeMap::new(),
                whats_new_seen: Ok(None),
                whats_new_records: Vec::new(),
                worktrees: FakeWorktrees::default(),
                architecture: FakeArchitecture::default(),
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

    /// A running flows run reached `phase` (the core's `architecture.flows.progress`).
    pub fn emit_flows_progress(&self, plan_id: &str, phase: Phase) {
        self.events.emit(&BridgeEvent::ArchitectureFlowsProgress {
            plan_id: plan_id.to_owned(),
            phase,
        });
    }

    /// Lets the `i`-th held flows run answer.
    pub fn release_flows_run(&self, i: usize) {
        let gate = self.lock().architecture.flows.held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// Lets the `i`-th held flows prepare answer.
    pub fn release_flows_prepare(&self, i: usize) {
        let gate = self.lock().architecture.flows.prepare_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// A running analysis reached `phase`.
    pub fn emit_analysis_progress(&self, repo_id: &str, plan_id: &str, phase: Phase) {
        self.events.emit(&BridgeEvent::AnalysisProgress {
            repo_id: repo_id.to_owned(),
            plan_id: plan_id.to_owned(),
            phase,
        });
    }

    /// Analysis was turned off.
    pub fn emit_cache_offer(&self) {
        self.events
            .emit(&BridgeEvent::AnalysisCacheOffer { repo_path: None });
    }

    /// A profile changed (the core's `profile.changed`).
    pub fn emit_profile_changed(&self) {
        self.events.emit(&BridgeEvent::ProfileChanged);
    }

    /// Lets the `i`-th held `profile` call answer.
    pub fn release_profile(&self, i: usize) {
        let gate = self.lock().profile.held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// Lets the `i`-th held analysis run answer.
    pub fn release_run(&self, i: usize) {
        let gate = self.lock().analysis.held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// A running scan `scan_id` read `directories` folders and found `found` since its last
    /// event (the core's `folders.scanProgress`).
    pub fn emit_folder_scan_progress(
        &self,
        scan_id: &str,
        directories: u32,
        found: Vec<FolderRepo>,
    ) {
        self.events.emit(&BridgeEvent::FolderScanProgress {
            scan_id: scan_id.to_owned(),
            directories,
            found,
        });
    }

    /// Lets the `i`-th held scan answer.
    pub fn release_scan(&self, i: usize) {
        let gate = self.lock().folder_repos.scan_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// Lets the `i`-th held summary call answer.
    pub fn release_summaries(&self, i: usize) {
        let gate = self.lock().folder_repos.summary_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// The scan id of the latest `scan_folder_repos` call of `path`.
    pub fn scan_id_of(&self, path: &str) -> Option<String> {
        self.lock()
            .folder_repos
            .scan_calls
            .iter()
            .rev()
            .find(|(p, _, _)| p == path)
            .map(|(_, id, _)| id.clone())
    }

    /// A running discovery of `root` got further (the core's `architecture.progress`).
    pub fn emit_architecture_progress(&self, root: &str, phase: ArchPhase, files: u32) {
        self.events.emit(&BridgeEvent::ArchitectureProgress {
            root: root.to_owned(),
            phase,
            files,
        });
    }

    /// Lets the `i`-th held discovery answer.
    pub fn release_discovery(&self, i: usize) {
        let gate = self.lock().architecture.discover_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// Lets the `i`-th held `architecture_at` call answer.
    pub fn release_architecture_at(&self, i: usize) {
        let gate = self.lock().architecture.at_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
    }

    /// Lets the `i`-th held export preview answer.
    pub fn release_preview(&self, i: usize) {
        let gate = self.lock().architecture.preview_held.get(i).cloned();
        if let Some(gate) = gate {
            gate.open();
        }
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
            stats: vec![FileStat::new("src/cart.ts", FileStatus::Modified, 12, 3)].into(),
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
    fn init_templates(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<InitTemplates>> {
        let mut s = self.lock();
        s.token("init_templates", &opts);
        s.init.template_calls += 1;
        ready(s.init.templates.clone())
    }

    fn init_repository(
        &self,
        request: InitRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<InitDone, InitError>> {
        let mut s = self.lock();
        s.token("init_repository", &opts);
        s.init.inits.push(request.clone());
        let result = s.init.next_init.take().unwrap_or_else(|| {
            let mut created = Vec::new();
            if request.readme {
                created.push("README.md".to_owned());
            }
            if request.licence.is_some() {
                created.push("LICENSE".to_owned());
            }
            if !request.gitignore.is_empty() {
                created.push(".gitignore".to_owned());
            }
            Ok(InitDone {
                path: request.path.clone(),
                created,
                skipped: Vec::new(),
            })
        });
        if let Ok(done) = &result {
            s.init.initialised.push(done.path.clone());
        }
        ready(result)
    }

    fn folder_summary(
        &self,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderSummary>> {
        let mut s = self.lock();
        s.token("folder_summary", &opts);
        s.init.summary_calls.push(path.clone());
        ready(
            s.init
                .summaries
                .get(&path)
                .cloned()
                .unwrap_or_else(|| Ok(FolderSummary::default())),
        )
    }

    fn scan_folder_repos(
        &self,
        path: String,
        scan_id: String,
        deeper: u8,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderScan>> {
        let mut s = self.lock();
        s.token("scan_folder_repos", &opts);
        let f = &mut s.folder_repos;
        f.scan_calls.push((path.clone(), scan_id, deeper));
        let result = f.scans.get(&path).cloned().unwrap_or_else(|| {
            Ok(FolderScan {
                root: path,
                ..FolderScan::default()
            })
        });
        answer(f.hold_scans, &mut f.scan_held, result)
    }

    fn folder_repo_summaries(
        &self,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<FolderRepoSummaries>> {
        let mut s = self.lock();
        s.token("folder_repo_summaries", &opts);
        let f = &mut s.folder_repos;
        f.summary_calls.push(paths.clone());
        let result = if let Some(e) = f.summaries_error.clone() {
            Err(e)
        } else {
            let mut reply = FolderRepoSummaries::default();
            for p in paths {
                match f.summaries.get(&p).cloned() {
                    Some(Ok(summary)) => reply.repos.push(summary),
                    Some(Err(why)) => reply.failures.push((p, why)),
                    None => reply.repos.push(fake_folder_repo_summary(&p)),
                }
            }
            Ok(reply)
        };
        answer(f.hold_summaries, &mut f.summary_held, result)
    }

    fn remember_folder(&self, path: String, opts: CallOptions) -> BoxFuture<'static, ()> {
        let mut s = self.lock();
        s.token("remember_folder", &opts);
        s.init.remembered.push(path);
        ready(())
    }

    fn file_versions(
        &self,
        repo_id: String,
        target: DiffTarget,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<crate::bridge::FileVersions>> {
        let mut s = self.lock();
        s.token("file_versions", &opts);
        s.versions_calls.push((repo_id, target, path));
        ready(s.versions.clone().ok_or_else(|| BridgeError {
            code: "Unsupported".to_owned(),
            message: "no versions".to_owned(),
        }))
    }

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
        let initialised = s.init.initialised.contains(&path);
        let result = s
            .open_by_path
            .get(&path)
            .cloned()
            .or_else(|| s.open_result.clone().filter(|_| !initialised))
            .unwrap_or_else(|| {
                Ok(RepoSnapshot {
                    path,
                    ..s.snap.clone()
                })
            });
        let s = &mut *s;
        answer(s.hold, &mut s.held, result)
    }

    fn load_session(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<crate::session::SessionState>>> {
        let mut s = self.lock();
        s.token("load_session", &opts);
        ready(match s.session_load_error.clone() {
            Some(e) => Err(e),
            None => Ok(s.session.clone()),
        })
    }

    fn save_session(
        &self,
        session: crate::session::SessionState,
        previous: Option<crate::session::SessionState>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("save_session", &opts);
        s.session = Some(session.clone());
        s.session_saves.push((session, previous));
        ready(Ok(()))
    }

    fn whats_new_seen(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<crate::whats_new::SeenNotes>>> {
        let mut s = self.lock();
        s.token("whats_new_seen", &opts);
        ready(s.whats_new_seen.clone())
    }

    fn record_whats_new(
        &self,
        seen: crate::whats_new::SeenNotes,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("record_whats_new", &opts);
        s.whats_new_seen = Ok(Some(seen.clone()));
        s.whats_new_records.push(seen);
        ready(Ok(()))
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
        let mut s = self.lock();
        let sizes = (0_u64..)
            .zip(&oids)
            .filter(|(_, o)| !s.churn_fails.contains(o))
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
        s.token("churn", &opts);
        s.churn_calls.push((repo_id, oids));
        let hold = s.hold_churn;
        answer(hold, &mut s.churn_held, Ok(sizes))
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
        repo_id: String,
        op: RepoOp,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<OpOutcome>> {
        let mut s = self.lock();
        s.token("run", &opts);
        s.ops.push(op);
        s.op_repos.push(repo_id);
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

    fn worktrees(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<Worktree>>> {
        let mut s = self.lock();
        s.token("worktrees", &opts);
        let list = s.worktrees.lists.get(&repo_id).cloned();
        s.worktrees.list_calls.push(repo_id);
        ready(list.unwrap_or_else(|| Ok(Vec::new())))
    }

    fn worktree_changes(
        &self,
        _repo_id: String,
        paths: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Vec<Option<u32>>> {
        let mut s = self.lock();
        s.token("worktree_changes", &opts);
        let w = &mut s.worktrees;
        let counts = paths.iter().map(|p| w.changes.get(p).copied()).collect();
        w.changes_calls.push(paths);
        answer(w.hold_changes, &mut w.changes_held, counts)
    }

    fn worktree_loss(
        &self,
        _repo_id: String,
        path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<WorktreeLoss>> {
        let mut s = self.lock();
        s.token("worktree_loss", &opts);
        let w = &mut s.worktrees;
        w.loss_calls.push(path);
        let next = if w.losses.len() > 1 {
            w.losses.pop_front()
        } else {
            w.losses.front().cloned()
        };
        let next = next.unwrap_or_else(|| Ok(WorktreeLoss::default()));
        answer(w.hold_losses, &mut w.losses_held, next)
    }

    fn worktree_gone(&self, path: String, opts: CallOptions) -> BoxFuture<'static, bool> {
        let mut s = self.lock();
        s.token("worktree_gone", &opts);
        let gone = s.worktrees.gone.contains(&path);
        s.worktrees.gone_calls.push(path);
        ready(gone)
    }

    fn worktree_moved(
        &self,
        was: Worktree,
        _main: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, Option<String>> {
        let mut s = self.lock();
        s.token("worktree_moved", &opts);
        ready(s.worktrees.moved.get(&was.path).cloned())
    }

    fn free_folder(
        &self,
        path: String,
        taken: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<String>> {
        let mut s = self.lock();
        s.token("free_folder", &opts);
        let there = |p: &String| taken.contains(p) || s.worktrees.occupied.contains(p);
        let free = std::iter::once(path.clone())
            .chain((2..100).map(|n| format!("{path}-{n}")))
            .find(|p| !there(p))
            .unwrap_or(path);
        ready(Ok(free))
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

    fn wip_stats(
        &self,
        repo_id: String,
        area: FileArea,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<[FileStat]>>> {
        let mut s = self.lock();
        s.token("wipStats", &opts);
        s.wip_stats_calls.push((repo_id, area));
        let stats = match area {
            FileArea::Staged => s.staged_stats.clone(),
            FileArea::Unstaged => s.unstaged_stats.clone(),
        };
        ready(Ok(stats.into()))
    }

    fn diff_layers(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<crate::bridge::LayerSpec>> {
        let mut s = self.lock();
        s.token("diffLayers", &opts);
        s.diff_layers_calls.push(repo_id);
        ready(Ok(s.diff_layers.clone()))
    }

    fn tests_nested(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<bool>> {
        let mut s = self.lock();
        s.token("testsNested", &opts);
        ready(Ok(s.tests_nested))
    }

    fn set_tests_nested(
        &self,
        on: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("setTestsNested", &opts);
        s.tests_nested = on;
        s.tests_nested_sets.push(on);
        ready(Ok(()))
    }

    fn analysis_prepare(
        &self,
        repo_id: String,
        target: AnalysisTarget,
        excluded: Vec<String>,
        probe: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<AnalysisPlan, AnalysisError>> {
        let _ = (repo_id, probe);
        let mut s = self.lock();
        s.token("analysisPrepare", &opts);
        let a = &mut s.analysis;
        a.calls.push("prepare");
        a.prepares.push((target.clone(), excluded.clone()));
        let result = a.next_prepare.take().unwrap_or_else(|| {
            let model = a
                .model
                .clone()
                .unwrap_or_else(|| "claude-opus-5-5".to_owned());
            let consent = if a.always_ask {
                ConsentAsk {
                    reasons: vec![ConsentReason::AlwaysConfirm],
                    new_paths: 0,
                }
            } else if !a.consented {
                ConsentAsk {
                    reasons: vec![ConsentReason::First],
                    new_paths: 0,
                }
            } else if model != "claude-opus-5-5" {
                ConsentAsk {
                    reasons: vec![ConsentReason::ModelChanged],
                    new_paths: 1,
                }
            } else {
                ConsentAsk::default()
            };
            let mut plan = fake_plan(target, consent, &model);
            plan.included
                .retain(|f| !excluded.iter().any(|x| **x == *f.path));
            Ok(plan)
        });
        ready(result)
    }

    fn analysis_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        let mut s = self.lock();
        s.token("analysisPreview", &opts);
        s.analysis.calls.push("preview");
        ready(Ok(Arc::from(
            format!("<gitaverse-data id=\"gv-{plan_id}\">\n# change\n").as_str(),
        )))
    }

    fn analysis_run(
        &self,
        repo_id: String,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<Analysis, AnalysisError>> {
        let _ = repo_id;
        let mut s = self.lock();
        s.token("analysisRun", &opts);
        let target = s
            .analysis
            .prepares
            .last()
            .map_or(AnalysisTarget::Wip(FileArea::Unstaged), |p| p.0.clone());
        let files: Vec<FileChange> = s
            .snap
            .wip
            .iter()
            .map(|f| FileChange {
                p: f.p.clone(),
                s: f.s,
            })
            .collect();
        let a = &mut s.analysis;
        a.calls.push("run");
        a.runs.push((plan_id, accept_consent));
        if accept_consent {
            a.consented = true;
        }
        let result = a.next_run.take().unwrap_or_else(|| {
            crate::demo::analysis_for(&files, target).ok_or_else(AnalysisError::default)
        });
        let hold = a.hold_run;
        answer(hold, &mut a.held, result)
    }

    fn analysis_cached_commit(
        &self,
        repo_id: String,
        oid: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        let _ = (repo_id, oid);
        let mut s = self.lock();
        s.token("analysisCachedCommit", &opts);
        s.analysis.calls.push("cachedCommit");
        ready(Ok(s.analysis.cached_commit.clone()))
    }

    fn analysis_cached_wip(
        &self,
        repo_id: String,
        area: FileArea,
        probe: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<Analysis>>> {
        let _ = (repo_id, area, probe);
        let mut s = self.lock();
        s.token("analysisCachedWip", &opts);
        s.analysis.calls.push("cachedWip");
        ready(Ok(s.analysis.cached_wip.clone()))
    }

    fn analysis_cli_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<CliStatus>> {
        let mut s = self.lock();
        s.token("analysisCliStatus", &opts);
        s.analysis.calls.push("cliStatus");
        ready(Ok(s.analysis.cli_status.clone().unwrap_or(
            CliStatus::Found {
                version: Some("2.1.316 (Claude Code)".into()),
                login: CliLogin::LoggedIn,
                auth_method: Some("claude.ai".into()),
            },
        )))
    }

    fn analysis_key_status(
        &self,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<KeyStatus>> {
        let mut s = self.lock();
        s.token("analysisKeyStatus", &opts);
        s.analysis.calls.push("keyStatus");
        ready(Ok(s.analysis.key_status.clone().unwrap_or(KeyStatus {
            source: KeySource::Stored,
            backend: KeyBackend::Keychain("Fake keychain".into()),
        })))
    }

    fn analysis_set_key(
        &self,
        key: Secret,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        drop(key);
        let mut s = self.lock();
        s.token("analysisSetKey", &opts);
        s.analysis.calls.push("setKey");
        s.analysis.key_set = true;
        ready(Ok(()))
    }

    fn analysis_clear_key(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("analysisClearKey", &opts);
        s.analysis.calls.push("clearKey");
        s.analysis.key_set = false;
        ready(Ok(()))
    }

    fn analysis_set_mark(
        &self,
        repo_id: String,
        result_key: String,
        claim_id: String,
        mark: Mark,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = repo_id;
        let mut s = self.lock();
        s.token("analysisSetMark", &opts);
        s.analysis.calls.push("setMark");
        s.analysis.marks.push((result_key, claim_id, mark));
        ready(Ok(()))
    }

    fn analysis_marks(
        &self,
        repo_id: String,
        result_key: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<BTreeMap<String, Mark>>> {
        let _ = repo_id;
        let mut s = self.lock();
        s.token("analysisMarks", &opts);
        s.analysis.calls.push("marks");
        let mut out = BTreeMap::new();
        for (key, claim, mark) in &s.analysis.marks {
            if *key == result_key {
                out.insert(claim.clone(), *mark);
            }
        }
        out.retain(|_, m| *m != Mark::None);
        ready(Ok(out))
    }

    fn analysis_cache_count(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<u64>> {
        let mut s = self.lock();
        s.token("analysisCacheCount", &opts);
        s.analysis.calls.push("cacheCount");
        ready(Ok(s.analysis.cache_count))
    }

    fn analysis_clear_cache(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("analysisClearCache", &opts);
        s.analysis.calls.push("clearCache");
        s.analysis.cache_count = 0;
        ready(Ok(()))
    }

    fn analysis_settings(
        &self,
        repo_id: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<AnalysisSettings>> {
        let mut s = self.lock();
        s.token("analysisSettings", &opts);
        s.analysis.calls.push("settings");
        let mut settings = s.analysis.settings.clone().unwrap_or_default();
        if repo_id.is_some() && settings.enabled_repo.is_none() {
            settings.enabled_repo = Some(true);
        }
        ready(Ok(settings))
    }

    fn set_analysis_setting(
        &self,
        repo_id: Option<String>,
        change: AnalysisSettingChange,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let _ = repo_id;
        let mut s = self.lock();
        s.token("analysisSetSetting", &opts);
        s.analysis.calls.push("setSetting");
        let mut settings = s.analysis.settings.clone().unwrap_or_default();
        change.apply(&mut settings);
        s.analysis.settings = Some(settings);
        s.analysis.changes.push(change);
        ready(Ok(()))
    }

    fn profile(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<ProfileView>> {
        let mut s = self.lock();
        s.token("profile", &opts);
        s.profile.calls += 1;
        let result = s.profile.view.clone();
        let p = &mut s.profile;
        answer(p.hold_load, &mut p.held, result)
    }

    fn save_profile(
        &self,
        id: String,
        edit: ProfileEdit,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ProfileView, ProfileSaveError>> {
        let mut s = self.lock();
        s.token("saveProfile", &opts);
        s.profile.saves.push((id, edit.clone()));
        let result = s.profile.next_save.take().unwrap_or_else(|| {
            let current = s.profile.view.clone().unwrap_or_else(|_| fake_profile());
            Ok(apply_profile_edit(&current, &edit))
        });
        if let Ok(view) = &result {
            s.profile.view = Ok(view.clone());
        }
        ready(result)
    }

    fn repo_identity_override(
        &self,
        repo_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<RepoIdentityOverride>>> {
        let mut s = self.lock();
        s.token("repoIdentityOverride", &opts);
        s.profile.override_calls.push(repo_id);
        ready(Ok(s.profile.repo_override.clone()))
    }

    fn pick_file(
        &self,
        request: FilePickRequest,
    ) -> BoxFuture<'static, BridgeResult<Option<String>>> {
        let mut s = self.lock();
        s.profile.pick_file_calls.push(request);
        ready(s.profile.picked_file.pop_front().unwrap_or(Ok(None)))
    }

    fn ssh_keys(&self, opts: CallOptions) -> BoxFuture<'static, BridgeResult<Vec<SshKeyChoice>>> {
        let mut s = self.lock();
        s.token("sshKeys", &opts);
        ready(s.profile.ssh_keys.clone())
    }

    fn inspect_ssh_key_files(
        &self,
        private_key: Option<String>,
        public_key: Option<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<SshKeyFiles>> {
        let mut s = self.lock();
        s.token("inspectSshKeyFiles", &opts);
        s.profile
            .inspect_calls
            .push((private_key.clone(), public_key.clone()));
        if let Some(e) = s.profile.inspect_error.clone() {
            return ready(Err(e));
        }
        ready(Ok(s
            .profile
            .inspect(private_key.as_deref(), public_key.as_deref())))
    }

    fn open_terminal(&self, path: String) -> BoxFuture<'static, BridgeResult<()>> {
        self.lock().terminals.push(path);
        ready(Ok(()))
    }

    fn architecture_discover(
        &self,
        root: String,
        repo_id: Option<String>,
        fresh: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchDiscovery>> {
        let mut s = self.lock();
        s.token("architecture_discover", &opts);
        let a = &mut s.architecture;
        a.discover_calls.push((root.clone(), repo_id));
        a.discover_fresh.push(fresh);
        let result = a
            .discoveries
            .get(&root)
            .cloned()
            .unwrap_or_else(|| Ok(fake_discovery()));
        answer(a.hold_discoveries, &mut a.discover_held, result)
    }

    fn architecture_save(
        &self,
        root: String,
        document: ArchDocument,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<()>> {
        let mut s = self.lock();
        s.token("architecture_save", &opts);
        s.architecture.saves.push((root, document));
        ready(s.architecture.save_result.clone())
    }

    fn architecture_export_preview(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchExportPlan>> {
        let mut s = self.lock();
        s.token("architecture_export_preview", &opts);
        let a = &mut s.architecture;
        a.previews.push((root, request));
        a.preview_models.push(model);
        let result = a.preview_result.clone();
        answer(a.hold_previews, &mut a.preview_held, result)
    }

    fn architecture_export_write(
        &self,
        root: String,
        model: Arc<ArchModel>,
        request: ArchExportRequest,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<String>>> {
        let _ = model;
        let mut s = self.lock();
        s.token("architecture_export_write", &opts);
        s.architecture.writes.push((root, request));
        ready(s.architecture.write_result.clone())
    }

    fn architecture_excerpt(
        &self,
        root: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        let mut s = self.lock();
        s.token("architecture_excerpt", &opts);
        s.architecture.excerpts.push((root, path, start, lines));
        ready(s.architecture.excerpt_result.clone())
    }

    fn architecture_at(
        &self,
        repo_path: String,
        rev: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaseline>> {
        let mut s = self.lock();
        s.token("architecture_at", &opts);
        let a = &mut s.architecture;
        a.at_calls.push((repo_path.clone(), rev.clone()));
        let result =
            a.at.get(&(repo_path, rev))
                .cloned()
                .unwrap_or_else(|| Err(fake_arch_unsupported()));
        answer(a.hold_at, &mut a.at_held, result)
    }

    fn architecture_baselines(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchBaselines>> {
        let mut s = self.lock();
        s.token("architecture_baselines", &opts);
        let a = &mut s.architecture;
        a.baselines_calls.push(repo_path.clone());
        ready(
            a.baselines
                .get(&repo_path)
                .cloned()
                .unwrap_or_else(|| Err(fake_arch_unsupported())),
        )
    }

    fn architecture_ages(
        &self,
        repo_path: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchAges>> {
        let mut s = self.lock();
        s.token("architecture_ages", &opts);
        let a = &mut s.architecture;
        a.ages_calls.push(repo_path.clone());
        ready(
            a.ages
                .get(&repo_path)
                .cloned()
                .unwrap_or_else(|| Err(fake_arch_unsupported())),
        )
    }

    fn architecture_removals(
        &self,
        repo_path: String,
        base: String,
        ids: Vec<ElementId>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<ArchRemovals>> {
        let mut s = self.lock();
        s.token("architecture_removals", &opts);
        let a = &mut s.architecture;
        a.removals_calls
            .push((repo_path.clone(), base.clone(), ids.clone()));
        ready(
            a.removals
                .get(&(repo_path, base))
                .cloned()
                .unwrap_or_else(|| Err(fake_arch_unsupported())),
        )
    }

    fn architecture_summaries(
        &self,
        roots: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Vec<ArchRootSummary>>> {
        let mut s = self.lock();
        s.token("architecture_summaries", &opts);
        let a = &mut s.architecture;
        a.summaries_calls.push(roots.clone());
        let result = match &a.summaries_error {
            Some(e) => Err(e.clone()),
            None => Ok(roots
                .iter()
                .filter_map(|r| a.summaries.get(r).cloned())
                .collect()),
        };
        ready(result)
    }

    fn architecture_excerpt_at(
        &self,
        repo_path: String,
        rev: String,
        path: String,
        start: u32,
        lines: u32,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Excerpt>> {
        let mut s = self.lock();
        s.token("architecture_excerpt_at", &opts);
        s.architecture
            .excerpts_at
            .push((repo_path, rev, path, start, lines));
        ready(s.architecture.excerpt_at_result.clone())
    }

    fn architecture_flows_prepare(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        excluded: Vec<String>,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlowsPlan, AnalysisError>> {
        let _ = model;
        let mut s = self.lock();
        s.token("architecture_flows_prepare", &opts);
        let f = &mut s.architecture.flows;
        f.calls.push("prepare");
        f.prepares.push((repo_path, excluded.clone()));
        let result = f.next_prepare.take().unwrap_or_else(|| {
            let consent = if f.cached_answer {
                ConsentAsk::default()
            } else if f.always_ask {
                ConsentAsk {
                    reasons: vec![ConsentReason::AlwaysConfirm],
                    new_paths: 0,
                }
            } else if f.consented {
                ConsentAsk {
                    reasons: vec![ConsentReason::EveryRequest],
                    new_paths: 0,
                }
            } else {
                ConsentAsk {
                    reasons: vec![ConsentReason::First],
                    new_paths: 0,
                }
            };
            let mut plan = fake_flows_plan(consent);
            plan.included
                .retain(|x| !excluded.iter().any(|e| **e == *x.path));
            plan.windows
                .retain(|w| !excluded.iter().any(|e| **e == *w.path));
            Ok(plan)
        });
        answer(f.hold_prepare, &mut f.prepare_held, result)
    }

    fn architecture_flows_preview(
        &self,
        plan_id: String,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Arc<str>>> {
        let mut s = self.lock();
        s.token("architecture_flows_preview", &opts);
        let f = &mut s.architecture.flows;
        f.calls.push("preview");
        f.previews.push(plan_id.clone());
        ready(Ok(Arc::from(
            format!("<gitaverse-data id=\"gv-{plan_id}\">\n# windows\n").as_str(),
        )))
    }

    fn architecture_flows_run(
        &self,
        plan_id: String,
        accept_consent: bool,
        opts: CallOptions,
    ) -> BoxFuture<'static, Result<ArchFlows, AnalysisError>> {
        let mut s = self.lock();
        s.token("architecture_flows_run", &opts);
        let f = &mut s.architecture.flows;
        f.calls.push("run");
        f.runs.push((plan_id, accept_consent));
        if accept_consent {
            f.consented = true;
        }
        let result = f.next_run.take().unwrap_or_else(|| Ok(fake_flows()));
        answer(f.hold_run, &mut f.held, result)
    }

    fn architecture_flows_cached(
        &self,
        repo_path: String,
        model: Arc<ArchModel>,
        opts: CallOptions,
    ) -> BoxFuture<'static, BridgeResult<Option<ArchCachedFlows>>> {
        let _ = model;
        let mut s = self.lock();
        s.token("architecture_flows_cached", &opts);
        let f = &mut s.architecture.flows;
        f.calls.push("cached");
        f.cached_calls.push(repo_path);
        ready(Ok(f.cached.clone()))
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
