//! Port of `src/__fixtures__/fake-services.ts`: fake rewrite services for unit tests. Every
//! facade method records its call and answers a plausible default (or the error the test
//! queued), so a test sees exactly what a method call handed to the services and controls what
//! comes back. The banner watch keeps its listener so a test can push banners.
//!
//! A call is recorded as JSON: the session id, the positional arguments and the options with
//! every field (absent options are `null`), plus the cancellation token the service got.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_api_rewrite::{BannerWatchHandle, RewriteApiServices, ServiceFuture};
use gitaverse_application::{
    AbortResult, BannerActions, BannerListener, BannerProgress, CherryPickRequest,
    CherryPickResult, CommandResult, ConflictFileView, ConflictList, ConflictResolution,
    ConflictSides, MergeAnalysis, MergeAnalyzeOptions, MergeRequest, OperationBanner,
    OperationKind, PlanCommit, RebasePlan, RebasePlanOptions, RebaseRange, RebaseRunOptions,
    RepositorySession, ResolvedResult, RewriteHead, RewriteOperation, RewriteOutcome,
    RewriteRefChange, RewriteStatus, RewriteTarget, RunOptions, SequenceResult, SequenceStatus,
};
use gitaverse_domain::{ConflictKind, Oid, RepoRelativePath, RepositoryOperationState};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Resolver, Result,
    deferred,
};
use gitaverse_patch::{
    ParseConflictsOptions, SideLabel, SideLabelKind, SideLabels, parse_conflicts,
};
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, ConflictSide, ConflictStages, MergePreview, MergeToolCommand,
    MergeToolResult, StageContent, StageInfo,
};
use serde_json::{Value, json};

use super::oid;

/// One recorded call.
#[derive(Debug, Clone)]
pub struct Call {
    /// The fake's method name (`merge.merge`, `rebase.run`, ...).
    pub method: &'static str,
    /// The id of the session it got (`""` for the banner watch's bookkeeping).
    pub session: String,
    /// The positional arguments after the session, as JSON.
    pub args: Vec<Value>,
    /// The options argument, as JSON (every field; absent ones `null`).
    pub options: Value,
    /// The cancellation token of the options.
    pub cancel: Option<CancellationToken>,
}

fn full_oid(c: char) -> Oid {
    Oid::parse(&oid(c)).unwrap()
}

/// The outcome every command answers by default.
pub fn sample_outcome() -> RewriteOutcome {
    RewriteOutcome {
        status: RewriteStatus::Completed,
        reason: None,
        operation: None,
        conflicts: Vec::new(),
        autostash: None,
        pre: RewriteHead {
            ref_name: Some("refs/heads/main".into()),
            oid: Some(oid('a')),
        },
        post: RewriteHead {
            ref_name: Some("refs/heads/main".into()),
            oid: Some(oid('b')),
        },
        target: RewriteTarget {
            ref_name: Some("refs/heads/main".into()),
            before: oid('a'),
        },
        refs: vec![RewriteRefChange {
            ref_name: "refs/heads/main".into(),
            before: Some(oid('a')),
            after: Some(oid('b')),
        }],
        index_before: Some(oid('c')),
        staged: None,
    }
}

/// A conflicted `a.txt` with three stages.
pub fn sample_conflict() -> ConflictEntry {
    let stage = |c| StageInfo {
        mode: "100644".into(),
        oid: full_oid(c),
    };
    ConflictEntry {
        path: RepoRelativePath::parse("a.txt").unwrap(),
        path_lossy: false,
        kind: ConflictKind::BothModified,
        entry_type: ConflictEntryType::File,
        base: Some(stage('1')),
        ours: Some(stage('2')),
        theirs: Some(stage('3')),
    }
}

/// The banner with nothing in progress.
pub fn no_banner() -> OperationBanner {
    OperationBanner {
        operation: RepositoryOperationState::None,
        kind: RewriteOperation::None,
        conflicts: Vec::new(),
        stopped_at: None,
        progress: None,
        remaining: None,
        sides: ConflictSides {
            ours: "main".into(),
            theirs: String::new(),
        },
        actions: BannerActions {
            continue_operation: false,
            skip: false,
            abort: false,
        },
    }
}

/// An interactive rebase stopped at step 1 of 3 on a conflict.
pub fn rebase_banner() -> OperationBanner {
    OperationBanner {
        operation: RepositoryOperationState::Rebase {
            interactive: true,
            onto: None,
            head_name: None,
            current: Some(1),
            total: Some(3),
        },
        kind: RewriteOperation::Rebase,
        conflicts: vec![sample_conflict()],
        stopped_at: Some(full_oid('d')),
        progress: Some(BannerProgress {
            current: 1,
            total: 3,
        }),
        remaining: Some(2),
        sides: ConflictSides {
            ours: "main".into(),
            theirs: "topic".into(),
        },
        actions: BannerActions {
            continue_operation: false,
            skip: true,
            abort: true,
        },
    }
}

fn done<V>(value: V) -> CommandResult<V> {
    CommandResult {
        op_id: "op-1".into(),
        value,
        warnings: Vec::new(),
        journal_entry_id: Some("j-1".into()),
    }
}

fn sample_plan() -> RebasePlan {
    RebasePlan::from_commits(
        &[
            PlanCommit::new(oid('1'), Some("one".into())),
            PlanCommit::new(oid('2'), Some("two".into())),
        ],
        Some(RebaseRange::upstream("main")),
    )
}

fn stage(text: &str) -> StageContent {
    StageContent {
        mode: "100644".into(),
        oid: full_oid('9'),
        size: text.len() as u64,
        bytes: text.as_bytes().to_vec(),
        truncated: false,
    }
}

/// A parsed `diff3` file: a context line and one conflict region.
pub fn parsed_view() -> ConflictFileView {
    let text = "head\n<<<<<<< HEAD\nours\n||||||| merged common ancestors\nbase\n=======\ntheirs\n>>>>>>> topic\n";
    let file = parse_conflicts(text, None, ParseConflictsOptions::default()).unwrap();
    let label = |kind, raw: &str, ref_name: Option<&str>, display: Option<&str>| SideLabel {
        kind,
        raw: Some(raw.into()),
        ref_name: ref_name.map(Into::into),
        commit: None,
        subject: None,
        path: None,
        display: display.map(Into::into),
    };
    ConflictFileView {
        path: "a.txt".into(),
        file,
        labels: SideLabels {
            ours: label(SideLabelKind::Head, "HEAD", Some("HEAD"), Some("main")),
            base: Some(label(
                SideLabelKind::Other,
                "merged common ancestors",
                None,
                None,
            )),
            theirs: label(SideLabelKind::Ref, "topic", Some("topic"), Some("topic")),
        },
    }
}

fn call_json(o: &CallOptions) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("correlationId".into(), json!(o.correlation_id));
    m.insert(
        "priority".into(),
        o.priority
            .map_or(Value::Null, |p| serde_json::to_value(p).unwrap()),
    );
    m
}

fn run_json(o: &RunOptions) -> serde_json::Map<String, Value> {
    let mut m = call_json(&o.call);
    m.insert("opId".into(), json!(o.op_id));
    m
}

fn with(mut m: serde_json::Map<String, Value>, extra: Value) -> Value {
    if let Value::Object(extra) = extra {
        m.extend(extra);
    }
    Value::Object(m)
}

fn rebase_run_json(o: &RebaseRunOptions) -> Value {
    let rebase_merges = match o.rebase_merges {
        gitaverse_ports::RebaseMerges::Off => json!(false),
        gitaverse_ports::RebaseMerges::On => json!(true),
        gitaverse_ports::RebaseMerges::RebaseCousins => json!("rebase-cousins"),
    };
    with(
        run_json(&o.run),
        json!({
            "range": o.range,
            "rebaseMerges": rebase_merges,
            "autostash": o.autostash,
            "updateRefs": o.update_refs,
        }),
    )
}

fn plan_json(p: &RebasePlan) -> Value {
    json!({ "entries": p.entries(), "range": p.range(), "plain": p.is_plain() })
}

/// The answer of a held method.
type Hold = gitaverse_kernel::Deferred<()>;

#[derive(Default)]
struct Inner {
    calls: Mutex<Vec<Call>>,
    failures: Mutex<HashMap<&'static str, VecDeque<AppError>>>,
    holds: Mutex<HashMap<&'static str, Hold>>,
    listeners: Mutex<Vec<(u64, String, BannerListener)>>,
    next: AtomicU64,
    watched: Mutex<Vec<String>>,
}

/// The fakes and what they recorded (TS `FakeRewriteServices`). Cheap to clone.
#[derive(Clone, Default)]
pub struct FakeRewriteServices {
    inner: Arc<Inner>,
}

impl FakeRewriteServices {
    /// Builds the fakes (TS `fakeRewriteServices`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Every recorded call, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.inner.calls.lock().unwrap().clone()
    }

    /// The calls of `method`.
    pub fn calls_to(&self, method: &str) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|c| c.method == method)
            .collect()
    }

    /// The options (as JSON) of the `n`th call of `method`.
    pub fn options_of(&self, method: &str, n: usize) -> Value {
        self.calls_to(method)
            .get(n)
            .unwrap_or_else(|| panic!("no call {n} of {method}"))
            .options
            .clone()
    }

    /// Makes the next call of `method` fail with `code`.
    pub fn fail_next(&self, method: &'static str, code: ErrorCode) {
        let key: &'static str = match code {
            ErrorCode::Conflict => "fake.Conflict",
            ErrorCode::Cancelled => "fake.Cancelled",
            ErrorCode::NotFound => "fake.NotFound",
            _ => "fake.InvalidArgument",
        };
        self.inner
            .failures
            .lock()
            .unwrap()
            .entry(method)
            .or_default()
            .push_back(AppError::new(code, Message::new(key, "fake error")));
    }

    /// Delays the answer of `method` until the returned resolver is resolved.
    pub fn hold(&self, method: &'static str) -> Resolver<()> {
        let (release, held) = deferred::<()>();
        self.inner.holds.lock().unwrap().insert(method, held);
        release
    }

    /// Delivers a banner to every active watch (as `OperationStateService.watch` would).
    pub fn push_banner(&self, session: Option<&str>, banner: &OperationBanner) {
        let listeners: Vec<BannerListener> = self
            .inner
            .listeners
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, id, _)| session.is_none_or(|s| s == id))
            .map(|(_, _, l)| Arc::clone(l))
            .collect();
        for l in listeners {
            l(banner);
        }
    }

    /// The number of active watches.
    pub fn watching(&self) -> usize {
        self.inner.listeners.lock().unwrap().len()
    }

    /// The ids of the sessions watched, in order.
    pub fn watched(&self) -> Vec<String> {
        self.inner.watched.lock().unwrap().clone()
    }

    fn record(
        &self,
        method: &'static str,
        session: &RepositorySession,
        args: Vec<Value>,
        options: Value,
        cancel: &CancellationToken,
    ) {
        self.inner.calls.lock().unwrap().push(Call {
            method,
            session: session.id.to_string(),
            args,
            options,
            cancel: Some(cancel.clone()),
        });
    }

    async fn respond<T>(&self, method: &'static str, value: impl FnOnce() -> T) -> Result<T> {
        let held = self.inner.holds.lock().unwrap().remove(method);
        if let Some(held) = held {
            held.await;
        }
        let failure = self
            .inner
            .failures
            .lock()
            .unwrap()
            .get_mut(method)
            .and_then(VecDeque::pop_front);
        match failure {
            Some(e) => Err(e),
            None => Ok(value()),
        }
    }
}

/// A watch of the fakes: its listener stays registered until released.
struct FakeWatch {
    id: u64,
    inner: Arc<Inner>,
    released: CancellationToken,
}

impl BannerWatchHandle for FakeWatch {
    fn run(&self, cancel: CancellationToken) -> BoxFuture<'_, ()> {
        let released = self.released.clone();
        Box::pin(async move {
            futures_lite::future::or(
                async {
                    released.cancelled().await;
                },
                async {
                    cancel.cancelled().await;
                },
            )
            .await;
        })
    }

    fn release(&self) {
        self.inner
            .listeners
            .lock()
            .unwrap()
            .retain(|(id, _, _)| *id != self.id);
        self.released.cancel();
    }
}

impl RewriteApiServices for FakeRewriteServices {
    fn merge<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeRequest,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        let options = with(
            run_json(&o.run),
            json!({
                "ff": o.ff,
                "message": o.message,
                "allowUnrelatedHistories": o.allow_unrelated_histories,
                "noVerify": o.no_verify,
            }),
        );
        self.record(
            "merge.merge",
            session,
            vec![json!(source)],
            options,
            &o.run.call.cancel,
        );
        Box::pin(self.respond("merge.merge", || done(sample_outcome())))
    }

    fn fast_forward<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        target: &'a str,
        branch: Option<&'a str>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        let options = with(run_json(o), json!({ "branch": branch }));
        self.record(
            "merge.fastForward",
            session,
            vec![json!(target)],
            options,
            &o.call.cancel,
        );
        Box::pin(self.respond("merge.fastForward", || done(sample_outcome())))
    }

    fn analyze<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a MergeAnalyzeOptions,
    ) -> ServiceFuture<'a, MergeAnalysis> {
        let options = with(call_json(&o.call), json!({ "ours": o.ours }));
        self.record(
            "merge.analyze",
            session,
            vec![json!(source)],
            options,
            &o.call.cancel,
        );
        Box::pin(self.respond("merge.analyze", || MergeAnalysis {
            ours: full_oid('a'),
            theirs: full_oid('b'),
            merge_base: Some(full_oid('c')),
            up_to_date: false,
            fast_forward: false,
            preview: Some(MergePreview {
                tree: full_oid('e'),
                clean: false,
                conflicts: vec![sample_conflict()],
                messages: Vec::new(),
            }),
        }))
    }

    fn squash<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        allow_unrelated_histories: bool,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        let options = with(
            run_json(o),
            json!({ "allowUnrelatedHistories": allow_unrelated_histories }),
        );
        self.record(
            "squash.squash",
            session,
            vec![json!(source)],
            options,
            &o.call.cancel,
        );
        Box::pin(self.respond("squash.squash", || {
            done(RewriteOutcome {
                status: RewriteStatus::Squashed,
                ..sample_outcome()
            })
        }))
    }

    fn suggested_message<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        source: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, String> {
        self.record(
            "squash.suggestedMessage",
            session,
            vec![json!(source)],
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("squash.suggestedMessage", || {
            "Squashed merge of topic\n".to_owned()
        }))
    }

    fn rebase_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebasePlanOptions,
    ) -> ServiceFuture<'a, RebasePlan> {
        let options = with(call_json(&o.call), json!({ "limit": o.limit }));
        self.record(
            "rebase.plan",
            session,
            vec![json!(range)],
            options,
            &o.call.cancel,
        );
        Box::pin(self.respond("rebase.plan", sample_plan))
    }

    fn rebase_run<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        self.record(
            "rebase.run",
            session,
            vec![plan_json(plan)],
            rebase_run_json(o),
            &o.run.call.cancel,
        );
        Box::pin(self.respond("rebase.run", || done(sample_outcome())))
    }

    fn rebase<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        range: &'a RebaseRange,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        self.record(
            "rebase.rebase",
            session,
            vec![json!(range)],
            rebase_run_json(o),
            &o.run.call.cancel,
        );
        Box::pin(self.respond("rebase.rebase", || done(sample_outcome())))
    }

    fn reword<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oid: &'a str,
        message: &'a str,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        self.record(
            "rebase.reword",
            session,
            vec![json!(oid), json!(message)],
            rebase_run_json(o),
            &o.run.call.cancel,
        );
        Box::pin(self.respond("rebase.reword", || done(sample_outcome())))
    }

    fn drop_commits<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        self.record(
            "rebase.drop",
            session,
            vec![json!(oids)],
            rebase_run_json(o),
            &o.run.call.cancel,
        );
        Box::pin(self.respond("rebase.drop", || done(sample_outcome())))
    }

    fn cherry_pick<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CherryPickRequest,
    ) -> ServiceFuture<'a, CommandResult<CherryPickResult>> {
        let options = with(
            run_json(&o.run),
            json!({
                "mainline": o.mainline,
                "noCommit": o.no_commit,
                "recordOrigin": o.record_origin,
                "allowEmpty": o.allow_empty,
                "keepRedundant": o.keep_redundant,
            }),
        );
        self.record(
            "cherryPick.pick",
            session,
            vec![json!(oids)],
            options,
            &o.run.call.cancel,
        );
        Box::pin(self.respond("cherryPick.pick", || {
            done(CherryPickResult {
                outcome: sample_outcome(),
                picked: 1,
            })
        }))
    }

    fn cherry_pick_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        oids: &'a [String],
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, RebasePlan> {
        self.record(
            "cherryPick.plan",
            session,
            vec![json!(oids)],
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("cherryPick.plan", sample_plan))
    }

    fn cherry_pick_run_plan<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        plan: &'a RebasePlan,
        o: &'a RebaseRunOptions,
    ) -> ServiceFuture<'a, CommandResult<RewriteOutcome>> {
        self.record(
            "cherryPick.runPlan",
            session,
            vec![plan_json(plan)],
            rebase_run_json(o),
            &o.run.call.cancel,
        );
        Box::pin(self.respond("cherryPick.runPlan", || done(sample_outcome())))
    }

    fn conflicts_list<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictList> {
        self.record(
            "conflicts.list",
            session,
            Vec::new(),
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("conflicts.list", || ConflictList {
            operation: RepositoryOperationState::Merge {
                heads: vec![full_oid('b')],
            },
            entries: vec![sample_conflict()],
            sides: ConflictSides {
                ours: "main".into(),
                theirs: "topic".into(),
            },
        }))
    }

    fn conflict_stages<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        max_bytes: Option<u64>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictStages> {
        let options = with(call_json(o), json!({ "maxBytes": max_bytes }));
        self.record(
            "conflicts.stages",
            session,
            vec![json!(path)],
            options,
            &o.cancel,
        );
        Box::pin(self.respond("conflicts.stages", || {
            let c = sample_conflict();
            ConflictStages {
                path: c.path,
                kind: c.kind,
                entry_type: c.entry_type,
                base: Some(stage("base\n")),
                ours: Some(stage("ours\n")),
                theirs: Some(stage("theirs\n")),
            }
        }))
    }

    fn conflict_parse<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, ConflictFileView> {
        self.record(
            "conflicts.parse",
            session,
            vec![json!(path)],
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("conflicts.parse", parsed_view))
    }

    fn take_side<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        side: ConflictSide,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        self.record(
            "conflicts.takeSide",
            session,
            vec![json!(paths), json!(side)],
            Value::Object(run_json(o)),
            &o.call.cancel,
        );
        Box::pin(self.respond("conflicts.takeSide", resolved))
    }

    fn resolve<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        resolution: &'a ConflictResolution,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        let resolution = match resolution {
            ConflictResolution::Ours => json!({ "kind": "ours" }),
            ConflictResolution::Theirs => json!({ "kind": "theirs" }),
            ConflictResolution::Delete => json!({ "kind": "delete" }),
            ConflictResolution::Text(text) => json!({ "kind": "text", "text": text }),
            ConflictResolution::File(_) => json!({ "kind": "file" }),
        };
        self.record(
            "conflicts.resolve",
            session,
            vec![json!(path), resolution],
            Value::Object(run_json(o)),
            &o.call.cancel,
        );
        Box::pin(self.respond("conflicts.resolve", resolved))
    }

    fn mark_resolved<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        paths: &'a [String],
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<ResolvedResult>> {
        self.record(
            "conflicts.markResolved",
            session,
            vec![json!(paths)],
            Value::Object(run_json(o)),
            &o.call.cancel,
        );
        Box::pin(self.respond("conflicts.markResolved", resolved))
    }

    fn launch_tool<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        path: &'a str,
        tool: &'a MergeToolCommand,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, MergeToolResult> {
        self.record(
            "conflicts.launchTool",
            session,
            vec![json!(path), serde_json::to_value(tool).unwrap()],
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("conflicts.launchTool", || MergeToolResult {
            exit_code: Some(0),
            resolved: true,
        }))
    }

    fn operation_state<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        o: &'a CallOptions,
    ) -> ServiceFuture<'a, OperationBanner> {
        self.record(
            "operation.get",
            session,
            Vec::new(),
            Value::Object(call_json(o)),
            &o.cancel,
        );
        Box::pin(self.respond("operation.get", rebase_banner))
    }

    fn watch_banner(
        &self,
        session: &Arc<RepositorySession>,
        listener: BannerListener,
    ) -> Arc<dyn BannerWatchHandle> {
        let id = session.id.to_string();
        self.inner.calls.lock().unwrap().push(Call {
            method: "operation.watch",
            session: id.clone(),
            args: Vec::new(),
            options: Value::Null,
            cancel: None,
        });
        self.inner.watched.lock().unwrap().push(id.clone());
        let n = self.inner.next.fetch_add(1, Ordering::SeqCst);
        self.inner
            .listeners
            .lock()
            .unwrap()
            .push((n, id, Arc::clone(&listener)));
        listener(&no_banner());
        Arc::new(FakeWatch {
            id: n,
            inner: Arc::clone(&self.inner),
            released: CancellationToken::new(),
        })
    }

    fn continue_operation<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>> {
        self.record(
            "operation.continue",
            session,
            Vec::new(),
            with(run_json(o), json!({ "expect": expect })),
            &o.call.cancel,
        );
        Box::pin(self.respond("operation.continue", || {
            done(SequenceResult {
                status: SequenceStatus::Completed,
                reason: None,
                operation: None,
                conflicts: Vec::new(),
                head: Some(oid('b')),
            })
        }))
    }

    fn skip<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<SequenceResult>> {
        self.record(
            "operation.skip",
            session,
            Vec::new(),
            with(run_json(o), json!({ "expect": expect })),
            &o.call.cancel,
        );
        Box::pin(self.respond("operation.skip", || {
            done(SequenceResult {
                status: SequenceStatus::UpToDate,
                reason: None,
                operation: None,
                conflicts: Vec::new(),
                head: None,
            })
        }))
    }

    fn abort<'a>(
        &'a self,
        session: &'a Arc<RepositorySession>,
        expect: Option<OperationKind>,
        o: &'a RunOptions,
    ) -> ServiceFuture<'a, CommandResult<AbortResult>> {
        self.record(
            "operation.abort",
            session,
            Vec::new(),
            with(run_json(o), json!({ "expect": expect })),
            &o.call.cancel,
        );
        Box::pin(self.respond("operation.abort", || {
            done(AbortResult {
                aborted: OperationKind::Rebase,
                head: Some(oid('a')),
            })
        }))
    }
}

fn resolved() -> CommandResult<ResolvedResult> {
    done(ResolvedResult {
        paths: vec!["a.txt".into()],
        remaining: 0,
    })
}
