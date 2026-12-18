//! Flows with Claude (ADR-0009, "Flows with Claude"; design §9): the 2 to 4 key runtime flows
//! of a repository, found by a language model from the model's catalogue and evidence windows,
//! and verified against the model.
//!
//! The trust model is "Analyse with Claude"'s (ADR-0007): [`prepare_flows`] and
//! [`preview_flows`] are local; [`run_flows`] sends the prompt that was previewed, once, after
//! consent, through the [`ModelGateway`] of `gitaverse-app-analysis` (the backends, the key and
//! the error mapping), with its cost estimate and spending cap. Unlike the analysis, flows ask
//! before every request that sends (ADR-0009): a recorded consent only keeps the reasons; only
//! an answer from the cache, which sends nothing, needs no consent. Flows are offered
//! for git repositories only (only git says which files are ignored), and the two
//! `analysis.enabled` switches turn them off before anything else is done.
//!
//! - [`windows`](mod@windows): which lines of which files go.
//! - [`prompt`](mod@prompt): the stable system blocks, the fenced data, the secret choke point.
//! - [`validate`](mod@validate): the answer, item by item, against the model.
//! - [`cache`](mod@cache): paid results, by repository and the exact request.
//!
//! [`prepare_flows`]: ArchitectureService::prepare_flows
//! [`preview_flows`]: ArchitectureService::preview_flows
//! [`run_flows`]: ArchitectureService::run_flows

pub(crate) mod cache;
pub(crate) mod prompt;
pub(crate) mod validate;
pub(crate) mod windows;

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_app_analysis::consent::{
    ConsentRecord, SendFacts, consent_document, need_with_version, path_hash,
};
use gitaverse_app_analysis::cost::{
    estimate_cost_for, estimate_input_tokens, estimate_output_tokens, max_tokens_for,
};
use gitaverse_app_analysis::prompt::Rendered;
use gitaverse_app_analysis::{
    AnalysisBackend, AnalysisPlan, AnalysisSettings, ConsentNeed, ConsentReason, CostEstimate,
    Cuts, Enabled, ExcludeDetail, ExcludeReason, Excluded, ModelGateway, Phase, PlannedFile,
    budget_usd, errors, repo_key, sha256_hex,
};
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{GitEngine, ModelRequest, ModelStopReason, ModelUsage};
use serde::{Deserialize, Serialize};

use crate::flows::cache::{FlowsCache, Stored};
use crate::flows::prompt::{Catalogue, render, scan, window_header_bytes};
use crate::flows::validate::verify;
use crate::flows::windows::{Window, select};
use crate::model::{ArchModel, ElementId, Flow, carry_flows};
use crate::paths::check_root;
use crate::service::ArchitectureService;

pub use crate::flows::prompt::{FLOWS_SYSTEM_RULES, FLOWS_SYSTEM_TASK};

/// The version of the flows prompt and its schema: part of the cache key and of the consent
/// record (compared on its own, so a change of the analysis prompt never asks again for flows).
pub const FLOWS_PROMPT_VERSION: u32 = 1;

/// The output schema of a flows request.
pub const FLOWS_SCHEMA: &str = include_str!("schema.json");

/// The prefix of the consent documents of flows (`architecture-consent/<repository key>`).
pub(crate) const CONSENT_PREFIX: &str = "architecture-consent";

/// Prepared prompts kept for `run_flows`.
pub(crate) const MAX_PLANS: usize = 8;

/// The smallest prefix the API caches (tokens, default model).
const MIN_CACHEABLE_TOKENS: u64 = 512;

/// The rule named in the detail of a window left out to fit the input token limit.
pub(crate) const OVER_BUDGET_RULE: &str = "over-budget";

/// A window of a flows plan: its id in the prompt, its file and its lines.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRef {
    /// `W1`, `W2`, ...
    pub id: String,
    /// The repository-relative path.
    pub path: String,
    /// The first line (1-based).
    pub start: u32,
    /// How many lines.
    pub lines: u32,
    /// True when the window spans line 1 to the file's last line: the whole file goes (a
    /// short file within the context lines of what was found).
    #[serde(default)]
    pub whole_file: bool,
}

/// What [`prepare_flows`](ArchitectureService::prepare_flows) shows before anything is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowsPlan {
    /// The plan in the analysis' terms: the files that go (with the bytes of their windows),
    /// the files never sent and why, the estimate, the consent and the key. A window left out
    /// to fit the token limit is an `overBudget` entry whose detail names its first line.
    pub plan: AnalysisPlan,
    /// The windows that go, in prompt order.
    pub windows: Vec<WindowRef>,
    /// Files the model cites that are missing, behind a symbolic link or outside the working
    /// folder, sorted: they give no window.
    pub unreadable: Vec<String>,
}

/// What a flows answer lost to verification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowsDropped {
    /// Steps and branches dropped (unknown or unsuitable citations, no joining relation, no
    /// container, past the limits).
    pub steps: u32,
    /// Flows dropped (fewer than two kept steps, an unknown kind, past the fourth).
    pub flows: u32,
    /// Container descriptions dropped.
    pub descriptions: u32,
}

/// The verified flows of a repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowsResult {
    /// The flows, origin `model`, each step with the evidence of its citations.
    pub flows: Vec<Flow>,
    /// One-sentence descriptions of containers.
    pub descriptions: Vec<(ElementId, String)>,
    /// What verification dropped.
    pub dropped: FlowsDropped,
    /// One line per flow about money, authentication or a webhook that cites no failure or
    /// retry handling: its title and "No failure or retry handling was cited for this flow."
    /// (the flow's own note says it too).
    pub notes: Vec<String>,
    /// Token counts.
    pub usage: ModelUsage,
    /// The cost in dollars; `None` for an unknown price.
    pub cost_usd: Option<f64>,
    /// The backend reported the cost (the Claude Code CLI) rather than the price table.
    pub cost_reported: bool,
    /// The model that answered.
    pub served_model: String,
    /// The backend that sent it.
    pub backend: AnalysisBackend,
    /// The cache key of the request.
    pub result_key: String,
}

/// The newest flows result of a repository, checked against the current model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedFlows {
    /// The result, without the flows whose parts no longer exist.
    pub result: FlowsResult,
    /// When it was made (ms since the epoch).
    pub made_at_ms: i64,
    /// Flows left out because parts of them no longer exist.
    pub left_out: u32,
}

/// A prepared prompt and everything `run_flows` needs.
struct Prepared {
    plan: AnalysisPlan,
    repo: RepoId,
    repo_key: String,
    settings: AnalysisSettings,
    catalogue: Catalogue,
    rendered: Rendered,
    result_key: String,
}

/// The state of the flows: prepared plans, runs in flight and the cache.
pub(crate) struct FlowsState {
    plans: Mutex<VecDeque<(String, Arc<Prepared>)>>,
    in_flight: Mutex<HashSet<String>>,
    pub(crate) cache: FlowsCache,
}

impl FlowsState {
    /// No plans, nothing in flight, the cache in `documents`.
    pub(crate) fn new(documents: Arc<dyn gitaverse_ports::DocumentStorePort>) -> Self {
        Self {
            plans: Mutex::new(VecDeque::new()),
            in_flight: Mutex::new(HashSet::new()),
            cache: FlowsCache::new(documents),
        }
    }
}

/// Removes the key from the in-flight set when the run ends, however it ends.
struct FlightGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for FlightGuard<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// The consent of a flows request that sends: what the record asks, or, when the record
/// would let it through, [`ConsentReason::EveryRequest`], because flows ask before every
/// request (ADR-0009). `new_paths` counts the included paths the record does not list.
fn every_request(record: Option<&ConsentRecord>, paths: &[&str], need: ConsentNeed) -> ConsentNeed {
    match need {
        ConsentNeed::NotNeeded => ConsentNeed::Required {
            reasons: vec![ConsentReason::EveryRequest],
            new_paths: record.map_or(0, |r| {
                u32::try_from(
                    paths
                        .iter()
                        .filter(|p| r.paths.binary_search(&path_hash(p)).is_err())
                        .count(),
                )
                .unwrap_or(u32::MAX)
            }),
        },
        required @ ConsentNeed::Required { .. } => required,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn micro_usd(dollars: f64) -> u64 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a non-negative cap of at most a few hundred dollars, in micro-dollars"
    )]
    let micro = (dollars.max(0.0) * 1_000_000.0).ceil() as u64;
    micro
}

fn schema_bytes() -> u64 {
    u64::try_from(FLOWS_SCHEMA.len()).unwrap_or(u64::MAX)
}

/// The refusal of a repository without a working folder.
fn bare() -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new(
            "architecture.bare",
            "A bare repository has no working folder.",
        ),
    )
}

/// The cache key of a request: the repository, the exact prompt (without its random fence id),
/// the model, the effort, the backend and the prompt version.
fn result_key(rk: &str, rendered: &Rendered, s: &AnalysisSettings) -> String {
    let mut prompt = String::new();
    for b in &rendered.system {
        prompt.push_str(&b.text);
        prompt.push('\n');
    }
    prompt.push_str(&rendered.payload_identity);
    for b in rendered.user.iter().skip(1) {
        prompt.push('\n');
        prompt.push_str(&b.text);
    }
    let text = format!(
        "{rk}|{}|{}|{}|{}|{FLOWS_PROMPT_VERSION}",
        sha256_hex(prompt.as_bytes()),
        s.model,
        s.effort.as_str(),
        s.backend.as_str(),
    );
    sha256_hex(text.as_bytes())
}

impl ArchitectureService {
    fn gateway(&self) -> Option<&Arc<ModelGateway>> {
        self.deps.gateway.as_ref()
    }

    /// The repository, its worktree and its analysis settings, refused when flows are off.
    fn flows_repo(
        &self,
        repo: &RepoId,
    ) -> Result<(RepositoryInfo, GitEngine, String, AnalysisSettings)> {
        let (info, engine) = self.resolve(repo)?;
        let Some(worktree) = info.worktree.as_ref().map(|w| w.as_str().to_owned()) else {
            return Err(bare());
        };
        let settings = self.deps.analysis_settings.read(&worktree);
        if !settings.enabled_global {
            return Err(errors::disabled(false));
        }
        if !settings.enabled_repo {
            return Err(errors::disabled(true));
        }
        if self.gateway().is_none() {
            return Err(errors::disabled(false));
        }
        Ok((info, engine, worktree, settings))
    }

    fn fence_hex(&self) -> String {
        let bytes = self.deps.random.bytes(16).unwrap_or_else(|_| {
            // No randomness: a time-based id still differs per call.
            self.now_ms().to_be_bytes().repeat(2)
        });
        hex(&bytes)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.deps.clock.now().as_millis()).unwrap_or(u64::MAX)
    }

    async fn flows_consent(&self, repo_key: &str, opts: &CallOptions) -> Option<ConsentRecord> {
        let doc = self
            .deps
            .documents
            .read(&consent_document(CONSENT_PREFIX, repo_key), opts)
            .await
            .ok()??;
        serde_json::from_value(doc.doc).ok()
    }

    async fn write_flows_consent(
        &self,
        repo_key: &str,
        record: &ConsentRecord,
        opts: &CallOptions,
    ) -> Result<()> {
        let name = consent_document(CONSENT_PREFIX, repo_key);
        let version = self
            .deps
            .documents
            .read(&name, opts)
            .await?
            .map(|d| d.version);
        let doc = serde_json::to_value(record).unwrap_or_default();
        self.deps
            .documents
            .write(&name, &doc, version, opts)
            .await
            .map(|_| ())
    }

    fn send_facts<'a>(prepared: &'a Prepared, paths: &'a [&'a str]) -> SendFacts<'a> {
        SendFacts {
            backend: prepared.settings.backend.as_str(),
            model: &prepared.settings.model,
            effort: prepared.settings.effort.as_str(),
            bytes: prepared.plan.bytes,
            paths,
            cost: prepared.plan.est_cost,
            always_confirm: prepared.settings.always_confirm,
            confirm_above_usd: prepared.settings.confirm_above_usd,
        }
    }

    fn flows_request(prepared: &Prepared) -> ModelRequest {
        let s = &prepared.settings;
        let stable = u64::try_from(FLOWS_SYSTEM_RULES.len() + FLOWS_SYSTEM_TASK.len())
            .unwrap_or(u64::MAX)
            .saturating_add(schema_bytes());
        let mut system = prepared.rendered.system.clone();
        if let Some(last) = system.last_mut() {
            last.cache = estimate_input_tokens(stable) >= MIN_CACHEABLE_TOKENS;
        }
        ModelRequest {
            model: s.model.clone(),
            effort: s.effort,
            max_tokens: max_tokens_for(s.effort),
            system,
            user: prepared.rendered.user.clone(),
            output_schema: Some(Arc::from(FLOWS_SCHEMA)),
            fallback: s.allow_fallback,
            max_budget_micro_usd: prepared.plan.budget_usd.map(micro_usd),
        }
    }

    /// Renders `cat` and passes it through the secret choke point.
    fn render_checked(&self, cat: &Catalogue) -> Result<Rendered> {
        let rendered = render(cat, || self.fence_hex());
        if let Some((source, rule)) = scan(cat, &rendered) {
            return Err(errors::secret_in_prompt(source.describe(), rule));
        }
        Ok(rendered)
    }

    /// Chooses the evidence windows of `model` in the repository `repo`, renders and scans the
    /// prompt, estimates the cost and decides whether the user must confirm; the prompt is kept
    /// under the plan's id (the last eight plans are kept). Nothing leaves the machine and the
    /// language model is never called (no token count either). `toggled` names the files the
    /// user left out. The model's paths are relative to the repository's working folder.
    ///
    /// Windows are left out, the largest first (of two the same size, the later one), until the
    /// estimate fits `analysis.maxInputTokens`; each is reported as an `overBudget` exclusion
    /// with its first line.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`disabled`) when analysis is turned off for every repository or for
    /// this one, or when no language model is wired; `NotFound` (`architecture.repoNotOpen`) for
    /// a repository that is not open; `Unsupported` (`architecture.bare`) for a bare repository;
    /// `PreconditionFailed` (`ignore_check_failed`, `secret_in_prompt`) when nothing may be
    /// sent; `InvalidArgument` (`too_large`) when the prompt does not fit the token limit even
    /// without windows; `Cancelled`; the file system's and the store's errors.
    pub async fn prepare_flows(
        &self,
        repo: &RepoId,
        model: &ArchModel,
        toggled: &[String],
        opts: &CallOptions,
    ) -> Result<FlowsPlan> {
        let (info, engine, worktree, settings) = self.flows_repo(repo)?;
        let backend = settings.backend;
        let key = match backend {
            // The Claude Code backend needs no key, so the keychain is not touched.
            AnalysisBackend::ApiKey => match self.gateway() {
                Some(g) => Some(g.key_status().await),
                None => None,
            },
            AnalysisBackend::ClaudeCode => None,
        };
        let fs = self.deps.fs.as_ref();
        let root = check_root(fs, &worktree, opts).await?;
        let mut selected = select(fs, &root, &info, &engine, model, toggled, opts).await?;
        opts.cancel.check()?;

        // Leave windows out, the largest first, until the estimate fits.
        let base = render(&Catalogue::new(model, Vec::new()), || "0".repeat(32)).bytes();
        let id_len = selected.windows.len().to_string().len() + 1;
        let size = |w: &Window| w.bytes() + window_header_bytes(w, id_len);
        let mut total: u64 = base
            .saturating_add(schema_bytes())
            .saturating_add(selected.windows.iter().map(size).sum::<u64>());
        let limit = settings.max_input_tokens;
        let mut over: Vec<Window> = Vec::new();
        while estimate_input_tokens(total) > limit {
            let pick = selected
                .windows
                .iter()
                .enumerate()
                .max_by_key(|(i, w)| (size(w), *i))
                .map(|(i, _)| i);
            let Some(i) = pick else {
                return Err(errors::too_large(over.len()));
            };
            let w = selected.windows.remove(i);
            total = total.saturating_sub(size(&w));
            over.push(w);
        }
        let catalogue = Catalogue::new(model, selected.windows.clone());
        let rendered = self.render_checked(&catalogue)?;
        let bytes = rendered.bytes().saturating_add(schema_bytes());
        let est_input = estimate_input_tokens(bytes);
        if est_input > limit {
            return Err(errors::too_large(over.len()));
        }

        let mut excluded = selected.excluded;
        let mut cuts = Cuts {
            too_large: selected.too_large,
            ..Cuts::default()
        };
        for w in &over {
            excluded.push(Excluded {
                path: Arc::clone(&w.path),
                reason: ExcludeReason::OverBudget,
                detail: Some(ExcludeDetail {
                    rule: OVER_BUDGET_RULE.to_owned(),
                    line: Some(w.start),
                }),
                overridable: false,
            });
            if !cuts.over_budget.contains(&w.path) {
                cuts.over_budget.push(Arc::clone(&w.path));
            }
        }
        excluded.sort_by(|a, b| {
            (&a.path, a.detail.as_ref().and_then(|d| d.line))
                .cmp(&(&b.path, b.detail.as_ref().and_then(|d| d.line)))
        });
        cuts.over_budget.sort();

        let mut included: Vec<PlannedFile> = Vec::new();
        for w in &catalogue.windows {
            let b = w.window.bytes();
            match included.iter_mut().find(|f| f.path == w.window.path) {
                Some(f) => {
                    f.bytes = f.bytes.saturating_add(b);
                    f.est_tokens = estimate_input_tokens(f.bytes);
                }
                None => included.push(PlannedFile {
                    path: Arc::clone(&w.window.path),
                    bytes: b,
                    est_tokens: estimate_input_tokens(b),
                    layer: catalogue
                        .element(&w.window.container)
                        .map_or_else(|| Arc::from(""), |e| Arc::clone(&e.name)),
                }),
            }
        }
        let windows: Vec<WindowRef> = catalogue
            .windows
            .iter()
            .map(|w| WindowRef {
                id: w.id.clone(),
                path: w.window.path.to_string(),
                start: w.window.start,
                lines: w.window.len(),
                whole_file: w.window.whole_file,
            })
            .collect();

        let effort = settings.effort;
        let est_output = estimate_output_tokens(effort);
        let est_cost: CostEstimate =
            estimate_cost_for(backend, &settings.model, est_input, est_output);
        let budget = (backend == AnalysisBackend::ClaudeCode)
            .then(|| budget_usd(settings.confirm_above_usd, est_cost));
        let rk = repo_key(&info);
        let result_key = result_key(&rk, &rendered, &settings);
        let cached = self.flows.cache.contains(&result_key, opts).await?;
        let plan_id = self.fence_hex();
        let plan = AnalysisPlan {
            plan_id: plan_id.clone(),
            included,
            excluded,
            bytes,
            est_input_tokens: est_input,
            est_output_tokens: est_output,
            est_cost,
            model: settings.model.clone(),
            effort,
            max_tokens: max_tokens_for(effort),
            backend,
            budget_usd: budget,
            consent: ConsentNeed::NotNeeded,
            enabled: Enabled::On,
            key,
            cached,
            cuts,
        };
        let mut prepared = Prepared {
            plan,
            repo: repo.clone(),
            repo_key: rk,
            settings,
            catalogue,
            rendered,
            result_key,
        };
        prepared.plan.consent = if cached {
            // The answer comes from the cache: nothing is sent, so nothing is asked.
            ConsentNeed::NotNeeded
        } else {
            let record = self.flows_consent(&prepared.repo_key, opts).await;
            let paths: Vec<&str> = prepared.plan.included.iter().map(|f| &*f.path).collect();
            every_request(
                record.as_ref(),
                &paths,
                need_with_version(
                    record.as_ref(),
                    &Self::send_facts(&prepared, &paths),
                    FLOWS_PROMPT_VERSION,
                ),
            )
        };
        let out = FlowsPlan {
            plan: prepared.plan.clone(),
            windows,
            unreadable: selected.unreadable,
        };
        let mut plans = self
            .flows
            .plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        plans.push_back((plan_id, Arc::new(prepared)));
        while plans.len() > MAX_PLANS {
            plans.pop_front();
        }
        tracing::debug!(
            windows = out.windows.len(),
            excluded = out.plan.excluded.len(),
            unreadable = out.unreadable.len(),
            "architecture: flows prepared"
        );
        Ok(out)
    }

    fn flows_plan(&self, plan_id: &str) -> Result<Arc<Prepared>> {
        self.flows
            .plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(id, _)| id == plan_id)
            .map(|(_, p)| Arc::clone(p))
            .ok_or_else(errors::plan_expired)
    }

    /// The exact prompt text a prepared flows plan sends. Local only.
    ///
    /// # Errors
    ///
    /// `Stale` (`plan_expired`) for an unknown or expired plan; `PreconditionFailed`
    /// (`disabled`) when analysis is turned off; `NotFound` for a repository no longer open.
    pub fn preview_flows(&self, plan_id: &str) -> Result<Arc<str>> {
        let prepared = self.flows_plan(plan_id)?;
        self.flows_repo(&prepared.repo)?;
        Ok(Arc::from(prepared.rendered.text()))
    }

    /// Sends a prepared flows plan, verifies the answer against the model and caches it.
    /// `progress` hears each phase of the analysis run; from [`Phase::Waiting`] on, cancelling
    /// no longer refunds. A plan whose request is already in the cache answers from it, with
    /// no request and no consent. Every other run sends, so it needs `accept_consent`, every
    /// time (ADR-0009: flows ask before every request). The key is read once (the `api-key`
    /// backend), before the consent check; the consent record is written when the user
    /// accepted.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`disabled`, `no_key`, `consent_required`), `OperationInProgress`
    /// (`already_running`), `Stale` (`plan_expired`, also when the backend setting changed),
    /// `InvalidArgument` (`too_large`), `Io` (`cut_off`), `ParseError` (`bad_answer`) and the
    /// refusal (`refused`), each with the usage and cost of a request that was charged; the model's errors (not found,
    /// not logged in, unreachable, auth); `Cancelled`; the store's errors.
    pub async fn run_flows(
        &self,
        plan_id: &str,
        accept_consent: bool,
        progress: &(dyn Fn(Phase) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<FlowsResult> {
        let prepared = self.flows_plan(plan_id)?;
        let (_, _, _, settings) = self.flows_repo(&prepared.repo)?;
        let Some(gateway) = self.gateway().cloned() else {
            return Err(errors::disabled(false));
        };
        // The plan was made for one backend; a changed setting means preparing again.
        if settings.backend != prepared.settings.backend {
            return Err(errors::plan_expired());
        }
        let flight_key = prepared.result_key.clone();
        {
            let mut set = self
                .flows
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !set.insert(flight_key.clone()) {
                return Err(errors::already_running());
            }
        }
        let _guard = FlightGuard {
            set: &self.flows.in_flight,
            key: flight_key,
        };
        // A cached answer sends nothing, so it needs no key and no consent.
        if let Some(hit) = self.flows.cache.get(&prepared.result_key, opts).await? {
            progress(Phase::Done);
            return Ok(hit.result);
        }
        let key: Option<Secret> = match prepared.settings.backend {
            AnalysisBackend::ApiKey => Some(gateway.key().await.ok_or_else(errors::no_key)?.0),
            AnalysisBackend::ClaudeCode => None,
        };
        // Flows ask before every request that sends (ADR-0009): no record lets one through.
        if !accept_consent {
            return Err(errors::consent_required());
        }
        let paths: Vec<&str> = prepared.plan.included.iter().map(|f| &*f.path).collect();
        let record = Self::send_facts(&prepared, &paths)
            .record_with_version(self.now_ms(), FLOWS_PROMPT_VERSION);
        self.write_flows_consent(&prepared.repo_key, &record, opts)
            .await?;
        self.send_flows(&gateway, &prepared, key.as_ref(), progress, opts)
            .await
    }

    async fn send_flows(
        &self,
        gateway: &ModelGateway,
        prepared: &Prepared,
        key: Option<&Secret>,
        progress: &(dyn Fn(Phase) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<FlowsResult> {
        let backend = prepared.settings.backend;
        let request = Self::flows_request(prepared);
        if backend == AnalysisBackend::ApiKey {
            // `run_flows` read the key before consent; the API backend never gets here without.
            let key = key.ok_or_else(errors::no_key)?;
            opts.cancel.check()?;
            progress(Phase::Counting);
            let count = gateway.count_tokens(&request, key, opts).await?;
            if count > prepared.settings.max_input_tokens {
                return Err(errors::too_large(0));
            }
        }
        opts.cancel.check()?;
        progress(Phase::Waiting);
        let response = gateway.send(backend, &request, key, opts).await?;
        let (cost, cost_reported) = ModelGateway::cost(&response);
        match &response.stop {
            ModelStopReason::EndTurn => {}
            ModelStopReason::MaxTokens => return Err(errors::cut_off(&response.usage, cost)),
            ModelStopReason::Refusal { category } => {
                return Err(errors::refused(category.as_deref(), &response.usage, cost));
            }
            ModelStopReason::StopSequence | ModelStopReason::Other { .. } => {
                return Err(errors::bad_answer_spent(&response.usage, cost));
            }
        }
        progress(Phase::Validating);
        let v = verify(&response.text, &prepared.catalogue)
            .ok_or_else(|| errors::bad_answer_spent(&response.usage, cost))?;
        let result = FlowsResult {
            flows: v.flows,
            descriptions: v.descriptions,
            dropped: v.dropped,
            notes: v.notes,
            usage: response.usage,
            cost_usd: cost,
            cost_reported,
            served_model: response.served_model.clone(),
            backend,
            result_key: prepared.result_key.clone(),
        };
        let stored = Stored {
            version: FLOWS_PROMPT_VERSION,
            repo: prepared.repo_key.clone(),
            made_at_ms: i64::try_from(self.now_ms()).unwrap_or(i64::MAX),
            result,
        };
        self.flows.cache.put(&stored, opts).await?;
        tracing::debug!(
            flows = stored.result.flows.len(),
            dropped_steps = stored.result.dropped.steps,
            dropped_flows = stored.result.dropped.flows,
            "architecture: flows verified"
        );
        progress(Phase::Done);
        Ok(stored.result)
    }

    /// The newest flows result stored for the repository `repo`, checked again against `model`:
    /// a flow whose participants or steps name parts that no longer exist is left out and
    /// counted, as are descriptions of containers that are gone; `None` when nothing is stored
    /// or no flow is left. Reads no repository file and sends nothing.
    ///
    /// # Errors
    ///
    /// `PreconditionFailed` (`disabled`) when analysis is turned off; `NotFound` for a
    /// repository that is not open; `Unsupported` for a bare repository; the store's errors.
    pub async fn cached_flows(
        &self,
        repo: &RepoId,
        model: &ArchModel,
        opts: &CallOptions,
    ) -> Result<Option<CachedFlows>> {
        let (info, _, _, _) = self.flows_repo(repo)?;
        let Some(stored) = self.flows.cache.newest(&repo_key(&info), opts).await? else {
            return Ok(None);
        };
        let saved = ArchModel {
            flows: stored.result.flows.clone(),
            ..ArchModel::default()
        };
        let (carried, left_out) = carry_flows(model, &saved);
        let mut result = stored.result;
        result.flows.retain(|f| {
            carried
                .flows
                .iter()
                .any(|c| c.id == f.id && c.origin == f.origin)
        });
        if result.flows.is_empty() {
            return Ok(None);
        }
        result
            .descriptions
            .retain(|(id, _)| model.containers.iter().any(|c| &c.id == id));
        Ok(Some(CachedFlows {
            result,
            made_at_ms: stored.made_at_ms,
            left_out,
        }))
    }
}

#[cfg(test)]
#[path = "flows_tests.rs"]
mod tests;
