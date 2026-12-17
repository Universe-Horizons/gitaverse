//! The records of an analysis: the plan shown before anything is sent, the validated result,
//! and their parts. They serialise with camelCase names (the API's DTOs and the cache use them
//! as they are).

use std::sync::Arc;

use gitaverse_ports::{Effort, ModelUsage, SecretBackend};
use serde::{Deserialize, Serialize};

/// The version of the prompt and its schema: part of the cache key and of the consent record.
pub const PROMPT_VERSION: u32 = 1;

/// The version of the exclusion rules (paths, contents, sizes): part of the cache key.
pub const EXCLUSION_RULES_VERSION: u32 = 1;

/// How the request reaches Claude (`analysis.backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AnalysisBackend {
    /// The Claude Code CLI in headless mode, with the user's own Claude Code login (the
    /// default). No key; no token count (the estimate stays local); the cost is the one the CLI
    /// reports, which a subscription may cover.
    #[default]
    #[serde(rename = "claude-code")]
    ClaudeCode,
    /// The Messages API with an API key from the environment or the keychain.
    #[serde(rename = "api-key")]
    ApiKey,
}

impl AnalysisBackend {
    /// The setting value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::ApiKey => "api-key",
        }
    }

    /// The backend called `text`.
    pub fn parse(text: &str) -> Option<Self> {
        [Self::ClaudeCode, Self::ApiKey]
            .into_iter()
            .find(|b| b.as_str() == text)
    }

    /// Results cached before the setting existed came from the API.
    pub(crate) const fn legacy() -> Self {
        Self::ApiKey
    }
}

/// Why a file is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExcludeReason {
    /// A binary file.
    Binary,
    /// Matched by the repository's ignore rules.
    Ignored,
    /// A path that usually holds secrets (`.env`, `*.pem`, `id_*`, ...).
    SecretPath,
    /// A line of its diff looks like a credential.
    SecretContent,
    /// A submodule.
    Submodule,
    /// Its diff is larger than the per-file limit.
    TooLarge,
    /// A lock file or minified output.
    Generated,
    /// Left out by the user.
    UserExcluded,
    /// Left out to fit the input token limit.
    OverBudget,
}

impl ExcludeReason {
    /// May the user send the file anyway? Binary, ignored, secret and submodule exclusions are
    /// final.
    pub const fn overridable(self) -> bool {
        matches!(self, Self::Generated | Self::TooLarge | Self::UserExcluded)
    }
}

/// Which rule excluded a file and where; never the matched text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcludeDetail {
    /// The rule's name (`anthropic-key`, `secret-path`, ...).
    pub rule: String,
    /// The line of the diff text (new numbering, old for a deleted line), for content rules.
    pub line: Option<u32>,
}

/// A file that is not sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Excluded {
    /// Repository-relative path.
    pub path: Arc<str>,
    /// Why.
    pub reason: ExcludeReason,
    /// The rule, for content and path rules.
    pub detail: Option<ExcludeDetail>,
    /// [`ExcludeReason::overridable`].
    pub overridable: bool,
}

/// A file that will be sent (its hunks only, never the whole file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    /// Repository-relative path.
    pub path: Arc<str>,
    /// Bytes of its rendered hunks.
    pub bytes: u64,
    /// Estimated input tokens of those bytes.
    pub est_tokens: u64,
    /// Its change-map layer.
    pub layer: Arc<str>,
}

/// Why consent is asked (again).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConsentReason {
    /// Nothing was ever sent from this repository.
    First,
    /// The prompt changed since the consent.
    PromptChanged,
    /// Another model.
    ModelChanged,
    /// Another effort.
    EffortChanged,
    /// More than twice the consented bytes.
    BytesDoubled,
    /// The upper cost estimate is above `analysis.confirmAboveUsd`.
    OverThreshold,
    /// The model's price is not known.
    UnknownCost,
    /// `analysis.alwaysConfirm` is on.
    AlwaysConfirm,
    /// Another backend (`analysis.backend`).
    BackendChanged,
    /// Flows ask before every request that sends (ADR-0009). [`AnalysisService`] never
    /// produces it.
    ///
    /// [`AnalysisService`]: crate::AnalysisService
    EveryRequest,
}

/// Whether the user must confirm before sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConsentNeed {
    /// The recorded consent covers this send.
    NotNeeded,
    /// Ask, with the reasons.
    Required {
        /// Why.
        reasons: Vec<ConsentReason>,
        /// Included paths outside the consented set.
        new_paths: u32,
    },
}

impl ConsentNeed {
    /// True when the user must confirm.
    pub fn required(&self) -> bool {
        matches!(self, Self::Required { .. })
    }
}

/// Whether analysis is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Enabled {
    /// Offered.
    On,
    /// Off for every repository.
    OffGlobal,
    /// Off for this repository.
    OffRepo,
}

/// Where the API key comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeySource {
    /// `ANTHROPIC_API_KEY`.
    Env,
    /// The keychain.
    Stored,
    /// No key.
    None,
}

/// The key's source and the keychain; never the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyStatus {
    /// Where the key used for the next send comes from.
    pub source: KeySource,
    /// The keychain.
    pub backend: SecretBackend,
}

/// A cost estimate in dollars; `None` fields mean the price is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostEstimate {
    /// Lowest estimate.
    pub low_usd: Option<f64>,
    /// Highest estimate.
    pub high_usd: Option<f64>,
}

impl CostEstimate {
    /// An unknown cost.
    pub const UNKNOWN: Self = Self {
        low_usd: None,
        high_usd: None,
    };

    /// True when the price is known.
    pub fn is_known(&self) -> bool {
        self.high_usd.is_some()
    }
}

/// Everything that was cut to stay within a budget. Every cut is shown to the user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a report of independent limits, each shown as its own coverage line"
)]
#[serde(rename_all = "camelCase")]
pub struct Cuts {
    /// Files parsed exactly, by heuristics, and by the hunk-header fallback.
    pub parsed: u32,
    /// See [`parsed`](Self::parsed).
    pub heuristic: u32,
    /// See [`parsed`](Self::parsed).
    pub fallback: u32,
    /// Files the extractor skipped as too large.
    pub evidence_skipped: Vec<Arc<str>>,
    /// The extractor's symbol limit was hit.
    pub symbols_truncated: bool,
    /// The extractor's link limit was hit.
    pub links_truncated: bool,
    /// The extractor's total byte limit was hit.
    pub evidence_bytes_truncated: bool,
    /// The dependent search stopped at its file limit.
    pub dependents_files_capped: bool,
    /// The dependent search stopped at its byte limit.
    pub dependents_bytes_capped: bool,
    /// More dependent candidates were found than are listed.
    pub dependents_ids_capped: bool,
    /// Files left out as too large.
    pub too_large: Vec<Arc<str>>,
    /// Files left out to fit the input token limit.
    pub over_budget: Vec<Arc<str>>,
}

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Reading the change.
    Collecting,
    /// Extracting the evidence.
    Evidence,
    /// Searching unchanged code for dependents.
    Dependents,
    /// The secret scan of the rendered prompt.
    Scanning,
    /// Counting the input tokens with the API.
    Counting,
    /// The request is sent; waiting for the answer (cancelling no longer refunds).
    Waiting,
    /// Checking the answer against the evidence.
    Validating,
    /// Finished.
    Done,
}

/// A reviewer's local mark on a claim. Never set unless the user sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mark {
    /// No mark.
    #[default]
    None,
    /// "Looks right".
    LooksRight,
    /// "Open issue".
    OpenIssue,
}

/// What [`AnalysisService::prepare`](crate::AnalysisService::prepare) shows before sending:
/// exactly which files go, which do not and why, and what it may cost. Nothing has left the
/// machine when it exists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisPlan {
    /// The prepared prompt's id ([`AnalysisService::run`](crate::AnalysisService::run) sends
    /// exactly that prompt).
    pub plan_id: String,
    /// Files that go.
    pub included: Vec<PlannedFile>,
    /// Files that do not, with the reason.
    pub excluded: Vec<Excluded>,
    /// Bytes of the whole rendered prompt.
    pub bytes: u64,
    /// Estimated input tokens.
    pub est_input_tokens: u64,
    /// Estimated output tokens (thinking included), lowest and highest.
    pub est_output_tokens: (u64, u64),
    /// Estimated cost.
    pub est_cost: CostEstimate,
    /// The model.
    pub model: String,
    /// The effort.
    pub effort: Effort,
    /// The output cap.
    pub max_tokens: u32,
    /// The backend that will send it.
    pub backend: AnalysisBackend,
    /// The spending cap passed to a backend that enforces one (the Claude Code CLI's
    /// `--max-budget-usd`), in dollars; `None` for the API backend.
    pub budget_usd: Option<f64>,
    /// Whether the user must confirm.
    pub consent: ConsentNeed,
    /// Whether analysis is offered.
    pub enabled: Enabled,
    /// The key's source; `None` for the Claude Code backend, which needs no key (the keychain is
    /// not touched).
    pub key: Option<KeyStatus>,
    /// A cached result exists for this change (running costs nothing).
    pub cached: bool,
    /// Cuts known before sending.
    pub cuts: Cuts,
}

/// A line range: `start` and a line count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineSpan {
    /// First line (1-based).
    pub start: u32,
    /// Line count (0 for an empty side).
    pub lines: u32,
}

impl LineSpan {
    /// The last line.
    pub fn end(&self) -> u32 {
        (self.start + self.lines).saturating_sub(1)
    }

    /// True when `a..=b` lies inside the span.
    pub fn covers(&self, a: u32, b: u32) -> bool {
        self.lines > 0 && a <= b && a >= self.start && b <= self.end()
    }
}

/// How sure the extractor is of an evidence record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceConfidence {
    /// Parsed.
    Exact,
    /// Scanned.
    Heuristic,
    /// Named from a hunk header.
    Guess,
}

/// One citable evidence record, as stored with a result: what the UI needs to reveal a claim
/// (paths and stored line ranges; the diff is never recomputed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CatalogueEntry {
    /// A changed file (`F`).
    #[serde(rename_all = "camelCase")]
    File {
        /// The id.
        id: String,
        /// Path.
        path: Arc<str>,
        /// `added`, `modified`, `deleted`, `renamed`, ...
        status: String,
        /// Change-map layer.
        layer: Arc<str>,
        /// Added lines.
        add: u32,
        /// Deleted lines.
        del: u32,
    },
    /// A hunk (`H`).
    #[serde(rename_all = "camelCase")]
    Hunk {
        /// The id.
        id: String,
        /// The file id.
        file: String,
        /// The file's path.
        path: Arc<str>,
        /// Index within the file.
        index: u32,
        /// Old range.
        old: LineSpan,
        /// New range.
        new: LineSpan,
        /// The hunk only deletes lines.
        pure_deletion: bool,
    },
    /// A changed symbol (`S`).
    #[serde(rename_all = "camelCase")]
    Symbol {
        /// The id.
        id: String,
        /// The file id.
        file: String,
        /// The file's path.
        path: Arc<str>,
        /// Name.
        name: Arc<str>,
        /// `fn`, `struct`, ...
        kind: String,
        /// `added`, `removed`, `renamed`, `modified`.
        change: String,
        /// Public.
        public: bool,
        /// Old range.
        old: Option<LineSpan>,
        /// New range.
        new: Option<LineSpan>,
        /// Confidence.
        confidence: EvidenceConfidence,
    },
    /// A link between changed code (`E`).
    #[serde(rename_all = "camelCase")]
    Link {
        /// The id.
        id: String,
        /// Source id.
        from: String,
        /// Target id.
        to: String,
        /// `calls`, `uses`, ...
        kind: String,
        /// Where (file path).
        path: Arc<str>,
        /// Where (new line).
        line: u32,
        /// Confidence.
        confidence: EvidenceConfidence,
    },
    /// Unchanged code that may be affected (`D`): a text-match candidate.
    #[serde(rename_all = "camelCase")]
    Dependent {
        /// The id.
        id: String,
        /// The changed symbol it depends on.
        symbol: String,
        /// Path.
        path: Arc<str>,
        /// Line.
        line: u32,
        /// What matched.
        label: Arc<str>,
        /// `structural`, `qualified` or `bare`.
        strength: String,
    },
}

impl CatalogueEntry {
    /// The entry's id.
    pub fn id(&self) -> &str {
        match self {
            Self::File { id, .. }
            | Self::Hunk { id, .. }
            | Self::Symbol { id, .. }
            | Self::Link { id, .. }
            | Self::Dependent { id, .. } => id,
        }
    }

    /// The entry's confidence (files, hunks and dependents are exact facts of the diff or a
    /// text match).
    pub fn confidence(&self) -> EvidenceConfidence {
        match self {
            Self::Symbol { confidence, .. } | Self::Link { confidence, .. } => *confidence,
            Self::File { .. } | Self::Hunk { .. } | Self::Dependent { .. } => {
                EvidenceConfidence::Exact
            }
        }
    }
}

/// The model's risk call, shown only as "AI opinion".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiRisk {
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// The model gave none, or an unknown value.
    Unknown,
}

/// Deterministic signals shown next to the AI opinion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signals {
    /// Public symbols removed or renamed.
    pub removed_public: u32,
    /// Hunks no tour step covers.
    pub uncovered_hunks: u32,
    /// Share of symbols and links that are heuristic or guessed, in permille.
    pub approximate_permille: u32,
    /// Dependent candidates.
    pub candidates: u32,
}

/// The one-paragraph verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    /// The paragraph (plain text).
    pub summary: String,
    /// The model's risk call.
    pub ai_risk: AiRisk,
    /// Cited ids.
    pub evidence: Vec<String>,
    /// The deterministic signals.
    pub signals: Signals,
}

/// A claim's text, its cited evidence and its stable id (for marks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    /// Stable id: a hash of the board, title and evidence.
    pub claim_id: String,
    /// Title (at most 200 characters).
    pub title: String,
    /// Body (at most 1 200 characters).
    pub detail: String,
    /// Second text: `replaced_by` of a lost item, `after` of a changed one.
    pub extra: String,
    /// Cited ids.
    pub evidence: Vec<String>,
}

/// A dependent the model kept, with why its behaviour changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependentClaim {
    /// Stable id.
    pub claim_id: String,
    /// The `D` id.
    pub id: String,
    /// Why.
    pub why: String,
    /// Cited ids.
    pub evidence: Vec<String>,
}

/// One step of a chain of effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainStep {
    /// The step.
    pub text: String,
    /// Cited ids (at least one `E` link).
    pub evidence: Vec<String>,
}

/// A chain of effect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chain {
    /// Stable id.
    pub claim_id: String,
    /// Title.
    pub title: String,
    /// Steps (at least two, each continuing the previous one's link).
    pub steps: Vec<ChainStep>,
}

/// Board B.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Impact {
    /// Kept dependents.
    pub dependents: Vec<DependentClaim>,
    /// Chains of effect.
    pub chains: Vec<Chain>,
}

/// A public symbol the change removed or renamed, listed from the evidence (never by the
/// model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedPublic {
    /// The `S` id.
    pub symbol: String,
    /// Name.
    pub name: Arc<str>,
    /// Path.
    pub path: Arc<str>,
    /// One of the model's `lost` items cites it.
    pub mentioned: bool,
}

/// Board C.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    /// Gained.
    pub gained: Vec<Claim>,
    /// Lost (`extra` is "replaced by").
    pub lost: Vec<Claim>,
    /// Changed (`detail` is before, `extra` after).
    pub changed: Vec<Claim>,
    /// Needs a human look (`detail` is the reason).
    pub needs_review: Vec<Claim>,
    /// Removed public symbols, from the evidence.
    pub removed_public: Vec<RemovedPublic>,
}

/// A tour chapter's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChapterKind {
    /// Contracts (ports, APIs, DTOs).
    Contracts,
    /// Core logic.
    Core,
    /// State stores.
    Store,
    /// User interface.
    Ui,
    /// Tests.
    Tests,
    /// Docs.
    Docs,
    /// Anything else.
    Other,
}

/// How a chapter is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReadMode {
    /// Read closely.
    Read,
    /// Skim.
    Skim,
    /// Listed only.
    Skip,
}

/// A tour step: a hunk, a note pinned to lines, a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TourStep {
    /// The `H` id.
    pub hunk: String,
    /// First line (new numbering; old for a pure deletion).
    pub line_start: u32,
    /// Last line.
    pub line_end: u32,
    /// The note.
    pub note: String,
    /// One question for the reviewer.
    pub question: String,
    /// Cited ids.
    pub evidence: Vec<String>,
}

/// A tour chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    /// Kind.
    pub kind: ChapterKind,
    /// Title.
    pub title: String,
    /// Mode.
    pub mode: ReadMode,
    /// Steps.
    pub steps: Vec<TourStep>,
}

/// Board D.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tour {
    /// The model's chapters.
    pub chapters: Vec<Chapter>,
    /// Every hunk no surviving step cites, in file order (the automatic "Not covered by the
    /// tour" chapter).
    pub uncovered: Vec<String>,
}

/// Claims dropped per board (unknown or unsuitable evidence, malformed items).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    /// Impact board.
    pub impact: u32,
    /// Ledger board.
    pub ledger: u32,
    /// Tour board.
    pub tour: u32,
    /// The verdict (0 or 1).
    pub verdict: u32,
}

impl Dropped {
    /// Every dropped claim.
    pub fn total(&self) -> u32 {
        self.impact + self.ledger + self.tour + self.verdict
    }
}

/// A validated analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    /// The cache key (marks are stored under it).
    pub result_key: String,
    /// The model asked for.
    pub requested_model: String,
    /// The model that answered.
    pub served_model: String,
    /// A fallback model answered.
    pub fallback_used: bool,
    /// The effort.
    pub effort: Effort,
    /// The verdict.
    pub verdict: Verdict,
    /// Board B.
    pub impact: Impact,
    /// Board C.
    pub ledger: Ledger,
    /// Board D.
    pub tour: Tour,
    /// Dropped claims.
    pub dropped: Dropped,
    /// Texts shortened to the display limits.
    pub truncated_text: u32,
    /// Token counts.
    pub usage: ModelUsage,
    /// The API's count of the input, when it was counted (never for the Claude Code backend).
    pub exact_input_tokens: Option<u64>,
    /// Cost: the backend's own report when [`cost_reported`](Self::cost_reported), else an
    /// estimate from the price table (`None`: unknown price).
    pub cost_usd: Option<f64>,
    /// The backend that produced it (results cached before the setting existed came from the
    /// API).
    #[serde(default = "AnalysisBackend::legacy")]
    pub backend: AnalysisBackend,
    /// `cost_usd` is what the backend reported (the Claude Code CLI's `total_cost_usd`, which a
    /// subscription may cover), not a local estimate.
    #[serde(default)]
    pub cost_reported: bool,
    /// When it was made (ms since the epoch).
    pub created_at_ms: u64,
    /// What was cut.
    pub cuts: Cuts,
    /// The citable evidence.
    pub catalogue: Vec<CatalogueEntry>,
}

impl AnalysisResult {
    /// The catalogue entry `id`.
    pub fn entry(&self, id: &str) -> Option<&CatalogueEntry> {
        self.catalogue.iter().find(|e| e.id() == id)
    }
}
