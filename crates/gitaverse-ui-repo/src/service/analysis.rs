//! "Analyse with Claude" over the core's `analysis` method group (Rust addition, ADR-0007): the
//! service calls and the mapping of the core's records into the view model's
//! (`gitaverse_ui_model::analysis`).
//!
//! The API key reaches the core only inside the `analysis.key.set` request built here (its
//! parameter deserialises straight into a `Secret` on the other side, and the server never logs
//! parameters); nothing in this module keeps or prints it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gitaverse_api::{DiffSpecParam, ErrorDto, JsonValue, NoParams};
use gitaverse_api_analysis::methods::{
    AnalysisCacheClear, AnalysisCacheCount, AnalysisCachedCommit, AnalysisCachedWip,
    AnalysisCliStatus, AnalysisKeyClear, AnalysisKeySet, AnalysisKeyStatus, AnalysisMarksGet,
    AnalysisMarksSet, AnalysisPrepare, AnalysisPreview, AnalysisRun,
};
use gitaverse_api_analysis::{
    AnalysisCachedCommitParams, AnalysisCachedWipParams, AnalysisKeySetParams,
    AnalysisMarksGetParams, AnalysisMarksSetParams, AnalysisPlanParams, AnalysisPrepareParams,
    AnalysisRunParams, ApiKeyParam,
};
use gitaverse_api_architecture::methods::ArchitectureCacheClear;
use gitaverse_api_productivity::methods::{SettingsGet, SettingsSet};
use gitaverse_api_productivity::{SettingsGetParams, SettingsSetParams};
use gitaverse_application::analysis as core;
use gitaverse_kernel::{CallOptions, ErrorCode, Secret};
use gitaverse_ports::{BackendLogin, BackendStatus, Effort as CoreEffort, SecretBackend};
use gitaverse_ui_model::analysis::{
    AiRisk, Analysis, AnalysisError, AnalysisErrorKind, AnalysisPlan, AnalysisSettingChange,
    AnalysisSettings, AnalysisTarget, Backend, Catalogue, Chain, ChainStep, Chapter, ChapterKind,
    Claim, CliLogin, CliStatus, Confidence, ConsentAsk, ConsentReason, Cuts, DependentClaim,
    Dropped, Effort, Enabled, Entry, ExcludeReason, ExcludedFile, ImpactMap, KeyBackend, KeySource,
    KeyStatus, Ledger, LineRange, Mark, ModelInfo, Phase, PlannedFile, ReadMode, RemovedPublic,
    Signals, Tour, TourStep, Usage, Verdict,
};
use gitaverse_ui_model::{BridgeResult, FileArea, FileStatus};

use super::{RepoService, bridge_error, lock};

/// The analysis settings (`gitaverse-app-settings`).
pub const ANALYSIS_ENABLED: &str = "analysis.enabled";
/// `analysis.backend`.
pub(super) const ANALYSIS_BACKEND: &str = "analysis.backend";
/// `analysis.model`.
pub const ANALYSIS_MODEL: &str = "analysis.model";
/// `analysis.effort`.
pub const ANALYSIS_EFFORT: &str = "analysis.effort";
/// `analysis.alwaysConfirm`.
pub const ANALYSIS_ALWAYS_CONFIRM: &str = "analysis.alwaysConfirm";
/// `analysis.confirmAboveUsd`.
pub const ANALYSIS_CONFIRM_ABOVE_USD: &str = "analysis.confirmAboveUsd";

/// Plans whose target the service remembers between `prepare` and `run`.
const PLAN_TARGETS: usize = 16;

fn a(s: &str) -> Arc<str> {
    Arc::from(s)
}

fn ids(v: &[String]) -> Vec<Arc<str>> {
    v.iter().map(|s| a(s)).collect()
}

// ------------------------------------------------------------------ mapping

/// The view's effort of the core's.
pub fn effort_of(e: CoreEffort) -> Effort {
    Effort::parse(e.as_str()).unwrap_or_default()
}

/// The view's backend of the core's.
pub(super) fn backend_of(b: core::AnalysisBackend) -> Backend {
    match b {
        core::AnalysisBackend::ClaudeCode => Backend::ClaudeCode,
        core::AnalysisBackend::ApiKey => Backend::ApiKey,
    }
}

/// The view's Claude Code CLI status of the core's.
pub(super) fn cli_status_of(s: &BackendStatus) -> CliStatus {
    match s {
        // The core always wires the CLI backend; "not local" cannot describe it.
        BackendStatus::NotLocal => CliStatus::Unchecked,
        BackendStatus::NotFound => CliStatus::NotFound,
        BackendStatus::Found {
            version,
            login,
            auth_method,
        } => CliStatus::Found {
            version: version.as_deref().map(a),
            login: match login {
                BackendLogin::LoggedIn => CliLogin::LoggedIn,
                BackendLogin::LoggedOut => CliLogin::LoggedOut,
                BackendLogin::Unknown => CliLogin::Unknown,
            },
            auth_method: auth_method.as_deref().map(a),
        },
    }
}

/// The view's phase of the core's.
pub fn phase_of(p: core::Phase) -> Phase {
    match p {
        core::Phase::Collecting => Phase::Collecting,
        core::Phase::Evidence => Phase::Evidence,
        core::Phase::Dependents => Phase::Dependents,
        core::Phase::Scanning => Phase::Scanning,
        core::Phase::Counting => Phase::Counting,
        core::Phase::Waiting => Phase::Waiting,
        core::Phase::Validating => Phase::Validating,
        core::Phase::Done => Phase::Done,
    }
}

fn mark_of(m: core::Mark) -> Mark {
    match m {
        core::Mark::None => Mark::None,
        core::Mark::LooksRight => Mark::LooksRight,
        core::Mark::OpenIssue => Mark::OpenIssue,
    }
}

fn core_mark(m: Mark) -> core::Mark {
    match m {
        Mark::None => core::Mark::None,
        Mark::LooksRight => core::Mark::LooksRight,
        Mark::OpenIssue => core::Mark::OpenIssue,
    }
}

fn status_of(s: &str) -> FileStatus {
    match s {
        "added" => FileStatus::Added,
        "deleted" => FileStatus::Deleted,
        "renamed" => FileStatus::Renamed,
        "copied" => FileStatus::Copied,
        _ => FileStatus::Modified,
    }
}

fn span(s: core::LineSpan) -> LineRange {
    LineRange::new(s.start, s.lines)
}

fn confidence_of(c: core::EvidenceConfidence) -> Confidence {
    match c {
        core::EvidenceConfidence::Exact => Confidence::Exact,
        core::EvidenceConfidence::Heuristic => Confidence::Heuristic,
        core::EvidenceConfidence::Guess => Confidence::Guess,
    }
}

/// The view's key status of the core's (never the key).
pub fn key_status_of(k: &core::KeyStatus) -> KeyStatus {
    KeyStatus {
        source: match k.source {
            core::KeySource::Env => KeySource::Env,
            core::KeySource::Stored => KeySource::Stored,
            core::KeySource::None => KeySource::None,
        },
        backend: match &k.backend {
            SecretBackend::Keychain { name } => KeyBackend::Keychain(a(name)),
            SecretBackend::Unavailable { reason } => KeyBackend::Unavailable(a(reason)),
        },
    }
}

fn cuts_of(c: &core::Cuts) -> Cuts {
    Cuts {
        parsed: c.parsed,
        heuristic: c.heuristic,
        fallback: c.fallback,
        evidence_skipped: c.evidence_skipped.clone(),
        symbols_truncated: c.symbols_truncated,
        links_truncated: c.links_truncated,
        evidence_bytes_truncated: c.evidence_bytes_truncated,
        dependents_files_capped: c.dependents_files_capped,
        dependents_bytes_capped: c.dependents_bytes_capped,
        dependents_ids_capped: c.dependents_ids_capped,
        too_large: c.too_large.clone(),
        over_budget: c.over_budget.clone(),
    }
}

pub(super) fn reason_of(r: core::ExcludeReason) -> ExcludeReason {
    match r {
        core::ExcludeReason::Binary => ExcludeReason::Binary,
        core::ExcludeReason::Ignored => ExcludeReason::Ignored,
        core::ExcludeReason::SecretPath => ExcludeReason::SecretPath,
        core::ExcludeReason::SecretContent => ExcludeReason::SecretContent,
        core::ExcludeReason::Submodule => ExcludeReason::Submodule,
        core::ExcludeReason::TooLarge => ExcludeReason::TooLarge,
        core::ExcludeReason::Generated => ExcludeReason::Generated,
        core::ExcludeReason::UserExcluded => ExcludeReason::UserExcluded,
        core::ExcludeReason::OverBudget => ExcludeReason::OverBudget,
    }
}

pub(super) fn consent_of(c: &core::ConsentNeed) -> ConsentAsk {
    match c {
        core::ConsentNeed::NotNeeded => ConsentAsk::default(),
        core::ConsentNeed::Required { reasons, new_paths } => ConsentAsk {
            reasons: reasons
                .iter()
                .map(|r| match r {
                    core::ConsentReason::First => ConsentReason::First,
                    core::ConsentReason::PromptChanged => ConsentReason::PromptChanged,
                    core::ConsentReason::ModelChanged => ConsentReason::ModelChanged,
                    core::ConsentReason::EffortChanged => ConsentReason::EffortChanged,
                    core::ConsentReason::BytesDoubled => ConsentReason::BytesDoubled,
                    core::ConsentReason::OverThreshold => ConsentReason::OverThreshold,
                    core::ConsentReason::UnknownCost => ConsentReason::UnknownCost,
                    core::ConsentReason::AlwaysConfirm => ConsentReason::AlwaysConfirm,
                    core::ConsentReason::BackendChanged => ConsentReason::BackendChanged,
                    core::ConsentReason::EveryRequest => ConsentReason::EveryRequest,
                })
                .collect(),
            new_paths: *new_paths,
        },
    }
}

/// The view's planned file of the core's.
pub(super) fn planned_of(f: &core::PlannedFile) -> PlannedFile {
    PlannedFile {
        path: Arc::clone(&f.path),
        bytes: f.bytes,
        est_tokens: f.est_tokens,
        layer: Arc::clone(&f.layer),
    }
}

/// The view's excluded file of the core's: the secret rule and line stay, never the text.
pub(super) fn excluded_of(x: &core::Excluded) -> ExcludedFile {
    ExcludedFile {
        path: Arc::clone(&x.path),
        reason: reason_of(x.reason),
        rule: x.detail.as_ref().map(|d| a(&d.rule)),
        line: x.detail.as_ref().and_then(|d| d.line),
        overridable: x.overridable,
    }
}

/// The view's estimated cost range of the core's.
pub(super) fn cost_range_of(c: &core::CostEstimate) -> Option<(f64, f64)> {
    match (c.low_usd, c.high_usd) {
        (Some(lo), Some(hi)) => Some((lo, hi)),
        _ => None,
    }
}

/// The view's availability of the core's.
pub(super) fn enabled_of(e: core::Enabled) -> Enabled {
    match e {
        core::Enabled::On => Enabled::On,
        core::Enabled::OffGlobal => Enabled::OffGlobal,
        core::Enabled::OffRepo => Enabled::OffRepo,
    }
}

/// The view's plan of the core's, for `target`.
pub fn plan_of(p: &core::AnalysisPlan, target: AnalysisTarget) -> AnalysisPlan {
    AnalysisPlan {
        plan_id: a(&p.plan_id),
        target,
        included: p.included.iter().map(planned_of).collect(),
        excluded: p.excluded.iter().map(excluded_of).collect(),
        bytes: p.bytes,
        est_input_tokens: p.est_input_tokens,
        est_output_tokens: p.est_output_tokens,
        est_cost_usd: cost_range_of(&p.est_cost),
        model: a(&p.model),
        effort: effort_of(p.effort),
        max_tokens: p.max_tokens,
        backend: backend_of(p.backend),
        budget_usd: p.budget_usd,
        consent: consent_of(&p.consent),
        enabled: enabled_of(p.enabled),
        key: p.key.as_ref().map(key_status_of),
        cached: p.cached,
        cuts: cuts_of(&p.cuts),
    }
}

fn entry_of(e: &core::CatalogueEntry) -> Entry {
    match e {
        core::CatalogueEntry::File {
            id,
            path,
            status,
            layer,
            add,
            del,
        } => Entry::File {
            id: a(id),
            path: Arc::clone(path),
            status: status_of(status),
            layer: Arc::clone(layer),
            add: *add,
            del: *del,
        },
        core::CatalogueEntry::Hunk {
            id,
            file,
            path,
            index,
            old,
            new,
            pure_deletion,
        } => Entry::Hunk {
            id: a(id),
            file: a(file),
            path: Arc::clone(path),
            index: *index,
            old: span(*old),
            new: span(*new),
            pure_deletion: *pure_deletion,
        },
        core::CatalogueEntry::Symbol {
            id,
            file,
            path,
            name,
            kind,
            change,
            public,
            old,
            new,
            confidence,
        } => Entry::Symbol {
            id: a(id),
            file: a(file),
            path: Arc::clone(path),
            name: Arc::clone(name),
            kind: a(kind),
            change: a(change),
            public: *public,
            old: old.map(span),
            new: new.map(span),
            confidence: confidence_of(*confidence),
        },
        core::CatalogueEntry::Link {
            id,
            from,
            to,
            kind,
            path,
            line,
            confidence,
        } => Entry::Link {
            id: a(id),
            from: a(from),
            to: a(to),
            kind: a(kind),
            path: Arc::clone(path),
            line: *line,
            confidence: confidence_of(*confidence),
        },
        core::CatalogueEntry::Dependent {
            id,
            symbol,
            path,
            line,
            label,
            strength,
        } => Entry::Dependent {
            id: a(id),
            symbol: a(symbol),
            path: Arc::clone(path),
            line: *line,
            label: Arc::clone(label),
            strength: a(strength),
        },
    }
}

fn claim_of(c: &core::Claim) -> Claim {
    Claim {
        claim_id: a(&c.claim_id),
        title: a(&c.title),
        detail: a(&c.detail),
        extra: a(&c.extra),
        evidence: ids(&c.evidence),
    }
}

fn claims(v: &[core::Claim]) -> Vec<Claim> {
    v.iter().map(claim_of).collect()
}

/// The view's analysis of the core's result, made for `target`.
pub fn analysis_of(r: &core::AnalysisResult, target: AnalysisTarget) -> Analysis {
    let v = &r.verdict;
    Analysis {
        target,
        result_key: a(&r.result_key),
        model: ModelInfo {
            requested: a(&r.requested_model),
            served: a(&r.served_model),
            fallback_used: r.fallback_used,
            effort: effort_of(r.effort),
        },
        verdict: Verdict {
            summary: a(&v.summary),
            ai_risk: match v.ai_risk {
                core::AiRisk::Low => AiRisk::Low,
                core::AiRisk::Medium => AiRisk::Medium,
                core::AiRisk::High => AiRisk::High,
                core::AiRisk::Unknown => AiRisk::Unknown,
            },
            evidence: ids(&v.evidence),
            signals: Signals {
                removed_public: v.signals.removed_public,
                uncovered_hunks: v.signals.uncovered_hunks,
                approximate_permille: v.signals.approximate_permille,
                candidates: v.signals.candidates,
            },
        },
        impact: ImpactMap {
            dependents: r
                .impact
                .dependents
                .iter()
                .map(|d| DependentClaim {
                    claim_id: a(&d.claim_id),
                    id: a(&d.id),
                    why: a(&d.why),
                    evidence: ids(&d.evidence),
                })
                .collect(),
            chains: r
                .impact
                .chains
                .iter()
                .map(|c| Chain {
                    claim_id: a(&c.claim_id),
                    title: a(&c.title),
                    steps: c
                        .steps
                        .iter()
                        .map(|s| ChainStep {
                            text: a(&s.text),
                            evidence: ids(&s.evidence),
                        })
                        .collect(),
                })
                .collect(),
        },
        ledger: Ledger {
            gained: claims(&r.ledger.gained),
            lost: claims(&r.ledger.lost),
            changed: claims(&r.ledger.changed),
            needs_review: claims(&r.ledger.needs_review),
            removed_public: r
                .ledger
                .removed_public
                .iter()
                .map(|p| RemovedPublic {
                    symbol: a(&p.symbol),
                    name: Arc::clone(&p.name),
                    path: Arc::clone(&p.path),
                    mentioned: p.mentioned,
                })
                .collect(),
        },
        tour: Tour {
            chapters: r
                .tour
                .chapters
                .iter()
                .map(|c| Chapter {
                    kind: match c.kind {
                        core::ChapterKind::Contracts => ChapterKind::Contracts,
                        core::ChapterKind::Core => ChapterKind::Core,
                        core::ChapterKind::Store => ChapterKind::Store,
                        core::ChapterKind::Ui => ChapterKind::Ui,
                        core::ChapterKind::Tests => ChapterKind::Tests,
                        core::ChapterKind::Docs => ChapterKind::Docs,
                        core::ChapterKind::Other => ChapterKind::Other,
                    },
                    title: a(&c.title),
                    mode: match c.mode {
                        core::ReadMode::Read => ReadMode::Read,
                        core::ReadMode::Skim => ReadMode::Skim,
                        core::ReadMode::Skip => ReadMode::Skip,
                    },
                    steps: c
                        .steps
                        .iter()
                        .map(|s| TourStep {
                            hunk: a(&s.hunk),
                            line_start: s.line_start,
                            line_end: s.line_end,
                            note: a(&s.note),
                            question: a(&s.question),
                            evidence: ids(&s.evidence),
                        })
                        .collect(),
                })
                .collect(),
            uncovered: ids(&r.tour.uncovered),
        },
        dropped: Dropped {
            impact: r.dropped.impact,
            ledger: r.dropped.ledger,
            tour: r.dropped.tour,
            verdict: r.dropped.verdict,
        },
        truncated_text: r.truncated_text,
        usage: Usage {
            input: r.usage.input,
            output: r.usage.output,
            cache_creation: r.usage.cache_creation,
            cache_read: r.usage.cache_read,
        },
        exact_input_tokens: r.exact_input_tokens,
        cost_usd: r.cost_usd,
        backend: backend_of(r.backend),
        cost_reported: r.cost_reported,
        created_at_ms: r.created_at_ms,
        cuts: cuts_of(&r.cuts),
        catalogue: Catalogue::new(r.catalogue.iter().map(entry_of).collect()),
    }
}

/// The view's analysis failure of a core error: the `analysis` reason and the facts of a
/// charged failure (usage, cost in micro-dollars, refusal category, `maybeCharged`, the secret
/// rule's source and name).
pub fn analysis_error(e: &ErrorDto) -> AnalysisError {
    let get = |k: &str| e.details.get(k).cloned().map(JsonValue::from);
    let text = |k: &str| get(k).and_then(|v| v.as_str().map(str::to_owned));
    let reason = text(core::errors::REASON);
    let maybe_charged = get("maybeCharged").and_then(|v| json_bool(&v)) == Some(true);
    let kind = match reason.as_deref() {
        Some(r) => AnalysisErrorKind::of_reason(r),
        None if e.code == ErrorCode::Cancelled => AnalysisErrorKind::Cancelled,
        None if matches!(e.code, ErrorCode::Io | ErrorCode::Timeout) || maybe_charged => {
            AnalysisErrorKind::Unreachable
        }
        None => AnalysisErrorKind::Other,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "token counts are non-negative integers far below 2^53"
    )]
    let usage = get("usage")
        .filter(|u| matches!(u, JsonValue::Object(_)))
        .map(|u| {
            let n = |k: &str| u.get(k).and_then(JsonValue::as_f64).unwrap_or(0.0).max(0.0) as u64;
            Usage {
                input: n("input"),
                output: n("output"),
                cache_creation: n("cacheCreation"),
                cache_read: n("cacheRead"),
            }
        });
    let cost_usd = get("costMicroUsd")
        .and_then(|v| v.as_f64())
        .map(|m| m / 1_000_000.0);
    AnalysisError {
        kind: Some(kind),
        message: bridge_error(e).message,
        usage,
        cost_usd,
        category: text("category"),
        maybe_charged,
        source: text("source"),
        rule: text("rule"),
    }
}

fn json_bool(v: &JsonValue) -> Option<bool> {
    match v {
        JsonValue::Bool(b) => Some(*b),
        _ => None,
    }
}

fn spec_of(target: &AnalysisTarget) -> DiffSpecParam {
    match target {
        AnalysisTarget::Commit(oid) => DiffSpecParam::Commit {
            oid: oid.clone(),
            parent: None,
        },
        AnalysisTarget::Wip(FileArea::Staged) => DiffSpecParam::Index {},
        AnalysisTarget::Wip(FileArea::Unstaged) => DiffSpecParam::Worktree {},
    }
}

fn area_name(area: FileArea) -> &'static str {
    match area {
        FileArea::Staged => "staged",
        FileArea::Unstaged => "unstaged",
    }
}

/// Remembers which target each recent plan is for (a run's result is tagged with it).
#[derive(Debug, Default)]
pub(super) struct PlanTargets {
    order: Vec<String>,
    targets: HashMap<String, AnalysisTarget>,
}

impl PlanTargets {
    fn insert(&mut self, plan_id: &str, target: AnalysisTarget) {
        self.order.retain(|p| p != plan_id);
        self.order.push(plan_id.to_owned());
        self.targets.insert(plan_id.to_owned(), target);
        while self.order.len() > PLAN_TARGETS {
            let old = self.order.remove(0);
            self.targets.remove(&old);
        }
    }

    fn get(&self, plan_id: &str) -> Option<AnalysisTarget> {
        self.targets.get(plan_id).cloned()
    }
}

impl RepoService {
    /// `analysis.prepare`: what would be sent for `target` and what it may cost (local).
    ///
    /// # Errors
    ///
    /// The core's failure as an [`AnalysisError`] (disabled, a secret in the prompt, ...).
    pub async fn analysis_prepare(
        &self,
        repo_id: &str,
        target: AnalysisTarget,
        toggled: Vec<String>,
        probe: Option<String>,
        o: &CallOptions,
    ) -> Result<AnalysisPlan, AnalysisError> {
        let s = self.scoped(Some(repo_id), o);
        let plan = self
            .client
            .call::<AnalysisPrepare>(
                AnalysisPrepareParams {
                    repo_id: repo_id.to_owned(),
                    spec: spec_of(&target),
                    excluded: toggled,
                    probe,
                },
                &s.opts,
            )
            .await
            .map_err(|e| analysis_error(&e))?;
        lock(&self.plan_targets).insert(&plan.plan_id, target.clone());
        Ok(plan_of(&plan, target))
    }

    /// `analysis.preview`: the exact prompt of a prepared plan (local).
    ///
    /// # Errors
    ///
    /// The core's error when the plan expired.
    pub async fn analysis_preview(&self, plan_id: &str, o: &CallOptions) -> BridgeResult<Arc<str>> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisPreview>(
                AnalysisPlanParams {
                    plan_id: plan_id.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(|r| Arc::from(r.text.as_str()))
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.run`: sends a prepared plan; `accept` records the consent.
    ///
    /// # Errors
    ///
    /// The core's failure as an [`AnalysisError`] (consent required, cut off, refused, ...).
    pub async fn analysis_run(
        &self,
        repo_id: &str,
        plan_id: &str,
        accept: bool,
        o: &CallOptions,
    ) -> Result<Analysis, AnalysisError> {
        let target = lock(&self.plan_targets).get(plan_id).ok_or_else(|| {
            AnalysisError::new(
                AnalysisErrorKind::PlanExpired,
                "The prepared analysis expired; review what will be sent again.",
            )
        })?;
        let s = self.scoped(Some(repo_id), o);
        let result = self
            .client
            .call::<AnalysisRun>(
                AnalysisRunParams {
                    repo_id: repo_id.to_owned(),
                    plan_id: plan_id.to_owned(),
                    accept_consent: accept,
                },
                &s.opts,
            )
            .await
            .map_err(|e| analysis_error(&e))?;
        Ok(analysis_of(&result, target))
    }

    /// `analysis.cached.commit`: a commit's cached result (no git work).
    ///
    /// # Errors
    ///
    /// The core's error when the cache cannot be read.
    pub async fn analysis_cached_commit(
        &self,
        repo_id: &str,
        oid: &str,
        o: &CallOptions,
    ) -> BridgeResult<Option<Analysis>> {
        let s = self.scoped(Some(repo_id), o);
        self.client
            .call::<AnalysisCachedCommit>(
                AnalysisCachedCommitParams {
                    repo_id: repo_id.to_owned(),
                    oid: oid.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(|r| r.map(|r| analysis_of(&r, AnalysisTarget::Commit(oid.to_owned()))))
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.cached.wip`: a working-copy area's cached result for `probe`.
    ///
    /// # Errors
    ///
    /// The core's error when the cache cannot be read.
    pub async fn analysis_cached_wip(
        &self,
        repo_id: &str,
        area: FileArea,
        probe: &str,
        o: &CallOptions,
    ) -> BridgeResult<Option<Analysis>> {
        let s = self.scoped(Some(repo_id), o);
        self.client
            .call::<AnalysisCachedWip>(
                AnalysisCachedWipParams {
                    repo_id: repo_id.to_owned(),
                    area: area_name(area).to_owned(),
                    probe: probe.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(|r| r.map(|r| analysis_of(&r, AnalysisTarget::Wip(area))))
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.cli.status`: the Claude Code CLI's status (runs `claude --version` and
    /// `claude auth status` in the core; no prompt is sent).
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_cli_status(&self, o: &CallOptions) -> BridgeResult<CliStatus> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisCliStatus>(NoParams {}, &s.opts)
            .await
            .map(|st| cli_status_of(&st))
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.key.status`: where the key comes from (never the key).
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_key_status(&self, o: &CallOptions) -> BridgeResult<KeyStatus> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisKeyStatus>(NoParams {}, &s.opts)
            .await
            .map(|k| key_status_of(&k))
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.key.set`: stores the key in the keychain. The key is serialised only into the
    /// request built here.
    ///
    /// # Errors
    ///
    /// The core's error (no keychain, an invalid key); it never repeats the key.
    pub async fn analysis_set_key(&self, key: Secret, o: &CallOptions) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisKeySet>(
                AnalysisKeySetParams {
                    key: ApiKeyParam(key),
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.key.clear`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_clear_key(&self, o: &CallOptions) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisKeyClear>(NoParams {}, &s.opts)
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.marks.set`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_set_mark(
        &self,
        repo_id: &str,
        result_key: &str,
        claim_id: &str,
        mark: Mark,
        o: &CallOptions,
    ) -> BridgeResult<()> {
        let s = self.scoped(Some(repo_id), o);
        self.client
            .call::<AnalysisMarksSet>(
                AnalysisMarksSetParams {
                    repo_id: repo_id.to_owned(),
                    result_key: result_key.to_owned(),
                    claim_id: claim_id.to_owned(),
                    mark: core_mark(mark),
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.marks.get`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_marks(
        &self,
        repo_id: &str,
        result_key: &str,
        o: &CallOptions,
    ) -> BridgeResult<BTreeMap<String, Mark>> {
        let s = self.scoped(Some(repo_id), o);
        self.client
            .call::<AnalysisMarksGet>(
                AnalysisMarksGetParams {
                    repo_id: repo_id.to_owned(),
                    result_key: result_key.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(|m| m.into_iter().map(|(k, v)| (k, mark_of(v))).collect())
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.cache.count`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_cache_count(&self, o: &CallOptions) -> BridgeResult<u64> {
        let s = self.scoped(None, o);
        self.client
            .call::<AnalysisCacheCount>(NoParams {}, &s.opts)
            .await
            .map(|r| r.count)
            .map_err(|e| bridge_error(&e))
    }

    /// `analysis.cache.clear`.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn analysis_clear_cache(&self, o: &CallOptions) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        let cleared = self
            .client
            .call::<AnalysisCacheClear>(NoParams {}, &s.opts)
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e));
        // The architecture caches (the model at a commit) go with it; a failure here is logged and
        // does not fail the clearing of the analysis cache.
        if let Err(e) = self
            .client
            .call::<ArchitectureCacheClear>(NoParams {}, &s.opts)
            .await
        {
            tracing::warn!(
                code = e.code.as_str(),
                "ui.repo.architectureCacheNotCleared"
            );
        }
        cleared
    }

    async fn setting(
        &self,
        key: &str,
        repo_id: Option<&str>,
        o: &CallOptions,
    ) -> Option<JsonValue> {
        let s = self.scoped(repo_id, o);
        self.client
            .call::<SettingsGet>(
                SettingsGetParams {
                    key: key.to_owned(),
                    repo_id: repo_id.map(str::to_owned),
                },
                &s.opts,
            )
            .await
            .map(|e| e.value)
            .map_err(|e| tracing::debug!(code = e.code.as_str(), key, "ui.repo.settingUnread"))
            .ok()
    }

    /// The analysis settings, with `repo_id`'s value of `analysis.enabled`; a setting that
    /// cannot be read keeps its default.
    pub async fn analysis_settings(
        &self,
        repo_id: Option<&str>,
        o: &CallOptions,
    ) -> AnalysisSettings {
        let mut out = AnalysisSettings::default();
        if let Some(v) = self
            .setting(ANALYSIS_ENABLED, None, o)
            .await
            .and_then(|v| json_bool(&v))
        {
            out.enabled_global = v;
        }
        if let Some(repo) = repo_id {
            out.enabled_repo = self
                .setting(ANALYSIS_ENABLED, Some(repo), o)
                .await
                .and_then(|v| json_bool(&v));
        }
        if let Some(v) = self.setting(ANALYSIS_BACKEND, None, o).await
            && let Some(b) = v.as_str().and_then(Backend::parse)
        {
            out.backend = b;
        }
        if let Some(v) = self.setting(ANALYSIS_MODEL, None, o).await
            && let Some(m) = v.as_str()
        {
            out.model = Arc::from(m);
        }
        if let Some(v) = self.setting(ANALYSIS_EFFORT, None, o).await
            && let Some(e) = v.as_str().and_then(Effort::parse)
        {
            out.effort = e;
        }
        if let Some(v) = self
            .setting(ANALYSIS_ALWAYS_CONFIRM, None, o)
            .await
            .and_then(|v| json_bool(&v))
        {
            out.always_confirm = v;
        }
        if let Some(v) = self
            .setting(ANALYSIS_CONFIRM_ABOVE_USD, None, o)
            .await
            .and_then(|v| v.as_f64())
        {
            out.confirm_above_usd = v;
        }
        out
    }

    /// Saves one analysis setting; `EnabledRepo` writes `repo_id`'s override.
    ///
    /// # Errors
    ///
    /// The core's error when the value is refused or cannot be saved.
    pub async fn set_analysis_setting(
        &self,
        repo_id: Option<&str>,
        change: &AnalysisSettingChange,
        o: &CallOptions,
    ) -> BridgeResult<()> {
        let (key, value, repo) = match change {
            AnalysisSettingChange::EnabledGlobal(on) => {
                (ANALYSIS_ENABLED, JsonValue::Bool(*on), None)
            }
            AnalysisSettingChange::EnabledRepo(on) => {
                let Some(repo) = repo_id else {
                    return Err(crate::bridge::unavailable(
                        "Open a repository to turn analysis on or off for it.",
                    ));
                };
                (ANALYSIS_ENABLED, JsonValue::Bool(*on), Some(repo))
            }
            AnalysisSettingChange::Backend(b) => {
                (ANALYSIS_BACKEND, JsonValue::from(b.as_str()), None)
            }
            AnalysisSettingChange::Model(m) => (ANALYSIS_MODEL, JsonValue::from(m.as_str()), None),
            AnalysisSettingChange::Effort(e) => {
                (ANALYSIS_EFFORT, JsonValue::from(e.as_str()), None)
            }
            AnalysisSettingChange::AlwaysConfirm(on) => {
                (ANALYSIS_ALWAYS_CONFIRM, JsonValue::Bool(*on), None)
            }
            AnalysisSettingChange::ConfirmAboveUsd(v) => {
                (ANALYSIS_CONFIRM_ABOVE_USD, JsonValue::Number(*v), None)
            }
        };
        let s = self.scoped(repo, o);
        self.client
            .call::<SettingsSet>(
                SettingsSetParams {
                    key: key.to_owned(),
                    value: Some(value),
                    repo_id: repo.map(str::to_owned),
                },
                &s.opts,
            )
            .await
            .map(|_| ())
            .map_err(|e| bridge_error(&e))
    }
}

#[cfg(test)]
mod tests;
