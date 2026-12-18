//! "Analyse with Claude" in the view model (Rust addition, ADR-0007; boards B, C and D of the
//! change map): the records the boards, the consent dialog and the settings dialog render, and
//! the pure functions behind them.
//!
//! The records mirror the core's `AnalysisPlan` and `AnalysisResult` (`gitaverse-app-analysis`)
//! without serde: `gitaverse-ui-repo` maps the API's DTOs into them, and [`crate::demo`] builds
//! one offline. The trust model shows here too: every claim cites evidence ids of the
//! [`Catalogue`] (the deterministic evidence of the request), the boards reveal a claim by the
//! catalogue's stored line ranges ([`claim_target`]), evidence that is only approximate is
//! labelled ([`claim_caveat`]), unchanged code is always a text-match candidate, and model text
//! copied out as PR notes is neutralised ([`pr_notes`]).
//!
//! - [`impact_layout`]: board B's columns, nodes and edges, bounded (80 nodes, 200 edges).
//! - [`tour_flat`], [`tour_step`], [`tour_progress`]: board D's reading order, with the
//!   automatic "Not covered by the tour" chapter last.
//! - [`pr_notes`]: board C as Markdown that cannot link, mention or inject HTML.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;

use gitaverse_change_map::LayerMap;

use crate::state::{FileArea, FileSource, SelectedFile};
use crate::types::FileStatus;

/// How sure the extractor is of an evidence record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Confidence {
    /// Parsed.
    #[default]
    Exact,
    /// Scanned (shown as "approximate").
    Heuristic,
    /// Named from a hunk header (shown as "approximate"; a claim resting only on guesses gets
    /// a caveat).
    Guess,
}

impl Confidence {
    /// True for heuristic and guessed evidence.
    pub fn approximate(self) -> bool {
        self != Self::Exact
    }
}

/// A line range: the first line (1-based) and a line count (0 for an empty side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LineRange {
    /// First line.
    pub start: u32,
    /// Line count.
    pub lines: u32,
}

impl LineRange {
    /// A range of `lines` lines from `start`.
    pub const fn new(start: u32, lines: u32) -> Self {
        Self { start, lines }
    }

    /// The last line (the first for an empty range).
    pub fn end(&self) -> u32 {
        (self.start + self.lines).saturating_sub(1).max(self.start)
    }

    /// True when `line` lies inside the range.
    pub fn contains(&self, line: u32) -> bool {
        self.lines > 0 && line >= self.start && line <= self.end()
    }
}

/// Which side of a diff a line range numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The old file (a pure deletion, a removed symbol).
    Old,
    /// The new file.
    New,
}

/// One citable evidence record (the core's `CatalogueEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A changed file (`F`).
    File {
        /// The id.
        id: Arc<str>,
        /// Path.
        path: Arc<str>,
        /// Status.
        status: FileStatus,
        /// Change-map layer.
        layer: Arc<str>,
        /// Added lines.
        add: u32,
        /// Deleted lines.
        del: u32,
    },
    /// A hunk (`H`).
    Hunk {
        /// The id.
        id: Arc<str>,
        /// The file id.
        file: Arc<str>,
        /// The file's path.
        path: Arc<str>,
        /// Index within the file.
        index: u32,
        /// Old range.
        old: LineRange,
        /// New range.
        new: LineRange,
        /// The hunk only deletes lines.
        pure_deletion: bool,
    },
    /// A changed symbol (`S`).
    Symbol {
        /// The id.
        id: Arc<str>,
        /// The file id.
        file: Arc<str>,
        /// The file's path.
        path: Arc<str>,
        /// Name.
        name: Arc<str>,
        /// `fn`, `struct`, ...
        kind: Arc<str>,
        /// `added`, `removed`, `renamed`, `modified`.
        change: Arc<str>,
        /// Public.
        public: bool,
        /// Old range.
        old: Option<LineRange>,
        /// New range.
        new: Option<LineRange>,
        /// Confidence.
        confidence: Confidence,
    },
    /// A link between changed code (`E`).
    Link {
        /// The id.
        id: Arc<str>,
        /// Source id (`S` or `F`).
        from: Arc<str>,
        /// Target id (`S`).
        to: Arc<str>,
        /// `calls`, `uses`, `imports`, `implements`, `tests`, ...
        kind: Arc<str>,
        /// Where (file path).
        path: Arc<str>,
        /// Where (new line).
        line: u32,
        /// Confidence.
        confidence: Confidence,
    },
    /// Unchanged code whose behaviour may change (`D`): always a text-match candidate.
    Dependent {
        /// The id.
        id: Arc<str>,
        /// The changed symbol it depends on.
        symbol: Arc<str>,
        /// Path.
        path: Arc<str>,
        /// Line.
        line: u32,
        /// What matched (`impl GitBridge for RepoBridge`).
        label: Arc<str>,
        /// `structural`, `qualified` or `bare`.
        strength: Arc<str>,
    },
}

impl Entry {
    /// The id.
    pub fn id(&self) -> &Arc<str> {
        match self {
            Self::File { id, .. }
            | Self::Hunk { id, .. }
            | Self::Symbol { id, .. }
            | Self::Link { id, .. }
            | Self::Dependent { id, .. } => id,
        }
    }

    /// The confidence (files, hunks and dependents are facts of the diff or a text match).
    pub fn confidence(&self) -> Confidence {
        match self {
            Self::Symbol { confidence, .. } | Self::Link { confidence, .. } => *confidence,
            Self::File { .. } | Self::Hunk { .. } | Self::Dependent { .. } => Confidence::Exact,
        }
    }

    /// The path the record is in.
    pub fn path(&self) -> &Arc<str> {
        match self {
            Self::File { path, .. }
            | Self::Hunk { path, .. }
            | Self::Symbol { path, .. }
            | Self::Link { path, .. }
            | Self::Dependent { path, .. } => path,
        }
    }
}

/// The evidence of one request, by id. Shared: cloning copies two `Arc`s.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalogue {
    entries: Arc<[Entry]>,
    index: Arc<HashMap<Arc<str>, usize>>,
}

impl Catalogue {
    /// A catalogue of `entries` (a later duplicate id is ignored).
    pub fn new(entries: Vec<Entry>) -> Self {
        let mut index = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            index.entry(Arc::clone(e.id())).or_insert(i);
        }
        Self {
            entries: entries.into(),
            index: Arc::new(index),
        }
    }

    /// The entry `id`.
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.index.get(id).and_then(|&i| self.entries.get(i))
    }

    /// Every entry, in catalogue order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The file entry `id` of a record (`F` itself, or the file of an `H` or `S`).
    pub fn file_of(&self, id: &str) -> Option<&Entry> {
        match self.get(id)? {
            e @ Entry::File { .. } => Some(e),
            Entry::Hunk { file, .. } | Entry::Symbol { file, .. } => self.get(file),
            Entry::Link { from, .. } => self.file_of(from),
            Entry::Dependent { .. } => None,
        }
    }

    /// The hunks of file `file`, in order.
    pub fn hunks_of(&self, file: &str) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |e| matches!(e, Entry::Hunk { file: f, .. } if &**f == file))
    }
}

/// The model's risk call, shown only as "AI opinion".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AiRisk {
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// None, or an unknown value.
    #[default]
    Unknown,
}

impl AiRisk {
    /// `low`, `medium`, `high`, `unknown`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Unknown => "unknown",
        }
    }
}

/// Deterministic signals shown next to the AI opinion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Verdict {
    /// The paragraph (plain text).
    pub summary: Arc<str>,
    /// The model's risk call.
    pub ai_risk: AiRisk,
    /// Cited ids.
    pub evidence: Vec<Arc<str>>,
    /// The deterministic signals.
    pub signals: Signals,
}

/// A ledger claim.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Claim {
    /// Stable id (marks are stored under it).
    pub claim_id: Arc<str>,
    /// Title.
    pub title: Arc<str>,
    /// Body: the detail, the "before" of a changed item, the reason of a review item.
    pub detail: Arc<str>,
    /// Second text: "replaced by" of a lost item, "after" of a changed one.
    pub extra: Arc<str>,
    /// Cited ids.
    pub evidence: Vec<Arc<str>>,
}

/// A dependent the model kept, with why its behaviour changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DependentClaim {
    /// Stable id.
    pub claim_id: Arc<str>,
    /// The `D` id.
    pub id: Arc<str>,
    /// Why.
    pub why: Arc<str>,
    /// Cited ids.
    pub evidence: Vec<Arc<str>>,
}

/// One step of a chain of effect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChainStep {
    /// The step.
    pub text: Arc<str>,
    /// Cited ids (at least one `E` link).
    pub evidence: Vec<Arc<str>>,
}

/// A chain of effect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chain {
    /// Stable id.
    pub claim_id: Arc<str>,
    /// Title.
    pub title: Arc<str>,
    /// Steps.
    pub steps: Vec<ChainStep>,
}

/// Board B's claims.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImpactMap {
    /// Kept dependents.
    pub dependents: Vec<DependentClaim>,
    /// Chains of effect.
    pub chains: Vec<Chain>,
}

/// A public symbol the change removed or renamed, listed from the evidence (never by the
/// model).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemovedPublic {
    /// The `S` id.
    pub symbol: Arc<str>,
    /// Name.
    pub name: Arc<str>,
    /// Path.
    pub path: Arc<str>,
    /// One of the model's `lost` items cites it.
    pub mentioned: bool,
}

/// Board C.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ledger {
    /// Gained.
    pub gained: Vec<Claim>,
    /// Lost (`extra` is "replaced by").
    pub lost: Vec<Claim>,
    /// Changed (`detail` before, `extra` after).
    pub changed: Vec<Claim>,
    /// Needs a human look (`detail` is the reason).
    pub needs_review: Vec<Claim>,
    /// Removed public symbols, from the evidence.
    pub removed_public: Vec<RemovedPublic>,
}

/// A tour chapter's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChapterKind {
    /// Contracts.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadMode {
    /// Read closely.
    Read,
    /// Skim (collapsed until opened).
    Skim,
    /// Listed only.
    Skip,
}

impl ReadMode {
    /// `read`, `skim`, `skip`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Skim => "skim",
            Self::Skip => "skip",
        }
    }
}

/// A tour step: a hunk, a note pinned to lines, a question.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TourStep {
    /// The `H` id.
    pub hunk: Arc<str>,
    /// First line (new numbering; old for a pure deletion).
    pub line_start: u32,
    /// Last line.
    pub line_end: u32,
    /// The note.
    pub note: Arc<str>,
    /// One question for the reviewer.
    pub question: Arc<str>,
    /// Cited ids.
    pub evidence: Vec<Arc<str>>,
}

/// A tour chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    /// Kind.
    pub kind: ChapterKind,
    /// Title.
    pub title: Arc<str>,
    /// Mode.
    pub mode: ReadMode,
    /// Steps.
    pub steps: Vec<TourStep>,
}

/// Board D.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tour {
    /// The model's chapters.
    pub chapters: Vec<Chapter>,
    /// Every hunk no step cites, in file order (the automatic last chapter).
    pub uncovered: Vec<Arc<str>>,
}

/// Claims dropped per board (unknown or unsuitable evidence, malformed items).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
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

/// Everything cut to stay within a budget (the core's `Cuts`); each cut is a coverage line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a report of independent limits, each shown as its own coverage line"
)]
pub struct Cuts {
    /// Files parsed exactly.
    pub parsed: u32,
    /// Files scanned by heuristics.
    pub heuristic: u32,
    /// Files named from hunk headers only.
    pub fallback: u32,
    /// Files the extractor skipped as too large.
    pub evidence_skipped: Vec<Arc<str>>,
    /// The symbol limit was hit.
    pub symbols_truncated: bool,
    /// The link limit was hit.
    pub links_truncated: bool,
    /// The extractor's byte limit was hit.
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

/// One coverage line of the footer: a cut, and the files it concerns (expandable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageLine {
    /// Stable key (element ids).
    pub key: &'static str,
    /// The sentence.
    pub text: String,
    /// The files it lists.
    pub files: Vec<Arc<str>>,
}

impl Cuts {
    /// The coverage lines, one per cut; `truncated_text` adds "N long texts shortened".
    pub fn coverage(&self, truncated_text: u32) -> Vec<CoverageLine> {
        let mut out = Vec::new();
        let mut line = |key, text: String, files: &[Arc<str>]| {
            out.push(CoverageLine {
                key,
                text,
                files: files.to_vec(),
            });
        };
        if self.dependents_files_capped {
            line(
                "dependents-files",
                "Dependent search incomplete: 2,000-file limit".to_owned(),
                &[],
            );
        }
        if self.dependents_bytes_capped {
            line(
                "dependents-bytes",
                "Dependent search incomplete: 32 MiB limit".to_owned(),
                &[],
            );
        }
        if self.dependents_ids_capped {
            line(
                "dependents-ids",
                "More dependent candidates were found than are listed".to_owned(),
                &[],
            );
        }
        if !self.over_budget.is_empty() {
            line(
                "over-budget",
                format!(
                    "{} left out over the token limit",
                    files_text(self.over_budget.len())
                ),
                &self.over_budget,
            );
        }
        if !self.too_large.is_empty() {
            line(
                "too-large",
                format!("{} left out as too large", files_text(self.too_large.len())),
                &self.too_large,
            );
        }
        if !self.evidence_skipped.is_empty() {
            line(
                "evidence-skipped",
                format!(
                    "{} not parsed (too large for the extractor)",
                    files_text(self.evidence_skipped.len())
                ),
                &self.evidence_skipped,
            );
        }
        if self.symbols_truncated {
            line("symbols", "Symbols truncated".to_owned(), &[]);
        }
        if self.links_truncated {
            line("links", "Links truncated".to_owned(), &[]);
        }
        if self.evidence_bytes_truncated {
            line(
                "evidence-bytes",
                "Evidence stopped at its byte limit".to_owned(),
                &[],
            );
        }
        if truncated_text > 0 {
            line(
                "texts",
                format!(
                    "{truncated_text} long {} shortened",
                    if truncated_text == 1 { "text" } else { "texts" }
                ),
                &[],
            );
        }
        out
    }
}

fn files_text(n: usize) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

/// Token counts of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Usage {
    /// Uncached input tokens.
    pub input: u64,
    /// Output tokens (thinking included).
    pub output: u64,
    /// Input tokens written to the prompt cache.
    pub cache_creation: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read: u64,
}

/// The analysis depth (`analysis.effort`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Effort {
    /// `low`.
    Low,
    /// `medium` (the default).
    #[default]
    Medium,
    /// `high`.
    High,
    /// `xhigh`.
    XHigh,
    /// `max`.
    Max,
}

impl Effort {
    /// Every level, lowest first.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::XHigh, Self::Max];

    /// The wire and setting value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// The level of a wire value.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }

    /// The next lower level (`None` at `low`): "Retry at lower effort".
    pub fn lower(self) -> Option<Self> {
        match self {
            Self::Low => None,
            Self::Medium => Some(Self::Low),
            Self::High => Some(Self::Medium),
            Self::XHigh => Some(Self::High),
            Self::Max => Some(Self::XHigh),
        }
    }

    /// The label (`Medium`, `Extra high`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "Extra high",
            Self::Max => "Max",
        }
    }
}

/// How the request reaches Claude (`analysis.backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Backend {
    /// The Claude Code CLI with the user's own login (the default).
    #[default]
    ClaudeCode,
    /// The Anthropic API with an API key.
    ApiKey,
}

impl Backend {
    /// Both, in the order the settings dialog lists them.
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::ApiKey];

    /// The setting value (`claude-code`, `api-key`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::ApiKey => "api-key",
        }
    }

    /// The backend of a setting value.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == s)
    }

    /// The label of the settings dialog's choice.
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code (your login)",
            Self::ApiKey => "Anthropic API key",
        }
    }

    /// One line on what the choice means.
    pub fn hint(self) -> &'static str {
        match self {
            Self::ClaudeCode => {
                "Runs the Claude Code CLI on this computer with your own login; no API key. Usage may be covered by your subscription."
            }
            Self::ApiKey => "Calls the Anthropic API with your key, billed to your API account.",
        }
    }
}

/// Whether the Claude Code CLI is logged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CliLogin {
    /// Logged in.
    LoggedIn,
    /// Not logged in.
    LoggedOut,
    /// It did not say.
    Unknown,
}

/// The Claude Code CLI's status in the settings dialog: checked when the dialog opens and on
/// "Check", never otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum CliStatus {
    /// Not checked yet.
    #[default]
    Unchecked,
    /// Being checked.
    Checking,
    /// Not installed, or not on the searched path.
    NotFound,
    /// Installed.
    Found {
        /// Its version line, when it answered.
        version: Option<Arc<str>>,
        /// Logged in or not.
        login: CliLogin,
        /// How it authenticates (`claude.ai`), never an account name.
        auth_method: Option<Arc<str>>,
    },
    /// The check failed.
    Failed(Arc<str>),
}

/// Where to read how to install Claude Code.
pub const CLAUDE_CODE_SETUP_URL: &str = "https://docs.claude.com/en/docs/claude-code/setup";

impl CliStatus {
    /// The status line of the settings dialog.
    pub fn describe(&self) -> String {
        match self {
            Self::Unchecked => "Not checked yet".to_owned(),
            Self::Checking => "Checking Claude Code…".to_owned(),
            Self::NotFound => format!(
                "Claude Code CLI not found. Install it ({CLAUDE_CODE_SETUP_URL}), run `claude` once to log in, and make sure `claude` is on PATH, in ~/.local/bin or in ~/.claude/local."
            ),
            Self::Found {
                version,
                login,
                auth_method,
            } => {
                let v = version.as_deref().unwrap_or("version unknown");
                match login {
                    CliLogin::LoggedIn => match auth_method {
                        Some(m) => format!("Claude Code {v}: logged in ({m})"),
                        None => format!("Claude Code {v}: logged in"),
                    },
                    CliLogin::LoggedOut => format!(
                        "Claude Code {v}: not logged in. Run `claude` in a terminal and log in."
                    ),
                    CliLogin::Unknown => format!("Claude Code {v}: login status unknown"),
                }
            }
            Self::Failed(message) => format!("Could not check Claude Code: {message}"),
        }
    }

    /// True when the CLI was found and said it is logged in.
    pub fn ready(&self) -> bool {
        matches!(
            self,
            Self::Found {
                login: CliLogin::LoggedIn,
                ..
            }
        )
    }
}

/// Which model answered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelInfo {
    /// The model asked for.
    pub requested: Arc<str>,
    /// The model that answered.
    pub served: Arc<str>,
    /// A fallback model answered.
    pub fallback_used: bool,
    /// The effort.
    pub effort: Effort,
}

/// What an analysis was made for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AnalysisTarget {
    /// A commit against its first parent.
    Commit(String),
    /// The staged or unstaged changes.
    Wip(FileArea),
}

impl AnalysisTarget {
    /// A stable key (`c:<oid>`, `wip:staged`).
    pub fn key(&self) -> String {
        match self {
            Self::Commit(oid) => format!("c:{oid}"),
            Self::Wip(FileArea::Staged) => "wip:staged".to_owned(),
            Self::Wip(FileArea::Unstaged) => "wip:unstaged".to_owned(),
        }
    }
}

/// A validated analysis (the core's `AnalysisResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// What it was made for.
    pub target: AnalysisTarget,
    /// The cache key (marks are stored under it).
    pub result_key: Arc<str>,
    /// The models and effort.
    pub model: ModelInfo,
    /// The verdict.
    pub verdict: Verdict,
    /// Board B.
    pub impact: ImpactMap,
    /// Board C.
    pub ledger: Ledger,
    /// Board D.
    pub tour: Tour,
    /// Dropped claims.
    pub dropped: Dropped,
    /// Texts shortened to the display limits.
    pub truncated_text: u32,
    /// Token counts.
    pub usage: Usage,
    /// The API's count of the input, when it was counted.
    pub exact_input_tokens: Option<u64>,
    /// Cost in dollars; `None` when the price is unknown.
    pub cost_usd: Option<f64>,
    /// The backend that produced it.
    pub backend: Backend,
    /// `cost_usd` is what the backend reported (Claude Code), not a local estimate.
    pub cost_reported: bool,
    /// When it was made (ms since the epoch).
    pub created_at_ms: u64,
    /// What was cut.
    pub cuts: Cuts,
    /// The citable evidence.
    pub catalogue: Catalogue,
}

impl Analysis {
    /// Claims shown on the boards (ledger items, kept dependents, chains, tour steps).
    pub fn claim_count(&self) -> usize {
        let l = &self.ledger;
        l.gained.len()
            + l.lost.len()
            + l.changed.len()
            + l.needs_review.len()
            + self.impact.dependents.len()
            + self.impact.chains.len()
            + self
                .tour
                .chapters
                .iter()
                .map(|c| c.steps.len())
                .sum::<usize>()
    }
}

/// A reviewer's local mark on a claim. Never set unless the user sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mark {
    /// No mark.
    #[default]
    None,
    /// "Looks right".
    LooksRight,
    /// "Open issue".
    OpenIssue,
}

impl Mark {
    /// `none`, `looksRight`, `openIssue` (the API's names).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::LooksRight => "looksRight",
            Self::OpenIssue => "openIssue",
        }
    }
}

/// Where a run is (the core's `analysis.progress` phases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// Sent; waiting for the answer (cancelling no longer refunds).
    Waiting,
    /// Checking the answer against the evidence.
    Validating,
    /// Finished.
    Done,
}

impl Phase {
    /// The phase of a wire name (`collecting`, `waiting`, ...).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "collecting" => Self::Collecting,
            "evidence" => Self::Evidence,
            "dependents" => Self::Dependents,
            "scanning" => Self::Scanning,
            "counting" => Self::Counting,
            "waiting" => Self::Waiting,
            "validating" => Self::Validating,
            "done" => Self::Done,
            _ => return None,
        })
    }

    /// The phase as the status card and the live region say it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Collecting => "Reading the change",
            Self::Evidence => "Extracting evidence",
            Self::Dependents => "Searching unchanged code",
            Self::Scanning => "Checking for secrets",
            Self::Counting => "Counting tokens",
            Self::Waiting => "Waiting for Claude",
            Self::Validating => "Checking the answer",
            Self::Done => "Done",
        }
    }

    /// The request has been sent: cancelling no longer refunds.
    pub fn sent(self) -> bool {
        matches!(self, Self::Waiting | Self::Validating | Self::Done)
    }

    /// Progress through the phases, 0 to 100.
    pub fn percent(self) -> f32 {
        match self {
            Self::Collecting => 5.0,
            Self::Evidence => 15.0,
            Self::Dependents => 25.0,
            Self::Scanning => 35.0,
            Self::Counting => 45.0,
            Self::Waiting => 60.0,
            Self::Validating => 90.0,
            Self::Done => 100.0,
        }
    }
}

// ------------------------------------------------------------------ plan and settings

/// Why a file is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExcludeReason {
    /// A binary file.
    Binary,
    /// Matched by the repository's ignore rules.
    Ignored,
    /// A path that usually holds secrets.
    SecretPath,
    /// A line looks like a credential.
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
    /// The reason as the dialog states it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Binary => "binary file",
            Self::Ignored => "ignored by the repository",
            Self::SecretPath => "path that usually holds secrets",
            Self::SecretContent => "a line looks like a credential",
            Self::Submodule => "submodule",
            Self::TooLarge => "diff too large",
            Self::Generated => "generated or lock file",
            Self::UserExcluded => "left out by you",
            Self::OverBudget => "over the token limit",
        }
    }

    /// May the user send the file anyway?
    pub fn overridable(self) -> bool {
        matches!(self, Self::Generated | Self::TooLarge | Self::UserExcluded)
    }
}

/// A file that will be sent (its hunks only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    /// Path.
    pub path: Arc<str>,
    /// Bytes of its rendered hunks.
    pub bytes: u64,
    /// Estimated input tokens.
    pub est_tokens: u64,
    /// Change-map layer.
    pub layer: Arc<str>,
}

/// A file that is not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedFile {
    /// Path.
    pub path: Arc<str>,
    /// Why.
    pub reason: ExcludeReason,
    /// The rule (`anthropic-key`, `secret-path`), never the matched text.
    pub rule: Option<Arc<str>>,
    /// The line of a content rule.
    pub line: Option<u32>,
    /// The user may send it anyway.
    pub overridable: bool,
}

impl ExcludedFile {
    /// "binary file", "a line looks like a credential (rule anthropic-key, line 12)".
    pub fn explanation(&self) -> String {
        match (&self.rule, self.line) {
            (Some(rule), Some(line)) => {
                format!("{} (rule {rule}, line {line})", self.reason.label())
            }
            (Some(rule), None) if self.reason == ExcludeReason::SecretContent => {
                format!("{} (rule {rule})", self.reason.label())
            }
            _ => self.reason.label().to_owned(),
        }
    }
}

/// Why consent is asked (again).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// The upper estimate is above the confirmation threshold.
    OverThreshold,
    /// The price is unknown.
    UnknownCost,
    /// "Always confirm before sending" is on.
    AlwaysConfirm,
    /// Another backend.
    BackendChanged,
    /// Flows ask before every request that sends (ADR-0009).
    EveryRequest,
}

impl ConsentReason {
    /// The reason as the dialog states it.
    pub fn label(self) -> &'static str {
        match self {
            Self::First => "First analysis in this repository",
            Self::PromptChanged => "Gitaverse's prompt changed",
            Self::ModelChanged => "Model changed",
            Self::EffortChanged => "Effort changed",
            Self::BytesDoubled => "More than twice as much as last time",
            Self::OverThreshold => "The estimate is above your confirmation limit",
            Self::UnknownCost => "The price of this model is unknown",
            Self::AlwaysConfirm => "Always confirm is on",
            Self::BackendChanged => "Backend changed",
            Self::EveryRequest => "Flows ask before every request",
        }
    }
}

/// Whether consent is needed, and why.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConsentAsk {
    /// Reasons; empty when the recorded consent covers the send.
    pub reasons: Vec<ConsentReason>,
    /// Included paths outside the consented set.
    pub new_paths: u32,
}

impl ConsentAsk {
    /// True when the user must confirm.
    pub fn required(&self) -> bool {
        !self.reasons.is_empty()
    }

    /// "Why you are seeing this again": the reasons and the new files, or `None` the first
    /// time and when nothing is asked.
    pub fn again_text(&self) -> Option<String> {
        if self.reasons.is_empty() || self.reasons.contains(&ConsentReason::First) {
            return None;
        }
        let mut parts: Vec<String> = self.reasons.iter().map(|r| r.label().to_owned()).collect();
        if self.new_paths > 0 {
            parts.push(format!(
                "{} new {} since last time",
                self.new_paths,
                if self.new_paths == 1 { "file" } else { "files" }
            ));
        }
        Some(parts.join("; "))
    }
}

/// Whether analysis is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Enabled {
    /// Offered.
    #[default]
    On,
    /// Off for every repository.
    OffGlobal,
    /// Off for this repository.
    OffRepo,
}

impl Enabled {
    /// Why the action is unavailable, `None` when it is offered.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::On => None,
            Self::OffGlobal => {
                Some("Analyse with Claude is turned off in the Claude analysis settings.")
            }
            Self::OffRepo => Some("Analyse with Claude is turned off for this repository."),
        }
    }
}

/// Where the API key comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KeySource {
    /// `ANTHROPIC_API_KEY`.
    Env,
    /// The keychain.
    Stored,
    /// No key.
    #[default]
    None,
    /// The demo needs none.
    Demo,
}

/// The keychain behind the stored key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyBackend {
    /// A keychain answered (`Secret Service`).
    Keychain(Arc<str>),
    /// No keychain: nothing can be stored.
    Unavailable(Arc<str>),
}

impl Default for KeyBackend {
    fn default() -> Self {
        Self::Unavailable(Arc::from("not checked yet"))
    }
}

/// The key's source and the keychain; never the key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct KeyStatus {
    /// Where the key used for the next send comes from.
    pub source: KeySource,
    /// The keychain.
    pub backend: KeyBackend,
}

impl KeyStatus {
    /// The status line of the settings dialog (never the key).
    pub fn describe(&self) -> String {
        match (&self.source, &self.backend) {
            (KeySource::Demo, _) => "Demo: no key needed".to_owned(),
            (KeySource::Env, _) => "Using ANTHROPIC_API_KEY from the environment".to_owned(),
            (KeySource::Stored, KeyBackend::Keychain(name)) => format!("Stored in {name}"),
            (KeySource::Stored, KeyBackend::Unavailable(_)) => "Stored in the keychain".to_owned(),
            (KeySource::None, KeyBackend::Keychain(name)) => {
                format!("No key yet; it will be stored in {name}")
            }
            (KeySource::None, KeyBackend::Unavailable(reason)) => format!(
                "No key. No keychain is available ({reason}); set ANTHROPIC_API_KEY instead."
            ),
        }
    }

    /// True when a key is available.
    pub fn has_key(&self) -> bool {
        self.source != KeySource::None
    }
}

/// What [`AnalysisPlan`] shows before anything is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisPlan {
    /// The prepared prompt's id.
    pub plan_id: Arc<str>,
    /// What it is for.
    pub target: AnalysisTarget,
    /// Files that go.
    pub included: Vec<PlannedFile>,
    /// Files that do not.
    pub excluded: Vec<ExcludedFile>,
    /// Bytes of the whole rendered prompt.
    pub bytes: u64,
    /// Estimated input tokens.
    pub est_input_tokens: u64,
    /// Estimated output tokens (thinking included), lowest and highest.
    pub est_output_tokens: (u64, u64),
    /// Estimated cost range in dollars; `None` when the price is unknown.
    pub est_cost_usd: Option<(f64, f64)>,
    /// The model.
    pub model: Arc<str>,
    /// The effort.
    pub effort: Effort,
    /// The output cap.
    pub max_tokens: u32,
    /// The backend that will send it.
    pub backend: Backend,
    /// The Claude Code CLI's spending cap in dollars (`--max-budget-usd`); `None` for the API.
    pub budget_usd: Option<f64>,
    /// Consent.
    pub consent: ConsentAsk,
    /// Whether analysis is offered.
    pub enabled: Enabled,
    /// The key's source; `None` for the Claude Code backend (no key).
    pub key: Option<KeyStatus>,
    /// A cached result exists (running costs nothing).
    pub cached: bool,
    /// Cuts known before sending.
    pub cuts: Cuts,
}

impl AnalysisPlan {
    /// "$0.04 to $0.36 (estimate)", or "unknown". The Claude Code backend has no exact count,
    /// so its estimate says it stays local.
    pub fn cost_text(&self) -> String {
        cost_text(self.est_cost_usd, self.backend)
    }

    /// The consent dialog's line on how the prompt is sent.
    pub fn backend_text(&self) -> String {
        backend_text(self.backend, self.budget_usd)
    }

    /// The Analyse button's tooltip: the local estimate.
    pub fn tooltip(&self) -> String {
        format!(
            "{} {}, about {} input tokens, cost {}",
            self.included.len(),
            if self.included.len() == 1 {
                "file"
            } else {
                "files"
            },
            thousands(self.est_input_tokens),
            self.cost_text()
        )
    }
}

/// "$0.04 to $0.36 (estimate)" for the estimated cost range `est` of a send with `backend`, or
/// "unknown". The Claude Code backend has no exact count, so its estimate says it stays local.
pub fn cost_text(est: Option<(f64, f64)>, backend: Backend) -> String {
    match (est, backend) {
        (Some((lo, hi)), Backend::ApiKey) => {
            format!("{} to {} (estimate)", usd(lo), usd(hi))
        }
        (Some((lo, hi)), Backend::ClaudeCode) => {
            format!("{} to {} (local estimate)", usd(lo), usd(hi))
        }
        (None, _) => "unknown".to_owned(),
    }
}

/// The consent dialog's line on how a prompt is sent with `backend`, and the Claude Code CLI's
/// spending cap `budget_usd`.
pub fn backend_text(backend: Backend, budget_usd: Option<f64>) -> String {
    match backend {
        Backend::ClaudeCode => {
            let cap = budget_usd
                .map(|b| format!(", stopped at {}", usd(b)))
                .unwrap_or_default();
            format!(
                "Sent with Claude Code on this computer, using your Claude Code login (no API key){cap}. Usage may be covered by your subscription; the token count is a local estimate."
            )
        }
        Backend::ApiKey => {
            "Sent to the Anthropic API with your API key, billed to your API account.".to_owned()
        }
    }
}

/// "1,234 bytes" as bytes, KiB or MiB.
pub fn bytes_text(n: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a display size")]
    let f = n as f64;
    if n < 1024 {
        format!("{n} bytes")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", f / 1024.0)
    } else {
        format!("{:.1} MiB", f / (1024.0 * 1024.0))
    }
}

/// The facts a consent dialog lists before anything is sent: how it is sent, the model, the
/// effort, the files and their bytes (`what` says what of them goes: "of hunks, never whole
/// files", "of numbered lines around what was found"), the token estimates and the cost.
#[expect(
    clippy::too_many_arguments,
    reason = "the facts of either plan, which share no type"
)]
pub(crate) fn send_facts(
    backend: Backend,
    budget_usd: Option<f64>,
    model: &str,
    effort: Effort,
    files: usize,
    bytes: u64,
    what: &str,
    est_input_tokens: u64,
    est_output_tokens: (u64, u64),
    est_cost_usd: Option<(f64, f64)>,
) -> Vec<(&'static str, String)> {
    vec![
        ("Sent with", backend_text(backend, budget_usd)),
        ("Model", model.to_owned()),
        ("Effort", effort.label().to_owned()),
        (
            "Files sent",
            format!("{files} ({} {what})", bytes_text(bytes)),
        ),
        (
            "Input tokens",
            format!("about {} (estimate)", thousands(est_input_tokens)),
        ),
        (
            "Output tokens",
            format!(
                "{} to {}, thinking included (estimate)",
                thousands(est_output_tokens.0),
                thousands(est_output_tokens.1)
            ),
        ),
        ("Cost", cost_text(est_cost_usd, backend)),
    ]
}

/// The facts the consent dialog of "Analyse with Claude" lists for `p` before anything is sent.
pub fn plan_facts(p: &AnalysisPlan) -> Vec<(&'static str, String)> {
    send_facts(
        p.backend,
        p.budget_usd,
        &p.model,
        p.effort,
        p.included.len(),
        p.bytes,
        "of hunks, never whole files",
        p.est_input_tokens,
        p.est_output_tokens,
        p.est_cost_usd,
    )
}

/// The settings of "Analyse with Claude" the dialog edits.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisSettings {
    /// `analysis.enabled`, globally.
    pub enabled_global: bool,
    /// `analysis.enabled` for the active repository (its override); `None` without one open.
    pub enabled_repo: Option<bool>,
    /// `analysis.backend`.
    pub backend: Backend,
    /// `analysis.model`.
    pub model: Arc<str>,
    /// `analysis.effort`.
    pub effort: Effort,
    /// `analysis.alwaysConfirm`.
    pub always_confirm: bool,
    /// `analysis.confirmAboveUsd`.
    pub confirm_above_usd: f64,
}

impl Default for AnalysisSettings {
    fn default() -> Self {
        Self {
            enabled_global: true,
            enabled_repo: None,
            backend: Backend::ClaudeCode,
            model: Arc::from(DEFAULT_MODEL),
            effort: Effort::Medium,
            always_confirm: false,
            confirm_above_usd: 0.5,
        }
    }
}

/// The default `analysis.model`.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

/// One change of [`AnalysisSettings`] (each is one setting write).
#[derive(Debug, Clone, PartialEq)]
pub enum AnalysisSettingChange {
    /// `analysis.enabled`, globally.
    EnabledGlobal(bool),
    /// `analysis.enabled` for a repository.
    EnabledRepo(bool),
    /// `analysis.backend`.
    Backend(Backend),
    /// `analysis.model`.
    Model(String),
    /// `analysis.effort`.
    Effort(Effort),
    /// `analysis.alwaysConfirm`.
    AlwaysConfirm(bool),
    /// `analysis.confirmAboveUsd`.
    ConfirmAboveUsd(f64),
}

impl AnalysisSettingChange {
    /// Applies the change to `s`.
    pub fn apply(&self, s: &mut AnalysisSettings) {
        match self {
            Self::EnabledGlobal(on) => s.enabled_global = *on,
            Self::EnabledRepo(on) => s.enabled_repo = Some(*on),
            Self::Backend(b) => s.backend = *b,
            Self::Model(m) => s.model = Arc::from(m.as_str()),
            Self::Effort(e) => s.effort = *e,
            Self::AlwaysConfirm(on) => s.always_confirm = *on,
            Self::ConfirmAboveUsd(v) => s.confirm_above_usd = *v,
        }
    }

    /// True when the change turns analysis off (the cache offer follows).
    pub fn turns_off(&self) -> bool {
        matches!(self, Self::EnabledGlobal(false) | Self::EnabledRepo(false))
    }
}

/// The stable reason of a failed prepare or run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalysisErrorKind {
    /// Consent is needed.
    ConsentRequired,
    /// The same change is already being analysed.
    AlreadyRunning,
    /// Analysis is turned off.
    Disabled,
    /// No API key.
    NoKey,
    /// The Claude Code CLI is not installed.
    CliNotFound,
    /// The Claude Code CLI is not logged in.
    CliNotLoggedIn,
    /// The answer hit the output cap (charged, not used).
    CutOff,
    /// The model declined.
    Refused,
    /// The API could not be reached (may have been charged).
    Unreachable,
    /// Too large even after leaving files out.
    TooLarge,
    /// A secret-looking text outside the excluded files: nothing sent.
    SecretInPrompt,
    /// The prepared plan expired.
    PlanExpired,
    /// The answer was not the expected JSON.
    BadAnswer,
    /// Cancelled by the user.
    Cancelled,
    /// Anything else.
    Other,
}

impl AnalysisErrorKind {
    /// The kind of the core's `analysis` reason.
    pub fn of_reason(reason: &str) -> Self {
        match reason {
            "consent_required" => Self::ConsentRequired,
            "already_running" => Self::AlreadyRunning,
            "disabled" => Self::Disabled,
            "no_key" => Self::NoKey,
            "cli_not_found" => Self::CliNotFound,
            "cli_not_logged_in" => Self::CliNotLoggedIn,
            "cut_off" => Self::CutOff,
            "refused" => Self::Refused,
            "too_large" => Self::TooLarge,
            "secret_in_prompt" => Self::SecretInPrompt,
            "plan_expired" => Self::PlanExpired,
            "bad_answer" => Self::BadAnswer,
            _ => Self::Other,
        }
    }
}

/// A failed prepare or run, with the facts its status card shows. Never a key, never
/// repository text (a secret hit names its source and rule only).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnalysisError {
    /// Why.
    pub kind: Option<AnalysisErrorKind>,
    /// The rendered sentence.
    pub message: String,
    /// Tokens of a charged failure (cut off, refused).
    pub usage: Option<Usage>,
    /// Cost of a charged failure; `None` when unknown or not charged.
    pub cost_usd: Option<f64>,
    /// A refusal's category.
    pub category: Option<String>,
    /// The request may have been charged (a timeout after sending).
    pub maybe_charged: bool,
    /// A secret hit's source (`commit message`, `file path`).
    pub source: Option<String>,
    /// A secret hit's rule.
    pub rule: Option<String>,
}

impl AnalysisError {
    /// An error of `kind` with `message`.
    pub fn new(kind: AnalysisErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind: Some(kind),
            message: message.into(),
            ..Self::default()
        }
    }

    /// The kind ([`AnalysisErrorKind::Other`] when unknown).
    pub fn kind(&self) -> AnalysisErrorKind {
        self.kind.unwrap_or(AnalysisErrorKind::Other)
    }
}

/// `$0.042` below a dollar (three decimals), `$1.25` above.
pub fn usd(v: f64) -> String {
    if v < 1.0 {
        format!("${v:.3}")
    } else {
        format!("${v:.2}")
    }
}

/// `12,345`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ------------------------------------------------------------------ claims

/// Where a claim's evidence is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimTarget {
    /// In the change: the file to select and the lines to reveal (stored ranges).
    Hunk {
        /// The file, as the diff selects it.
        file: SelectedFile,
        /// The lines.
        range: LineRange,
        /// Which numbering the range uses.
        side: Side,
    },
    /// Unchanged code (a `D` candidate): not in the diff, shown in a popover.
    Unchanged {
        /// Path.
        path: Arc<str>,
        /// Line.
        line: u32,
        /// What matched.
        label: Arc<str>,
        /// `structural`, `qualified` or `bare`.
        strength: Arc<str>,
    },
}

fn selected(a: &Analysis, path: &Arc<str>, status: FileStatus) -> SelectedFile {
    let (src, area) = match &a.target {
        AnalysisTarget::Commit(_) => (FileSource::Commit, None),
        AnalysisTarget::Wip(area) => (FileSource::Wip, Some(*area)),
    };
    SelectedFile {
        p: path.to_string(),
        s: status,
        src,
        area,
    }
}

fn file_status(a: &Analysis, file_id: &str) -> FileStatus {
    match a.catalogue.get(file_id) {
        Some(Entry::File { status, .. }) => *status,
        _ => FileStatus::Modified,
    }
}

/// Where evidence `id` is: `F`, `H`, `S` and `E` resolve to a file and lines of the change from
/// the catalogue's stored ranges; `D` resolves to unchanged code. `None` for an unknown id.
pub fn claim_target(a: &Analysis, id: &str) -> Option<ClaimTarget> {
    let hunk = |path: &Arc<str>, file_id: &str, range: LineRange, side: Side| ClaimTarget::Hunk {
        file: selected(a, path, file_status(a, file_id)),
        range,
        side,
    };
    Some(match a.catalogue.get(id)? {
        Entry::File {
            id, path, status, ..
        } => {
            // The file's first hunk, or its first line.
            let first = a.catalogue.hunks_of(id).find_map(|h| match h {
                Entry::Hunk {
                    old,
                    new,
                    pure_deletion,
                    ..
                } => Some(if *pure_deletion {
                    (*old, Side::Old)
                } else {
                    (*new, Side::New)
                }),
                _ => None,
            });
            let (range, side) = first.unwrap_or((LineRange::new(1, 1), Side::New));
            ClaimTarget::Hunk {
                file: selected(a, path, *status),
                range,
                side,
            }
        }
        Entry::Hunk {
            file,
            path,
            old,
            new,
            pure_deletion,
            ..
        } => {
            if *pure_deletion {
                hunk(path, file, *old, Side::Old)
            } else {
                hunk(path, file, *new, Side::New)
            }
        }
        Entry::Symbol {
            file,
            path,
            old,
            new,
            ..
        } => match (new, old) {
            (Some(n), _) => hunk(path, file, *n, Side::New),
            (None, Some(o)) => hunk(path, file, *o, Side::Old),
            (None, None) => hunk(path, file, LineRange::new(1, 1), Side::New),
        },
        Entry::Link {
            from, path, line, ..
        } => {
            let file_id = a
                .catalogue
                .file_of(from)
                .map_or_else(|| Arc::from(""), |f| Arc::clone(f.id()));
            hunk(path, &file_id, LineRange::new(*line, 1), Side::New)
        }
        Entry::Dependent {
            path,
            line,
            label,
            strength,
            ..
        } => ClaimTarget::Unchanged {
            path: Arc::clone(path),
            line: *line,
            label: Arc::clone(label),
            strength: Arc::clone(strength),
        },
    })
}

/// How sure a claim's evidence is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Caveat {
    /// Some cited evidence is heuristic or guessed: "approximate".
    Approximate,
    /// Every cited record is a guess: "Based only on guessed evidence".
    AllGuess,
}

impl Caveat {
    /// The chip's text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Approximate => "approximate",
            Self::AllGuess => "Based only on guessed evidence",
        }
    }
}

/// The caveat of a claim citing `evidence`, `None` when all of it is exact.
pub fn claim_caveat(a: &Analysis, evidence: &[Arc<str>]) -> Option<Caveat> {
    let confidences: Vec<Confidence> = evidence
        .iter()
        .filter_map(|id| a.catalogue.get(id).map(Entry::confidence))
        .collect();
    if confidences.is_empty() {
        return None;
    }
    if confidences.iter().all(|c| *c == Confidence::Guess) {
        return Some(Caveat::AllGuess);
    }
    confidences
        .iter()
        .any(|c| c.approximate())
        .then_some(Caveat::Approximate)
}

// ------------------------------------------------------------------ board B: impact map

/// The impact map's bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImpactLimits {
    /// Nodes drawn at most.
    pub nodes: usize,
    /// Edges drawn at most.
    pub edges: usize,
}

impl Default for ImpactLimits {
    fn default() -> Self {
        Self {
            nodes: 80,
            edges: 200,
        }
    }
}

/// The column order of the impact map (layers not listed follow, then "Other").
pub const IMPACT_COLUMNS: [&str; 6] = ["API + ports", "Core", "Adapters", "UI", "Tooling", "Docs"];

/// A dashed node's facts: unchanged code found by a text match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// What matched.
    pub label: Arc<str>,
    /// Line.
    pub line: u32,
    /// `structural`, `qualified` or `bare`.
    pub strength: Arc<str>,
    /// The changed symbol it depends on.
    pub symbol: Arc<str>,
    /// Why the model kept it (empty when it did not).
    pub why: Arc<str>,
}

/// A node of the impact map: a changed file, or unchanged code (dashed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactNode {
    /// The `F` or `D` id.
    pub id: Arc<str>,
    /// Path.
    pub path: Arc<str>,
    /// The file name.
    pub label: Arc<str>,
    /// Layer.
    pub layer: Arc<str>,
    /// Changed symbols (chips).
    pub symbols: Vec<Arc<str>>,
    /// Unchanged code: the candidate.
    pub candidate: Option<Candidate>,
    /// Some of its evidence is approximate.
    pub approximate: bool,
    /// Nodes it affects (outgoing edges).
    pub affects: u32,
    /// Column.
    pub col: usize,
    /// Row within the column.
    pub row: usize,
}

impl ImpactNode {
    /// The accessible name: "store.rs, Core, 3 changed symbols, affects 2[, approximate]" or
    /// "Candidate (text match): `RepoBridge`, implements `GitBridge`".
    pub fn name(&self) -> String {
        if let Some(c) = &self.candidate {
            return format!("Candidate (text match): {}", c.label);
        }
        let mut s = format!(
            "{}, {}, {} changed {}, affects {}",
            self.label,
            self.layer,
            self.symbols.len(),
            if self.symbols.len() == 1 {
                "symbol"
            } else {
                "symbols"
            },
            self.affects
        );
        if self.approximate {
            s.push_str(", approximate");
        }
        s
    }
}

/// An edge of the impact map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactEdge {
    /// Source node index.
    pub from: usize,
    /// Target node index.
    pub to: usize,
    /// `calls`, `uses`, ... or `candidate` for a dashed node's edge.
    pub kind: Arc<str>,
    /// The `E` (or `D`) id.
    pub id: Arc<str>,
    /// Drawn thin and dashed with a midpoint marker.
    pub approximate: bool,
}

/// A column of the impact map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImpactColumn {
    /// The layer.
    pub layer: Arc<str>,
    /// Node indexes, top to bottom.
    pub nodes: Vec<usize>,
}

/// Board B laid out: columns by layer, the nodes and edges drawn, and what did not fit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImpactLayout {
    /// Columns, left to right.
    pub columns: Vec<ImpactColumn>,
    /// Drawn nodes.
    pub nodes: Vec<ImpactNode>,
    /// Drawn edges.
    pub edges: Vec<ImpactEdge>,
    /// Nodes not drawn (listed in the impact list).
    pub hidden: Vec<ImpactNode>,
    /// Edges not drawn.
    pub hidden_edges: usize,
}

impl ImpactLayout {
    /// "N more files and M links not shown", `None` when everything is drawn.
    pub fn overflow_text(&self) -> Option<String> {
        if self.hidden.is_empty() && self.hidden_edges == 0 {
            return None;
        }
        Some(format!(
            "{} more {} and {} {} not shown",
            self.hidden.len(),
            if self.hidden.len() == 1 {
                "file"
            } else {
                "files"
            },
            self.hidden_edges,
            if self.hidden_edges == 1 {
                "link"
            } else {
                "links"
            },
        ))
    }

    /// The node `id`'s index.
    pub fn node_index(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| &*n.id == id)
    }
}

fn file_name(path: &str) -> Arc<str> {
    Arc::from(path.rsplit('/').next().unwrap_or(path))
}

/// The ids of the nodes chain `chain` passes through (the files of its links' ends).
pub fn chain_nodes(a: &Analysis, chain: &Chain) -> BTreeSet<Arc<str>> {
    let mut out = BTreeSet::new();
    for id in chain.steps.iter().flat_map(|s| s.evidence.iter()) {
        if let Some(Entry::Link { from, to, .. }) = a.catalogue.get(id) {
            for end in [from, to] {
                if let Some(f) = a.catalogue.file_of(end) {
                    out.insert(Arc::clone(f.id()));
                }
            }
        } else if let Some(f) = a.catalogue.file_of(id) {
            out.insert(Arc::clone(f.id()));
        }
    }
    out
}

/// Board B's layout: changed files in columns by layer ([`IMPACT_COLUMNS`] order), their
/// changed symbols as chips, edges from the `E` links between them, and a dashed node per `D`
/// candidate (in the column of its own layer) with an edge to the file it depends on.
///
/// Over `limits`, the nodes kept are the best connected, then those on a chain, then by path;
/// the rest are listed in [`ImpactLayout::hidden`] and edges touching them are dropped and
/// counted. Deterministic for the same analysis.
pub fn impact_layout(a: &Analysis, layers: &LayerMap, limits: ImpactLimits) -> ImpactLayout {
    let cat = &a.catalogue;
    let mut nodes: Vec<ImpactNode> = Vec::new();
    let mut by_id: HashMap<Arc<str>, usize> = HashMap::new();
    for e in cat.entries() {
        if let Entry::File {
            id, path, layer, ..
        } = e
        {
            by_id.insert(Arc::clone(id), nodes.len());
            nodes.push(ImpactNode {
                id: Arc::clone(id),
                path: Arc::clone(path),
                label: file_name(path),
                layer: Arc::clone(layer),
                symbols: Vec::new(),
                candidate: None,
                approximate: false,
                affects: 0,
                col: 0,
                row: 0,
            });
        }
    }
    for e in cat.entries() {
        if let Entry::Symbol {
            file,
            name,
            confidence,
            ..
        } = e
            && let Some(&i) = by_id.get(file)
            && let Some(n) = nodes.get_mut(i)
        {
            n.symbols.push(Arc::clone(name));
            n.approximate |= confidence.approximate();
        }
    }
    let kept: BTreeMap<&str, &DependentClaim> =
        a.impact.dependents.iter().map(|d| (&*d.id, d)).collect();
    for e in cat.entries() {
        if let Entry::Dependent {
            id,
            symbol,
            path,
            line,
            label,
            strength,
        } = e
        {
            by_id.insert(Arc::clone(id), nodes.len());
            nodes.push(ImpactNode {
                id: Arc::clone(id),
                path: Arc::clone(path),
                label: file_name(path),
                layer: Arc::from(layers.layer_of(path)),
                symbols: Vec::new(),
                candidate: Some(Candidate {
                    label: Arc::clone(label),
                    line: *line,
                    strength: Arc::clone(strength),
                    symbol: Arc::clone(symbol),
                    why: kept
                        .get(&**id)
                        .map_or_else(|| Arc::from(""), |d| Arc::clone(&d.why)),
                }),
                approximate: false,
                affects: 0,
                col: 0,
                row: 0,
            });
        }
    }

    // Edges between nodes, one per (from, to, kind) with the first id.
    let mut edges: Vec<ImpactEdge> = Vec::new();
    let mut seen: BTreeSet<(usize, usize, Arc<str>)> = BTreeSet::new();
    let node_of = |id: &str| cat.file_of(id).and_then(|f| by_id.get(f.id()).copied());
    for e in cat.entries() {
        match e {
            Entry::Link {
                id,
                from,
                to,
                kind,
                confidence,
                ..
            } => {
                let (Some(f), Some(t)) = (node_of(from), node_of(to)) else {
                    continue;
                };
                if f != t && seen.insert((f, t, Arc::clone(kind))) {
                    edges.push(ImpactEdge {
                        from: f,
                        to: t,
                        kind: Arc::clone(kind),
                        id: Arc::clone(id),
                        approximate: confidence.approximate(),
                    });
                }
            }
            Entry::Dependent { id, symbol, .. } => {
                let (Some(&d), Some(s)) = (by_id.get(id), node_of(symbol)) else {
                    continue;
                };
                edges.push(ImpactEdge {
                    from: s,
                    to: d,
                    kind: Arc::from("candidate"),
                    id: Arc::clone(id),
                    approximate: true,
                });
            }
            _ => {}
        }
    }

    // Which nodes to keep.
    let on_chain: BTreeSet<Arc<str>> = a
        .impact
        .chains
        .iter()
        .flat_map(|c| chain_nodes(a, c))
        .collect();
    let mut degree = vec![0_usize; nodes.len()];
    for e in &edges {
        if let Some(d) = degree.get_mut(e.from) {
            *d += 1;
        }
        if let Some(d) = degree.get_mut(e.to) {
            *d += 1;
        }
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by(|&x, &y| {
        let (nx, ny) = (&nodes[x], &nodes[y]);
        degree[y]
            .cmp(&degree[x])
            .then_with(|| on_chain.contains(&ny.id).cmp(&on_chain.contains(&nx.id)))
            .then_with(|| nx.path.cmp(&ny.path))
            .then_with(|| nx.id.cmp(&ny.id))
    });
    let keep: BTreeSet<usize> = order.iter().copied().take(limits.nodes).collect();

    // Renumber the kept nodes, in catalogue order.
    let mut new_index = vec![None; nodes.len()];
    let mut drawn = Vec::new();
    let mut hidden = Vec::new();
    for (i, n) in nodes.into_iter().enumerate() {
        if keep.contains(&i) {
            new_index[i] = Some(drawn.len());
            drawn.push(n);
        } else {
            hidden.push(n);
        }
    }
    let mut kept_edges = Vec::new();
    let mut hidden_edges = 0;
    for e in edges {
        match (new_index[e.from], new_index[e.to]) {
            (Some(f), Some(t)) if kept_edges.len() < limits.edges => {
                if let Some(n) = drawn.get_mut(f) {
                    n.affects += 1;
                }
                kept_edges.push(ImpactEdge {
                    from: f,
                    to: t,
                    ..e
                });
            }
            _ => hidden_edges += 1,
        }
    }

    // Columns: the known layers in order, then any other layer by name, "Other" last.
    let mut layer_names: Vec<Arc<str>> = drawn.iter().map(|n| Arc::clone(&n.layer)).collect();
    layer_names.sort();
    layer_names.dedup();
    let rank = |l: &str| {
        IMPACT_COLUMNS
            .iter()
            .position(|c| *c == l)
            .unwrap_or(if l == LayerMap::OTHER {
                IMPACT_COLUMNS.len() + 1
            } else {
                IMPACT_COLUMNS.len()
            })
    };
    layer_names.sort_by(|x, y| rank(x).cmp(&rank(y)).then_with(|| x.cmp(y)));
    let mut columns: Vec<ImpactColumn> = layer_names
        .into_iter()
        .map(|layer| ImpactColumn {
            layer,
            nodes: Vec::new(),
        })
        .collect();
    // Changed files first in each column (by path), candidates after.
    let mut placement: Vec<usize> = (0..drawn.len()).collect();
    placement.sort_by(|&x, &y| {
        let (nx, ny) = (&drawn[x], &drawn[y]);
        nx.candidate
            .is_some()
            .cmp(&ny.candidate.is_some())
            .then_with(|| nx.path.cmp(&ny.path))
            .then_with(|| nx.id.cmp(&ny.id))
    });
    for i in placement {
        let Some(col) = columns.iter().position(|c| c.layer == drawn[i].layer) else {
            continue;
        };
        let row = columns[col].nodes.len();
        columns[col].nodes.push(i);
        drawn[i].col = col;
        drawn[i].row = row;
    }
    ImpactLayout {
        columns,
        nodes: drawn,
        edges: kept_edges,
        hidden,
        hidden_edges,
    }
}

/// The node keyboard moves to from `from`: Up and Down within a column, Left and Right across
/// columns (the nearest row). `None` at an edge.
pub fn impact_move(layout: &ImpactLayout, from: usize, dir: Move) -> Option<usize> {
    let node = layout.nodes.get(from)?;
    let col = layout.columns.get(node.col)?;
    match dir {
        Move::Up => col.nodes.get(node.row.checked_sub(1)?).copied(),
        Move::Down => col.nodes.get(node.row + 1).copied(),
        Move::Left | Move::Right => {
            let target = if dir == Move::Left {
                node.col.checked_sub(1)?
            } else {
                node.col + 1
            };
            let c = layout.columns.get(target)?;
            let row = node.row.min(c.nodes.len().checked_sub(1)?);
            c.nodes.get(row).copied()
        }
    }
}

/// A keyboard move on the impact map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Up a row.
    Up,
    /// Down a row.
    Down,
    /// One column left.
    Left,
    /// One column right.
    Right,
}

// ------------------------------------------------------------------ board D: review tour

/// A position in the tour: a chapter (the uncovered chapter is `chapters.len()`) and a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TourPos {
    /// Chapter index.
    pub chapter: usize,
    /// Step index within the chapter.
    pub step: usize,
}

/// The reading order: the steps of the read and skim chapters in order (skip chapters are only
/// listed), then one step per uncovered hunk.
pub fn tour_flat(t: &Tour) -> Vec<TourPos> {
    let mut out = Vec::new();
    for (ci, c) in t.chapters.iter().enumerate() {
        if c.mode == ReadMode::Skip {
            continue;
        }
        out.extend((0..c.steps.len()).map(|step| TourPos { chapter: ci, step }));
    }
    let uncovered = t.chapters.len();
    out.extend((0..t.uncovered.len()).map(|step| TourPos {
        chapter: uncovered,
        step,
    }));
    out
}

/// The step at `pos`: a model step, or the uncovered hunk as a step without note (its lines are
/// the hunk's stored range).
pub fn tour_step(a: &Analysis, pos: TourPos) -> Option<TourStep> {
    if let Some(c) = a.tour.chapters.get(pos.chapter) {
        return c.steps.get(pos.step).cloned();
    }
    if pos.chapter != a.tour.chapters.len() {
        return None;
    }
    let hunk = a.tour.uncovered.get(pos.step)?;
    let (range, _) = match a.catalogue.get(hunk)? {
        Entry::Hunk {
            old,
            new,
            pure_deletion,
            ..
        } => {
            if *pure_deletion {
                (*old, Side::Old)
            } else {
                (*new, Side::New)
            }
        }
        _ => return None,
    };
    Some(TourStep {
        hunk: Arc::clone(hunk),
        line_start: range.start,
        line_end: range.end(),
        note: Arc::from("Not covered by the tour: read it yourself."),
        question: Arc::from(""),
        evidence: vec![Arc::clone(hunk)],
    })
}

/// The title of chapter `chapter` ("Not covered by the tour (N hunks)" for the last).
pub fn chapter_title(t: &Tour, chapter: usize) -> String {
    t.chapters.get(chapter).map_or_else(
        || {
            format!(
                "Not covered by the tour ({} {})",
                t.uncovered.len(),
                if t.uncovered.len() == 1 {
                    "hunk"
                } else {
                    "hunks"
                }
            )
        },
        |c| c.title.to_string(),
    )
}

/// `pos`'s place in the reading order: (1-based step, steps), (0, total) when `pos` is not in
/// it.
pub fn tour_progress(t: &Tour, pos: TourPos) -> (usize, usize) {
    let flat = tour_flat(t);
    let at = flat.iter().position(|p| *p == pos).map_or(0, |i| i + 1);
    (at, flat.len())
}

/// The next step after `pos` (stays at the last); the first when `pos` is not in the order.
pub fn tour_next(t: &Tour, pos: TourPos) -> Option<TourPos> {
    let flat = tour_flat(t);
    match flat.iter().position(|p| *p == pos) {
        Some(i) => flat.get(i + 1).or_else(|| flat.get(i)).copied(),
        None => flat.first().copied(),
    }
}

/// The step before `pos` (stays at the first).
pub fn tour_prev(t: &Tour, pos: TourPos) -> Option<TourPos> {
    let flat = tour_flat(t);
    match flat.iter().position(|p| *p == pos) {
        Some(i) => flat.get(i.saturating_sub(1)).copied(),
        None => flat.first().copied(),
    }
}

// ------------------------------------------------------------------ board C: PR notes

/// Model text made safe for Markdown: specials backslash-escaped, `&`, `<` and `>` as entities,
/// `@` followed by a word joiner (no mention), `http://` and `https://` broken (no autolink),
/// line breaks folded to spaces.
pub fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let lower = text.to_ascii_lowercase();
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        let rest = lower.get(i..).unwrap_or("");
        if rest.starts_with("https://") {
            out.push_str("https[:]//");
            i += "https://".len();
            continue;
        }
        if rest.starts_with("http://") {
            out.push_str("http[:]//");
            i += "http://".len();
            continue;
        }
        let Some(c) = text.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '@' => out.push_str("@\u{2060}"),
            '\n' | '\r' | '\t' => out.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '#' | '|' | '~' | '!' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
        i += c.len_utf8();
    }
    out
}

/// An id or path as a code span (backticks inside replaced by a quote, so the span cannot end
/// early).
fn code_span(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c == '`' || c.is_control() { '\'' } else { c })
        .collect();
    format!("`{clean}`")
}

fn cited(ids: &[Arc<str>]) -> String {
    if ids.is_empty() {
        return String::new();
    }
    let list: Vec<String> = ids.iter().map(|id| code_span(id)).collect();
    format!(" ({})", list.join(", "))
}

/// Board C as PR notes (Markdown): gained, lost, changed, needs a human look, the removed
/// public symbols from the code, the verdict labelled "AI opinion" and the model that answered.
/// Every model text goes through [`escape_markdown`]; ids and paths are code spans.
pub fn pr_notes(a: &Analysis) -> String {
    let l = &a.ledger;
    let mut out = String::from("## Change notes\n");
    let mut section = |title: &str, items: &[Claim], line: &dyn Fn(&Claim) -> String| {
        if items.is_empty() {
            return;
        }
        let _ = write!(out, "\n### {title}\n\n");
        for c in items {
            let _ = writeln!(out, "- {}{}", line(c), cited(&c.evidence));
        }
    };
    section("Gained", &l.gained, &|c| {
        format!(
            "**{}**: {}",
            escape_markdown(&c.title),
            escape_markdown(&c.detail)
        )
    });
    section("Lost", &l.lost, &|c| {
        let replaced = if c.extra.is_empty() {
            String::new()
        } else {
            format!(" (replaced by {})", escape_markdown(&c.extra))
        };
        format!(
            "**{}**: {}{replaced}",
            escape_markdown(&c.title),
            escape_markdown(&c.detail)
        )
    });
    section("Changed", &l.changed, &|c| {
        format!(
            "**{}**: {} → {}",
            escape_markdown(&c.title),
            escape_markdown(&c.detail),
            escape_markdown(&c.extra)
        )
    });
    section("Needs a human look", &l.needs_review, &|c| {
        format!(
            "**{}**: {}",
            escape_markdown(&c.title),
            escape_markdown(&c.detail)
        )
    });
    if !l.removed_public.is_empty() {
        out.push_str("\n### Removed public symbols (from the code)\n\n");
        for r in &l.removed_public {
            let _ = writeln!(
                out,
                "- {} in {}{}",
                code_span(&r.name),
                code_span(&r.path),
                if r.mentioned {
                    ""
                } else {
                    " (not mentioned by the model)"
                }
            );
        }
    }
    let _ = write!(
        out,
        "\n### Verdict (AI opinion: {} risk)\n\n{}\n",
        a.verdict.ai_risk.as_str(),
        escape_markdown(&a.verdict.summary)
    );
    let _ = write!(
        out,
        "\nAnalysed by {}{}.\n",
        code_span(&a.model.served),
        if a.model.fallback_used {
            " (fallback model)"
        } else {
            ""
        }
    );
    out
}

// ------------------------------------------------------------------ footer

/// The footer's lines: who answered, the tokens and cost, dropped claims.
pub fn footer_lines(a: &Analysis) -> Vec<String> {
    let mut out = Vec::new();
    let via = match a.backend {
        Backend::ClaudeCode => "Claude Code",
        Backend::ApiKey => "the Anthropic API",
    };
    out.push(if a.model.fallback_used {
        format!("Fallback model: {} answered (via {via})", a.model.served)
    } else {
        format!("Answered by {} via {via}", a.model.served)
    });
    let u = &a.usage;
    let mut tokens = format!(
        "{} input, {} output tokens",
        thousands(u.input + u.cache_creation + u.cache_read),
        thousands(u.output)
    );
    if let Some(n) = a.exact_input_tokens {
        let _ = write!(tokens, "; exactly counted {} input tokens", thousands(n));
    }
    out.push(tokens);
    out.push(match (a.cost_usd, a.cost_reported) {
        (Some(c), true) => format!(
            "Cost {} reported by Claude Code (may be covered by your subscription)",
            usd(c)
        ),
        (Some(c), false) => format!("Cost {} (estimate)", usd(c)),
        (None, _) => "Cost unknown".to_owned(),
    });
    let dropped = a.dropped.total();
    if dropped > 0 {
        out.push(format!(
            "{dropped} {} dropped (cited unknown or unsuitable evidence)",
            if dropped == 1 { "claim" } else { "claims" }
        ));
    }
    out
}

#[cfg(test)]
mod tests;
