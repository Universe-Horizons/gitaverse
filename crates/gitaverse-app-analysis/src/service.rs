//! [`AnalysisService`]: prepare (local only), preview (local only), run (the one network step,
//! after consent), the cache lookups, the key and the marks.
//!
//! The prompt that was previewed is the prompt that is sent: `prepare` renders and scans the
//! whole prompt and keeps it under a plan id; `run` sends that prompt (after any recorded pruning
//! to fit the token limit, which is scanned again).

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_app_session::RepositoryRegistry;
use gitaverse_app_settings::{SettingsReadOptions, SettingsService, setting};
use gitaverse_change_map::{LayerMap, PathKind};
use gitaverse_code_evidence::{
    Budget, Change, Confidence, Dependent, EXTRACTOR_VERSION, Evidence, MatchStrength, Visibility,
};
use gitaverse_domain::{DiffStatus, Oid, RepoId, RepositoryInfo};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, Effort, EnvPort, GitEngine, LanguageModelPort, ModelRequest,
    ModelStopReason, SecretBackend, SecretStorePort, SecureRandomPort,
};

use crate::cache::Cache;
use crate::collect::{Collected, CollectedFile, Target, collect};
use crate::consent::{ConsentRecord, SendFacts, document_name, need};
use crate::cost::{
    cost_of, estimate_cost, estimate_input_tokens, estimate_output_tokens, max_tokens_for,
};
use crate::errors;
use crate::evidence::{BlockingPool, dependents, extract, prune};
use crate::model::{
    AnalysisPlan, AnalysisResult, CatalogueEntry, ConsentNeed, Cuts, EXCLUSION_RULES_VERSION,
    Enabled, EvidenceConfidence, ExcludeReason, Excluded, KeySource, KeyStatus, LineSpan, Mark,
    PROMPT_VERSION, Phase, PlannedFile,
};
use crate::prompt::{BOARDS, PromptInput, RULES, Rendered, render, scan};
use crate::sha256::{hex, sha256_hex};
use crate::validate::validate;

/// The output schema sent with every request.
pub const SCHEMA: &str = include_str!("schema.json");

/// The keychain entry of the API key.
pub const KEY_SERVICE: &str = "gitaverse";
/// See [`KEY_SERVICE`].
pub const KEY_ACCOUNT: &str = "anthropic-api-key";
/// The environment variable read before the keychain.
pub const KEY_ENV: &str = "ANTHROPIC_API_KEY";

/// Prepared prompts kept for `run`.
const MAX_PLANS: usize = 8;
/// Rounds of leaving files out to fit the token limit.
const MAX_PRUNE_ROUNDS: usize = 4;
/// The smallest prefix the API caches (tokens, default model).
const MIN_CACHEABLE_TOKENS: u64 = 512;

/// The analysis settings of one repository.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the boolean settings of the catalogue, read together"
)]
pub struct AnalysisSettings {
    /// `analysis.enabled` of the app and profile scopes.
    pub enabled_global: bool,
    /// `analysis.enabled` with the repository override.
    pub enabled_repo: bool,
    /// `analysis.model`.
    pub model: String,
    /// `analysis.effort`.
    pub effort: Effort,
    /// `analysis.maxInputTokens`.
    pub max_input_tokens: u64,
    /// `analysis.allowFallback`.
    pub allow_fallback: bool,
    /// `analysis.alwaysConfirm`.
    pub always_confirm: bool,
    /// `analysis.confirmAboveUsd`.
    pub confirm_above_usd: f64,
    /// The change-map layers (`ui.diffLayers`).
    pub layers: Arc<LayerMap>,
}

impl Default for AnalysisSettings {
    fn default() -> Self {
        Self {
            enabled_global: true,
            enabled_repo: true,
            model: gitaverse_app_settings::DEFAULT_ANALYSIS_MODEL.to_owned(),
            effort: Effort::Medium,
            max_input_tokens: 150_000,
            allow_fallback: true,
            always_confirm: false,
            confirm_above_usd: 0.5,
            layers: Arc::new(LayerMap::default_rules()),
        }
    }
}

impl AnalysisSettings {
    fn enabled(&self) -> Enabled {
        if !self.enabled_global {
            Enabled::OffGlobal
        } else if !self.enabled_repo {
            Enabled::OffRepo
        } else {
            Enabled::On
        }
    }
}

/// Where the settings come from (the settings service in the host; a fixed value in tests).
pub trait AnalysisSettingsSource: Send + Sync {
    /// The settings with the overrides of the repository at `repo_path`.
    fn read(&self, repo_path: &str) -> AnalysisSettings;
}

impl AnalysisSettingsSource for SettingsService {
    fn read(&self, repo_path: &str) -> AnalysisSettings {
        let global = SettingsReadOptions::default();
        let repo = SettingsReadOptions::repo(repo_path);
        let layers: Vec<(String, Vec<String>)> = self
            .get(setting::UI_DIFF_LAYERS, &repo)
            .into_iter()
            .map(|l| (l.name, l.patterns))
            .collect();
        let layers = if layers.is_empty() {
            LayerMap::default_rules()
        } else {
            LayerMap::from_spec(&layers).unwrap_or_else(|_| LayerMap::default_rules())
        };
        AnalysisSettings {
            enabled_global: self.get(setting::ANALYSIS_ENABLED, &global),
            enabled_repo: self.get(setting::ANALYSIS_ENABLED, &repo),
            model: self.get(setting::ANALYSIS_MODEL, &global),
            effort: Effort::parse(&self.get(setting::ANALYSIS_EFFORT, &global)).unwrap_or_default(),
            max_input_tokens: self.get(setting::ANALYSIS_MAX_INPUT_TOKENS, &global),
            allow_fallback: self.get(setting::ANALYSIS_ALLOW_FALLBACK, &global),
            always_confirm: self.get(setting::ANALYSIS_ALWAYS_CONFIRM, &global),
            confirm_above_usd: self.get(setting::ANALYSIS_CONFIRM_ABOVE_USD, &global),
            layers: Arc::new(layers),
        }
    }
}

/// Finds an open repository and its engine (no git work).
pub trait RepoResolver: Send + Sync {
    /// The repository `id`, `None` when it is not open.
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)>;
}

impl RepoResolver for RepositoryRegistry {
    fn resolve(&self, id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        self.get(id)
            .map(|s| (s.core().info.clone(), s.core().engine.clone()))
    }
}

/// What [`AnalysisService`] needs.
#[derive(Clone)]
pub struct AnalysisDeps {
    /// Open repositories.
    pub repos: Arc<dyn RepoResolver>,
    /// Settings.
    pub settings: Arc<dyn AnalysisSettingsSource>,
    /// The language model.
    pub model: Arc<dyn LanguageModelPort>,
    /// The keychain.
    pub secrets: Arc<dyn SecretStorePort>,
    /// `ANTHROPIC_API_KEY`.
    pub env: Arc<dyn EnvPort>,
    /// Cache, consent and marks.
    pub documents: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// Fence ids.
    pub random: Arc<dyn SecureRandomPort>,
    /// Where parsing runs.
    pub pool: Arc<dyn BlockingPool>,
}

impl std::fmt::Debug for AnalysisDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AnalysisDeps")
    }
}

/// What `prepare` analyses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareRequest {
    /// The repository.
    pub repo: RepoId,
    /// A commit (first parent), the staged or the unstaged changes.
    pub spec: gitaverse_ports::DiffSpec,
    /// Paths whose default inclusion the user flipped.
    pub toggled: Vec<String>,
    /// The working-copy probe the UI holds (index tree and status hash), recorded so the result
    /// is found again without a diff.
    pub wip_probe: Option<String>,
}

/// A prepared prompt and everything `run` needs.
struct Prepared {
    plan: AnalysisPlan,
    repo: RepoId,
    repo_key: String,
    target: Target,
    settings: AnalysisSettings,
    wip_probe: Option<String>,
    collected: Collected,
    evidence: Evidence,
    dependents: Vec<Dependent>,
    rendered: Rendered,
    result_key: String,
}

/// Removes the target from the in-flight set when the run ends, however it ends.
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

/// "Analyse with Claude".
pub struct AnalysisService {
    deps: AnalysisDeps,
    cache: Cache,
    in_flight: Mutex<HashSet<String>>,
    plans: Mutex<VecDeque<(String, Arc<Prepared>)>>,
}

impl std::fmt::Debug for AnalysisService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalysisService").finish_non_exhaustive()
    }
}

/// The document-name-safe key of a repository: a hash of its worktree (or git directory).
pub fn repo_key(info: &RepositoryInfo) -> String {
    let path = info
        .worktree
        .as_ref()
        .map_or_else(|| info.git_dir.as_str(), |w| w.as_str());
    sha256_hex(path.as_bytes())
        .get(..16)
        .unwrap_or_default()
        .to_owned()
}

fn repo_path(info: &RepositoryInfo) -> &str {
    info.worktree
        .as_ref()
        .map_or_else(|| info.git_dir.as_str(), |w| w.as_str())
}

fn confidence(c: Confidence) -> EvidenceConfidence {
    match c {
        Confidence::Exact => EvidenceConfidence::Exact,
        Confidence::Heuristic => EvidenceConfidence::Heuristic,
        Confidence::Guess => EvidenceConfidence::Guess,
    }
}

fn span(r: gitaverse_code_evidence::LineRange) -> LineSpan {
    LineSpan {
        start: r.start,
        lines: r.lines,
    }
}

/// The wire name of a unit enum (`fn`, `calls`).
fn wire<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn status_text(s: DiffStatus) -> &'static str {
    match s {
        DiffStatus::Added => "added",
        DiffStatus::Modified => "modified",
        DiffStatus::Deleted => "deleted",
        DiffStatus::Renamed => "renamed",
        DiffStatus::Copied => "copied",
        DiffStatus::TypeChanged => "typeChanged",
        DiffStatus::Unmerged => "unmerged",
        DiffStatus::Unknown => "unknown",
    }
}

fn change_text(c: &Change) -> &'static str {
    match c {
        Change::Added => "added",
        Change::Removed => "removed",
        Change::Renamed { .. } => "renamed",
        Change::Modified { .. } => "modified",
    }
}

/// The citable catalogue stored with a result.
fn catalogue(ev: &Evidence, deps: &[Dependent]) -> Vec<CatalogueEntry> {
    let path_of = |id: &gitaverse_code_evidence::EvId| -> Arc<str> {
        ev.files
            .iter()
            .find(|f| &f.id == id)
            .map_or_else(|| Arc::from(""), |f| f.path.clone())
    };
    let mut out = Vec::new();
    for f in &ev.files {
        out.push(CatalogueEntry::File {
            id: f.id.as_str().to_owned(),
            path: f.path.clone(),
            status: status_text(f.status).to_owned(),
            layer: f.layer.clone(),
            add: f.add,
            del: f.del,
        });
    }
    for h in &ev.hunks {
        out.push(CatalogueEntry::Hunk {
            id: h.id.as_str().to_owned(),
            file: h.file.as_str().to_owned(),
            path: path_of(&h.file),
            index: h.index,
            old: span(h.old),
            new: span(h.new),
            pure_deletion: h.pure_deletion,
        });
    }
    for s in &ev.symbols {
        out.push(CatalogueEntry::Symbol {
            id: s.id.as_str().to_owned(),
            file: s.file.as_str().to_owned(),
            path: path_of(&s.file),
            name: s.name.clone(),
            kind: wire(&s.kind),
            change: change_text(&s.change).to_owned(),
            public: s.visibility == Visibility::Public,
            old: s.old.map(span),
            new: s.new.map(span),
            confidence: confidence(s.confidence),
        });
    }
    for l in &ev.links {
        out.push(CatalogueEntry::Link {
            id: l.id.as_str().to_owned(),
            from: l.from.as_str().to_owned(),
            to: l.to.as_str().to_owned(),
            kind: wire(&l.kind),
            path: path_of(&l.at.file),
            line: l.at.line,
            confidence: confidence(l.confidence),
        });
    }
    for d in deps {
        out.push(CatalogueEntry::Dependent {
            id: d.id.as_str().to_owned(),
            symbol: d.symbol.as_str().to_owned(),
            path: d.path.clone(),
            line: d.line,
            label: d.label.clone(),
            strength: match d.strength {
                MatchStrength::Structural => "structural",
                MatchStrength::Qualified => "qualified",
                MatchStrength::Bare => "bare",
            }
            .to_owned(),
        });
    }
    out
}

fn hunk_bytes(f: &CollectedFile) -> u64 {
    f.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .map(|l| u64::try_from(l.text.len() + 2).unwrap_or(u64::MAX))
        .sum()
}

fn not_found_plan() -> AppError {
    errors::plan_expired()
}

impl AnalysisService {
    /// A service over `deps`.
    pub fn new(deps: AnalysisDeps) -> Self {
        let cache = Cache::new(Arc::clone(&deps.documents), Arc::clone(&deps.clock));
        Self {
            deps,
            cache,
            in_flight: Mutex::new(HashSet::new()),
            plans: Mutex::new(VecDeque::new()),
        }
    }

    fn resolve(&self, repo: &RepoId) -> Result<(RepositoryInfo, GitEngine)> {
        self.deps
            .repos
            .resolve(repo)
            .ok_or_else(|| errors::unknown_repo(repo.as_str()))
    }

    fn fence_hex(&self) -> String {
        let bytes = self.deps.random.bytes(16).unwrap_or_else(|_| {
            // No randomness: a time-based id still differs per call.
            self.cache.now_ms().to_be_bytes().repeat(2)
        });
        hex(&bytes)
    }

    /// The API key: `ANTHROPIC_API_KEY`, then the keychain.
    async fn key(&self) -> Option<(Secret, KeySource)> {
        if let Some(v) = self.deps.env.get(KEY_ENV).filter(|v| !v.trim().is_empty()) {
            return Some((Secret::new(v.trim()), KeySource::Env));
        }
        match self.deps.secrets.get(KEY_SERVICE, KEY_ACCOUNT).await {
            Ok(Some(s)) if !s.expose().is_empty() => Some((s, KeySource::Stored)),
            _ => None,
        }
    }

    /// Where the key comes from and which keychain there is; never the key.
    pub async fn key_status(&self) -> KeyStatus {
        let source = self.key().await.map_or(KeySource::None, |(_, s)| s);
        KeyStatus {
            source,
            backend: self.deps.secrets.backend().await,
        }
    }

    /// Stores the key in the keychain.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`keychain_unavailable`) without a keychain (never plain text),
    /// `InvalidArgument` for an empty or malformed key, the keychain's errors.
    pub async fn set_key(&self, key: Secret) -> Result<()> {
        let value = key.expose().trim();
        if value.is_empty()
            || value.len() > 512
            || value.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                Message::new(
                    "analysis.keyInvalid",
                    "The API key is empty or contains spaces or control characters.",
                ),
            ));
        }
        if let SecretBackend::Unavailable { reason } = self.deps.secrets.backend().await {
            return Err(errors::keychain_unavailable(&reason));
        }
        self.deps
            .secrets
            .set(KEY_SERVICE, KEY_ACCOUNT, &Secret::new(value))
            .await
    }

    /// Removes the stored key (an environment key stays in effect).
    ///
    /// # Errors
    ///
    /// The keychain's errors.
    pub async fn clear_key(&self) -> Result<()> {
        self.deps.secrets.delete(KEY_SERVICE, KEY_ACCOUNT).await
    }

    async fn consent_record(&self, repo_key: &str, opts: &CallOptions) -> Option<ConsentRecord> {
        let doc = self
            .deps
            .documents
            .read(&document_name(repo_key), opts)
            .await
            .ok()??;
        serde_json::from_value(doc.doc).ok()
    }

    async fn write_consent(
        &self,
        repo_key: &str,
        record: &ConsentRecord,
        opts: &CallOptions,
    ) -> Result<()> {
        let name = document_name(repo_key);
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

    fn request(prepared: &Prepared, rendered: &Rendered) -> ModelRequest {
        let s = &prepared.settings;
        let stable_bytes =
            u64::try_from(RULES.len() + BOARDS.len() + SCHEMA.len()).unwrap_or(u64::MAX);
        let cacheable = estimate_input_tokens(stable_bytes) >= MIN_CACHEABLE_TOKENS;
        let mut system = rendered.system.clone();
        if let Some(last) = system.last_mut() {
            last.cache = cacheable;
        }
        ModelRequest {
            model: s.model.clone(),
            effort: s.effort,
            max_tokens: max_tokens_for(s.effort),
            system,
            user: rendered.user.clone(),
            output_schema: Some(Arc::from(SCHEMA)),
            fallback: s.allow_fallback,
        }
    }

    fn send_facts<'a>(prepared: &'a Prepared, paths: &'a [&'a str]) -> SendFacts<'a> {
        SendFacts {
            model: &prepared.settings.model,
            effort: prepared.settings.effort.as_str(),
            bytes: prepared.plan.bytes,
            paths,
            cost: prepared.plan.est_cost,
            always_confirm: prepared.settings.always_confirm,
            confirm_above_usd: prepared.settings.confirm_above_usd,
        }
    }

    /// Collects the change, extracts its evidence, renders and scans the whole prompt, and
    /// estimates the cost. Nothing leaves the machine.
    ///
    /// # Errors
    ///
    /// `NotFound` for a repository that is not open, `InvalidArgument` for an unsupported
    /// change kind, `PreconditionFailed` (`secret_in_prompt`, `ignore_check_failed`) when
    /// nothing may be sent, the engine's errors.
    pub async fn prepare(&self, req: &PrepareRequest, opts: &CallOptions) -> Result<AnalysisPlan> {
        let (info, engine) = self.resolve(&req.repo)?;
        let target = Target::of(&req.spec)?;
        let settings = self.deps.settings.read(repo_path(&info));
        let key = self.key_status().await;
        let enabled = settings.enabled();
        let effort = settings.effort;
        let max_tokens = max_tokens_for(effort);
        if enabled != Enabled::On {
            return Ok(AnalysisPlan {
                plan_id: String::new(),
                included: Vec::new(),
                excluded: Vec::new(),
                bytes: 0,
                est_input_tokens: 0,
                est_output_tokens: (0, 0),
                est_cost: crate::model::CostEstimate::UNKNOWN,
                model: settings.model.clone(),
                effort,
                max_tokens,
                consent: ConsentNeed::NotNeeded,
                enabled,
                key,
                cached: false,
                cuts: Cuts::default(),
            });
        }
        let rk = repo_key(&info);
        let mut collected = collect(
            &engine,
            &info,
            &target,
            &req.toggled,
            &settings.layers,
            opts,
        )
        .await?;
        let evidence = extract(
            self.deps.pool.as_ref(),
            &collected.files,
            &settings.layers,
            Budget::default(),
        )
        .await;
        let mut cuts = std::mem::take(&mut collected.cuts);
        cuts.parsed = evidence.stats.parsed;
        cuts.heuristic = evidence.stats.heuristic;
        cuts.fallback = evidence.stats.fallback;
        cuts.evidence_skipped = evidence.stats.skipped_too_large.clone();
        cuts.symbols_truncated = evidence.stats.symbols_truncated;
        cuts.links_truncated = evidence.stats.links_truncated;
        cuts.evidence_bytes_truncated = evidence.stats.total_bytes_truncated;
        let deps = match target.tree_rev() {
            Some(rev) => dependents(&engine, &info, &rev, &evidence, &mut cuts, opts).await?,
            None => Vec::new(),
        };
        collected.cuts = cuts;
        let rendered = self.render_checked(&target, &collected, &evidence, &deps)?;
        let bytes = rendered.bytes() + u64::try_from(SCHEMA.len()).unwrap_or(0);
        let est_input = estimate_input_tokens(bytes);
        let est_output = estimate_output_tokens(effort);
        let est_cost = estimate_cost(&settings.model, est_input, est_output);
        let included: Vec<PlannedFile> = collected
            .files
            .iter()
            .map(|f| {
                let b = hunk_bytes(f);
                PlannedFile {
                    path: f.path.clone(),
                    bytes: b,
                    est_tokens: estimate_input_tokens(b),
                    layer: f.layer.clone(),
                }
            })
            .collect();
        let result_key = Self::result_key(&rk, &target, &rendered, &settings, &collected.excluded);
        let cached = self.cache.get(&result_key, opts).await?.is_some();
        let plan_id = self.fence_hex();
        let mut plan = AnalysisPlan {
            plan_id: plan_id.clone(),
            included,
            excluded: collected.excluded.clone(),
            bytes,
            est_input_tokens: est_input,
            est_output_tokens: est_output,
            est_cost,
            model: settings.model.clone(),
            effort,
            max_tokens,
            consent: ConsentNeed::NotNeeded,
            enabled,
            key,
            cached,
            cuts: collected.cuts.clone(),
        };
        let mut prepared = Prepared {
            plan: plan.clone(),
            repo: req.repo.clone(),
            repo_key: rk.clone(),
            target,
            settings,
            wip_probe: req.wip_probe.clone(),
            collected,
            evidence,
            dependents: deps,
            rendered,
            result_key,
        };
        let record = self.consent_record(&rk, opts).await;
        let paths: Vec<&str> = prepared.plan.included.iter().map(|f| &*f.path).collect();
        plan.consent = need(record.as_ref(), &Self::send_facts(&prepared, &paths));
        prepared.plan.consent = plan.consent.clone();
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        plans.push_back((plan_id, Arc::new(prepared)));
        while plans.len() > MAX_PLANS {
            plans.pop_front();
        }
        Ok(plan)
    }

    fn render_checked(
        &self,
        target: &Target,
        collected: &Collected,
        evidence: &Evidence,
        deps: &[Dependent],
    ) -> Result<Rendered> {
        let input = PromptInput {
            target,
            message: collected.message.as_deref(),
            files: &collected.files,
            evidence,
            dependents: deps,
            excluded: &collected.excluded,
        };
        let rendered = render(&input, || self.fence_hex());
        if let Some((source, rule)) = scan(&input, &rendered) {
            return Err(errors::secret_in_prompt(source.describe(), rule));
        }
        Ok(rendered)
    }

    fn result_key(
        rk: &str,
        target: &Target,
        rendered: &Rendered,
        s: &AnalysisSettings,
        excluded: &[Excluded],
    ) -> String {
        let identity = match target {
            Target::Commit(oid) => oid.to_string(),
            other => format!(
                "{}:{}",
                other.kind(),
                sha256_hex(rendered.payload_identity.as_bytes())
            ),
        };
        let mut exclusions: Vec<String> = excluded
            .iter()
            .map(|e| format!("{}:{:?}", e.path, e.reason))
            .collect();
        exclusions.sort();
        let layers = hex(&s.layers.fingerprint());
        let text = format!(
            "{rk}|{identity}|{}|{}|{PROMPT_VERSION}|{EXTRACTOR_VERSION}|{EXCLUSION_RULES_VERSION}|{layers}|{}|{}",
            s.model,
            s.effort.as_str(),
            exclusions.join(","),
            s.max_input_tokens
        );
        sha256_hex(text.as_bytes())
    }

    fn take_plan(&self, plan_id: &str) -> Option<Arc<Prepared>> {
        self.plans
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(id, _)| id == plan_id)
            .map(|(_, p)| Arc::clone(p))
    }

    /// The exact prompt text a prepared plan sends. Local only.
    ///
    /// # Errors
    ///
    /// `Stale` (`plan_expired`) for an unknown or expired plan.
    pub fn preview(&self, plan_id: &str) -> Result<Arc<str>> {
        let p = self.take_plan(plan_id).ok_or_else(not_found_plan)?;
        Ok(Arc::from(p.rendered.text()))
    }

    /// Sends a prepared plan (once consent is recorded), validates the answer and caches it.
    /// `progress` hears each phase; from [`Phase::Waiting`] on, cancelling no longer refunds.
    ///
    /// # Errors
    ///
    /// The analysis errors (`disabled`, `no_key`, `consent_required`, `already_running`,
    /// `plan_expired`, `too_large`, `secret_in_prompt`, `cut_off`, `refused`, `bad_answer`) and
    /// the model's (unreachable, auth, ...).
    pub async fn run(
        &self,
        plan_id: &str,
        accept_consent: bool,
        progress: &(dyn Fn(Phase) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<AnalysisResult> {
        let prepared = self.take_plan(plan_id).ok_or_else(not_found_plan)?;
        let (info, _) = self.resolve(&prepared.repo)?;
        let settings = self.deps.settings.read(repo_path(&info));
        match settings.enabled() {
            Enabled::On => {}
            Enabled::OffGlobal => return Err(errors::disabled(false)),
            Enabled::OffRepo => return Err(errors::disabled(true)),
        }
        let (key, _) = self.key().await.ok_or_else(errors::no_key)?;
        let paths: Vec<&str> = prepared.plan.included.iter().map(|f| &*f.path).collect();
        let facts = Self::send_facts(&prepared, &paths);
        let record = self.consent_record(&prepared.repo_key, opts).await;
        if need(record.as_ref(), &facts).required() {
            if !accept_consent {
                return Err(errors::consent_required());
            }
            self.write_consent(&prepared.repo_key, &facts.record(self.cache.now_ms()), opts)
                .await?;
        }
        let flight_key = prepared.result_key.clone();
        {
            let mut set = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !set.insert(flight_key.clone()) {
                return Err(errors::already_running());
            }
        }
        let _guard = FlightGuard {
            set: &self.in_flight,
            key: flight_key,
        };
        if let Some(hit) = self.cache.get(&prepared.result_key, opts).await? {
            progress(Phase::Done);
            return Ok(hit);
        }
        self.send(&prepared, &key, progress, opts).await
    }

    async fn send(
        &self,
        prepared: &Prepared,
        key: &Secret,
        progress: &(dyn Fn(Phase) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<AnalysisResult> {
        let mut evidence = prepared.evidence.clone();
        let mut deps = prepared.dependents.clone();
        let mut collected = prepared.collected.clone();
        let mut rendered = prepared.rendered.clone();
        progress(Phase::Counting);
        let mut count = self
            .deps
            .model
            .count_tokens(&Self::request(prepared, &rendered), key, opts)
            .await?;
        let limit = prepared.settings.max_input_tokens;
        let mut dropped_total: Vec<Arc<str>> = Vec::new();
        let mut rounds = 0;
        while count > limit {
            if rounds == MAX_PRUNE_ROUNDS {
                return Err(errors::too_large(dropped_total.len()));
            }
            rounds += 1;
            let drop = choose_drops(&collected.files, &evidence, count, limit);
            if drop.is_empty() {
                return Err(errors::too_large(dropped_total.len()));
            }
            prune(&mut evidence, &mut deps, &drop);
            collected.files.retain(|f| !drop.contains(&f.path));
            for p in &drop {
                collected.excluded.push(Excluded {
                    path: p.clone(),
                    reason: ExcludeReason::OverBudget,
                    detail: None,
                    overridable: false,
                });
                collected.cuts.over_budget.push(p.clone());
                dropped_total.push(p.clone());
            }
            progress(Phase::Scanning);
            rendered = self.render_checked(&prepared.target, &collected, &evidence, &deps)?;
            progress(Phase::Counting);
            count = self
                .deps
                .model
                .count_tokens(&Self::request(prepared, &rendered), key, opts)
                .await?;
        }
        progress(Phase::Waiting);
        let req = Self::request(prepared, &rendered);
        let response = self.deps.model.messages(&req, key, opts).await?;
        let cost = cost_of(&response.served_model, &response.usage);
        match &response.stop {
            ModelStopReason::EndTurn => {}
            ModelStopReason::MaxTokens => return Err(errors::cut_off(&response.usage, cost)),
            ModelStopReason::Refusal { category } => {
                return Err(errors::refused(category.as_deref(), &response.usage, cost));
            }
            ModelStopReason::StopSequence | ModelStopReason::Other { .. } => {
                return Err(errors::bad_answer());
            }
        }
        progress(Phase::Validating);
        let v = validate(&response.text, &evidence, &deps).ok_or_else(errors::bad_answer)?;
        let result = AnalysisResult {
            result_key: prepared.result_key.clone(),
            requested_model: prepared.settings.model.clone(),
            fallback_used: response.served_model != prepared.settings.model,
            served_model: response.served_model.clone(),
            effort: prepared.settings.effort,
            verdict: v.verdict,
            impact: v.impact,
            ledger: v.ledger,
            tour: v.tour,
            dropped: v.dropped,
            truncated_text: v.truncated_text,
            usage: response.usage,
            exact_input_tokens: Some(count),
            cost_usd: cost,
            created_at_ms: self.cache.now_ms(),
            cuts: collected.cuts.clone(),
            catalogue: catalogue(&evidence, &deps),
        };
        self.cache.put(&result, opts).await?;
        match (&prepared.target, &prepared.wip_probe) {
            (Target::Commit(oid), _) => {
                self.cache
                    .point_commit(&prepared.repo_key, oid.as_str(), &result.result_key, opts)
                    .await?;
            }
            (other, Some(probe)) => {
                self.cache
                    .point_wip(
                        &prepared.repo_key,
                        other.kind(),
                        probe,
                        &result.result_key,
                        opts,
                    )
                    .await?;
            }
            (_, None) => {}
        }
        progress(Phase::Done);
        Ok(result)
    }

    /// The cached result of a commit: one pointer read and one entry read, no git work.
    ///
    /// # Errors
    ///
    /// `NotFound` for a repository that is not open, the store's errors.
    pub async fn cached_commit(
        &self,
        repo: &RepoId,
        oid: &Oid,
        opts: &CallOptions,
    ) -> Result<Option<AnalysisResult>> {
        let (info, _) = self.resolve(repo)?;
        let rk = repo_key(&info);
        match self.cache.commit_key(&rk, oid.as_str(), opts).await? {
            Some(key) => self.cache.get(&key, opts).await,
            None => Ok(None),
        }
    }

    /// The cached result of a working-copy area for the UI's probe (index tree and status
    /// hash): no diff, no ignore check, no scan.
    ///
    /// # Errors
    ///
    /// `NotFound` for a repository that is not open, the store's errors.
    pub async fn cached_wip(
        &self,
        repo: &RepoId,
        area: &str,
        probe: &str,
        opts: &CallOptions,
    ) -> Result<Option<AnalysisResult>> {
        let (info, _) = self.resolve(repo)?;
        let rk = repo_key(&info);
        match self.cache.wip_key(&rk, area, probe, opts).await? {
            Some(key) => self.cache.get(&key, opts).await,
            None => Ok(None),
        }
    }

    /// Sets a reviewer's mark (only ever on the user's request).
    ///
    /// # Errors
    ///
    /// `NotFound` for a repository that is not open, the store's errors.
    pub async fn set_mark(
        &self,
        repo: &RepoId,
        result_key: &str,
        claim_id: &str,
        mark: Mark,
        opts: &CallOptions,
    ) -> Result<()> {
        let (info, _) = self.resolve(repo)?;
        self.cache
            .set_mark(&repo_key(&info), result_key, claim_id, mark, opts)
            .await
    }

    /// The marks of a result.
    ///
    /// # Errors
    ///
    /// `NotFound` for a repository that is not open, the store's errors.
    pub async fn marks(
        &self,
        repo: &RepoId,
        result_key: &str,
        opts: &CallOptions,
    ) -> Result<std::collections::BTreeMap<String, Mark>> {
        let (info, _) = self.resolve(repo)?;
        self.cache.marks(&repo_key(&info), result_key, opts).await
    }

    /// How many results are cached (the "also delete N cached analyses?" offer).
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn cached_count(&self, opts: &CallOptions) -> Result<usize> {
        self.cache.count(opts).await
    }

    /// Deletes every cached result, pointer and mark.
    ///
    /// # Errors
    ///
    /// The store's errors.
    pub async fn clear_cache(&self, opts: &CallOptions) -> Result<()> {
        self.cache.clear(opts).await
    }
}

/// The files to leave out so `count` drops to `limit`: docs first, then tests, then the
/// largest remaining files, until the estimated saving covers the excess.
fn choose_drops(
    files: &[CollectedFile],
    ev: &Evidence,
    count: u64,
    limit: u64,
) -> HashSet<Arc<str>> {
    let kind_of = |path: &str| {
        ev.files
            .iter()
            .find(|f| &*f.path == path)
            .map_or(PathKind::Code, |f| f.kind)
    };
    let mut order: Vec<&CollectedFile> = files.iter().collect();
    order.sort_by_key(|f| {
        let rank = match kind_of(&f.path) {
            PathKind::Docs => 0,
            PathKind::Test => 1,
            PathKind::Code => 2,
        };
        (rank, std::cmp::Reverse(hunk_bytes(f)))
    });
    // A tenth more than the excess, in tokens, as the estimate is rough.
    let excess = (count - limit).saturating_add((count - limit) / 10 + 1);
    let mut saved = 0_u64;
    let mut out = HashSet::new();
    for f in order {
        if saved >= excess {
            break;
        }
        saved += estimate_input_tokens(hunk_bytes(f));
        out.insert(f.path.clone());
    }
    out
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
