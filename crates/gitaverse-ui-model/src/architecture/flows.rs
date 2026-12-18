//! Flows with Claude (Rust addition, F-200; ui-spec.md section 10, design.md section 9): the
//! records the bridge answers (the plan, the result, the cached result), the state of the
//! Flows tab's run, and its texts: the status card, the running card's phases, the failure
//! cards, the footer and the lines of a result found earlier.
//!
//! The run mirrors "Analyse with Claude": nothing is sent before the user presses Send in the
//! consent dialog, which lists the files with the line ranges that go and shows the exact
//! prompt on request. The flows a run finds join the shown model
//! ([`shown_model`](super::shown_model)), so the diagrams, the outline, Save and Export see them.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::analysis::{
    AnalysisError, AnalysisErrorKind, Backend, ConsentAsk, Effort, Enabled, ExcludedFile, Phase,
    PlannedFile, Usage, backend_text, cost_text, send_facts, thousands, usd,
};
use crate::state::AppState;

use super::sequence::FlowLayout;
use super::since::day_text;
use super::{ArchModel, ArchView, BranchKind, ElementId, Flow, FlowKind, Origin};

/// The status card's title, and the name of the run.
pub const FLOWS_TITLE: &str = "Flows with Claude";
/// The status card's text before a run (ui-spec.md section 10).
pub const FLOWS_STATUS_TEXT: &str = "Claude can put these in order as two to four key flows, with what happens when something fails. It is sent the lines listed in the next step, after you confirm. Nothing is sent before that.";
/// The status card's button.
pub const FIND_FLOWS_LABEL: &str = "Find flows with Claude";
/// The button beside a result.
pub const FIND_FLOWS_AGAIN_LABEL: &str = "Find flows again";
/// The card of a folder without git, which has no button.
pub const FLOWS_NEEDS_GIT_TEXT: &str =
    "Flows with Claude need a git repository, so that ignored files can be left out.";
/// The consent dialog's title for flows.
pub const FLOWS_CONSENT_TITLE: &str = "Send these lines to Claude?";
/// The note of a flow about money, sign-in or a callback that cites no failure path.
pub const NO_FAILURE_NOTE: &str = "No failure or retry handling was cited for this flow.";
/// The mark of a flow from Claude.
pub const AI_CITED_TEXT: &str = "AI, cited";
/// The toast when a consent is asked while the other purpose's waits for its answer.
pub const ONE_CONSENT_TEXT: &str =
    "Another request to Claude is waiting for your answer. Send or cancel it first.";
/// The preparing card's text.
pub const FLOWS_PREPARING_TEXT: &str =
    "Choosing the lines to send and estimating the cost. Nothing has been sent.";
/// The card while the consent dialog waits.
pub const FLOWS_REVIEW_TEXT: &str =
    "Confirm the files and the estimate in the dialog. Nothing has been sent.";
/// The card after a cancel once the request was sent.
pub const CANCELLED_SENT_TEXT: &str =
    "Cancelled. The request was already sent and may still be charged.";
/// The announcement after a cancel before anything was sent.
pub const CANCELLED_UNSENT_TEXT: &str = "Cancelled. Nothing was sent.";
/// The running card's line before the request is sent.
pub const NOT_CHARGED_TEXT: &str = "Nothing is charged before the request is sent.";
/// The running card's line once the request is sent.
pub const MAY_BE_CHARGED_TEXT: &str =
    "The request is sent: if you cancel now it may still be charged.";

// ------------------------------------------------------------------ records

/// A window of numbered lines a flows prompt sends: lines `start` to `start + lines - 1` of
/// `path`, around deterministic evidence.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FlowWindow {
    /// The id the prompt cites it by.
    pub id: Arc<str>,
    /// The repository-relative path.
    pub path: Arc<str>,
    /// The first line (1-based).
    pub start: u32,
    /// How many lines.
    pub lines: u32,
    /// True when the window spans line 1 to the file's last line: the whole (short) file goes.
    pub whole_file: bool,
}

/// What a flows run would send, before anything is sent (`architecture.flows.prepare`): the
/// facts of [`AnalysisPlan`](crate::analysis::AnalysisPlan), without a target, and the windows
/// of each file.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchFlowsPlan {
    /// The prepared prompt's id.
    pub plan_id: Arc<str>,
    /// Files whose windows go.
    pub included: Vec<PlannedFile>,
    /// Files that do not, with why.
    pub excluded: Vec<ExcludedFile>,
    /// The windows, in the prompt's order.
    pub windows: Vec<FlowWindow>,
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
    /// The Claude Code CLI's spending cap in dollars; `None` for the API.
    pub budget_usd: Option<f64>,
    /// Consent: needed or not, and why.
    pub consent: ConsentAsk,
    /// Whether "Analyse with Claude", and so flows, is offered.
    pub enabled: Enabled,
}

impl ArchFlowsPlan {
    /// "$0.04 to $0.36 (estimate)", or "unknown".
    pub fn cost_text(&self) -> String {
        cost_text(self.est_cost_usd, self.backend)
    }

    /// The consent dialog's line on how the prompt is sent.
    pub fn backend_text(&self) -> String {
        backend_text(self.backend, self.budget_usd)
    }

    /// The facts the consent dialog lists: as the analysis's, with numbered lines around what
    /// was found instead of hunks (a short file can go whole, and its row says so).
    pub fn facts(&self) -> Vec<(&'static str, String)> {
        send_facts(
            self.backend,
            self.budget_usd,
            &self.model,
            self.effort,
            self.included.len(),
            self.bytes,
            "of numbered lines around what was found",
            self.est_input_tokens,
            self.est_output_tokens,
            self.est_cost_usd,
        )
    }

    /// The line ranges of `path`'s windows, first line and last, in order.
    pub fn ranges(&self, path: &str) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = self
            .windows
            .iter()
            .filter(|w| *w.path == *path && w.lines > 0)
            .map(|w| (w.start, w.start.saturating_add(w.lines - 1)))
            .collect();
        out.sort_unstable();
        out
    }

    /// True when a window of `path` covers it whole (a short file within the context lines).
    pub fn whole_file(&self, path: &str) -> bool {
        self.windows
            .iter()
            .any(|w| *w.path == *path && w.whole_file)
    }

    /// "lines 12-30, 41-58" (or "line 12") for `path`'s windows; empty without one.
    pub fn ranges_text(&self, path: &str) -> String {
        let ranges = self.ranges(path);
        let one = ranges.len() == 1 && ranges.first().is_some_and(|(a, b)| a == b);
        let list: Vec<String> = ranges
            .iter()
            .map(|(a, b)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            })
            .collect();
        match (list.is_empty(), one) {
            (true, _) => String::new(),
            (false, true) => format!("line {}", list.join(", ")),
            (false, false) => format!("lines {}", list.join(", ")),
        }
    }
}

/// What a flows run dropped, item by item: steps, whole flows and descriptions that cited
/// unknown or unsuitable evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FlowsDropped {
    /// Steps dropped.
    pub steps: u32,
    /// Flows dropped (fewer than two valid steps).
    pub flows: u32,
    /// Container descriptions dropped.
    pub descriptions: u32,
}

impl FlowsDropped {
    /// Everything dropped.
    pub fn total(self) -> u32 {
        self.steps
            .saturating_add(self.flows)
            .saturating_add(self.descriptions)
    }
}

/// The flows Claude found, verified against the model (`architecture.flows.run`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchFlows {
    /// The flows, each step cited.
    pub flows: Vec<Flow>,
    /// One-sentence descriptions of containers, cited.
    pub descriptions: Vec<(ElementId, String)>,
    /// What was dropped.
    pub dropped: FlowsDropped,
    /// Sentences about the answer.
    pub notes: Vec<String>,
    /// Token counts.
    pub usage: Usage,
    /// Cost in dollars; `None` when the price is unknown.
    pub cost_usd: Option<f64>,
    /// `cost_usd` is what the backend reported (Claude Code), not a local estimate.
    pub cost_reported: bool,
    /// The model that answered.
    pub served_model: Arc<str>,
    /// The backend that sent it.
    pub backend: Backend,
    /// The cache key.
    pub result_key: Arc<str>,
}

/// A result found earlier (`architecture.flows.cached`): no request is sent to read it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchCachedFlows {
    /// The flows still whole in the current model.
    pub result: ArchFlows,
    /// When it was made (ms since the epoch).
    pub made_at_ms: i64,
    /// Flows left out because parts of them no longer exist.
    pub left_out: u32,
}

/// Where the Flows tab's run stands.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FlowsStatus {
    /// Nothing asked.
    #[default]
    Idle,
    /// Preparing the plan (local).
    Preparing,
    /// The consent dialog shows this plan.
    Review(Arc<ArchFlowsPlan>),
    /// Sent or being sent; the phase once the core reports one.
    Running {
        /// The plan.
        plan: Arc<ArchFlowsPlan>,
        /// The latest phase.
        phase: Option<Phase>,
    },
    /// A result.
    Ready(Arc<ArchFlows>),
    /// A failure, with its card.
    Failed(Arc<AnalysisError>),
}

/// The Flows tab of one view: the run, the user's exclusions, the flow shown and the message
/// selected or under the keyboard.
///
/// A message has no element id ([`FlowStep`](super::FlowStep) has none), so neither
/// [`ArchView::selection`] nor [`ArchView::cursor`] can hold one: [`step`](Self::step) and
/// [`step_cursor`](Self::step_cursor) do, as indexes of the shown [`FlowLayout`]'s rows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlowsState {
    /// Where the run stands.
    pub status: FlowsStatus,
    /// Paths whose default inclusion the user flipped in the consent dialog.
    pub excluded: Arc<BTreeSet<Arc<str>>>,
    /// The consent dialog's "Preview exact prompt" text.
    pub preview: Option<Arc<str>>,
    /// The user cancelled after the request was sent ("may still be charged").
    pub cancelled_after_send: bool,
    /// The flow shown: an index of [`tab_flows`].
    pub flow: usize,
    /// The selected message: an index of the shown [`FlowLayout`]'s rows, always a message row.
    pub step: Option<usize>,
    /// The keyboard's message, the same kind of index.
    pub step_cursor: Option<usize>,
    /// When the shown result was made, for a result found earlier ("Found on 9 Dec 2026.").
    pub found_at_ms: Option<i64>,
    /// Flows of that result left out because parts of them no longer exist.
    pub left_out: u32,
    /// The latest plan (the running card and a failure's cost line read it).
    pub plan: Option<Arc<ArchFlowsPlan>>,
    /// The result shown while a new run is prepared, sent or failed, or after it was cancelled.
    pub previous: Option<Arc<ArchFlows>>,
    /// The sequence of the shown flow while the Flows tab is shown. The store computes it when
    /// the model, the comparison, the history or the flow shown changes, and at no other time:
    /// hover, focus and selection only read it.
    pub layout: Option<Arc<FlowLayout>>,
}

impl FlowsState {
    /// The result shown: the current one, or the previous one while another run is asked for.
    pub fn shown(&self) -> Option<&Arc<ArchFlows>> {
        match &self.status {
            FlowsStatus::Ready(r) => Some(r),
            _ => self.previous.as_ref(),
        }
    }

    /// A run is being prepared or sent: Find does nothing.
    pub fn busy(&self) -> bool {
        matches!(
            self.status,
            FlowsStatus::Preparing | FlowsStatus::Running { .. }
        )
    }
}

// ------------------------------------------------------------------ the flows of the tab

/// The flows the Flows tab offers, in the picker's order: the runtime flows (from Claude, or
/// saved with the model) first, then the deploy flows. Before a result only the deploy flows.
pub fn tab_flows(model: &ArchModel) -> Vec<&Flow> {
    let runtime = model.flows.iter().filter(|f| f.kind != FlowKind::Deploy);
    let deploy = model.flows.iter().filter(|f| f.kind == FlowKind::Deploy);
    runtime.chain(deploy).collect()
}

/// The flow the Flows tab of `view` shows ([`FlowsState::flow`] of [`tab_flows`]).
pub fn shown_flow(view: &ArchView) -> Option<&Flow> {
    let model = view.model.as_deref()?;
    tab_flows(model).get(view.flows.flow).copied()
}

/// The flows of the result `view` shows, which join its shown model.
pub fn found_flows(view: &ArchView) -> &[Flow] {
    view.flows.shown().map_or(&[], |r| r.flows.as_slice())
}

/// The mark of `flow`: [`AI_CITED_TEXT`] for a flow from Claude, `None` for a detected one.
pub fn flow_marker(flow: &Flow) -> Option<&'static str> {
    (flow.origin == Origin::Model).then_some(AI_CITED_TEXT)
}

// ------------------------------------------------------------------ texts

/// The title of a block of a flow: "if payment fails", "retry, 3 times" (ui-spec.md section
/// 10).
pub fn block_title(kind: BranchKind, condition: &str) -> String {
    match kind {
        BranchKind::Retry => format!("retry, {condition}"),
        BranchKind::Failure | BranchKind::Timeout | BranchKind::Alternative => {
            format!("if {condition}")
        }
    }
}

/// "Found on 9 Dec 2026." for a result made at `made_at_ms`.
pub fn found_on_text(made_at_ms: i64) -> String {
    format!("Found on {}.", day_text(made_at_ms))
}

/// "1 flow was left out because parts of it no longer exist."; `None` when none was.
pub fn flows_left_out_text(n: u32) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 flow was left out because parts of it no longer exist.".to_owned()),
        n => Some(format!(
            "{n} flows were left out because parts of them no longer exist."
        )),
    }
}

/// The lines under a result: when it was found, for a result found earlier, and how many of
/// its flows were left out.
pub fn result_lines(view: &ArchView) -> Vec<String> {
    let mut out = Vec::new();
    if view.flows.shown().is_none() {
        return out;
    }
    if let Some(ms) = view.flows.found_at_ms {
        out.push(found_on_text(ms));
    }
    out.extend(flows_left_out_text(view.flows.left_out));
    out
}

/// A flows run's phase as the running card and the live region say it.
pub fn flows_phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Collecting => "Reading the cited lines",
        Phase::Evidence => "Choosing the evidence windows",
        Phase::Dependents => "Searching unchanged code",
        Phase::Scanning => "Checking for secrets",
        Phase::Counting => "Counting tokens",
        Phase::Waiting => "Waiting for Claude",
        Phase::Validating => "Checking the answer",
        Phase::Done => "Done",
    }
}

/// "3 steps dropped (cited unknown or unsuitable evidence)".
fn dropped_line(n: u32, one: &str, many: &str) -> Option<String> {
    (n > 0).then(|| {
        format!(
            "{n} {} dropped (cited unknown or unsuitable evidence)",
            if n == 1 { one } else { many }
        )
    })
}

/// The footer of a result, as the boards': who answered, the tokens, the cost, what was
/// dropped.
pub fn flows_footer_lines(r: &ArchFlows) -> Vec<String> {
    let via = match r.backend {
        Backend::ClaudeCode => "Claude Code",
        Backend::ApiKey => "the Anthropic API",
    };
    let mut out = vec![format!("Answered by {} via {via}", r.served_model)];
    let u = &r.usage;
    out.push(format!(
        "{} input, {} output tokens",
        thousands(u.input + u.cache_creation + u.cache_read),
        thousands(u.output)
    ));
    out.push(match (r.cost_usd, r.cost_reported) {
        (Some(c), true) => format!(
            "Cost {} reported by Claude Code (may be covered by your subscription)",
            usd(c)
        ),
        (Some(c), false) => format!("Cost {} (estimate)", usd(c)),
        (None, _) => "Cost unknown".to_owned(),
    });
    let d = r.dropped;
    out.extend(dropped_line(d.steps, "step", "steps"));
    out.extend(dropped_line(d.flows, "flow", "flows"));
    out.extend(dropped_line(d.descriptions, "description", "descriptions"));
    out
}

/// What a card's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowsAction {
    /// "Find flows with Claude" ([`AppStore::find_flows`](crate::AppStore::find_flows)).
    Find,
    /// "Find flows again" (the same action).
    FindAgain,
    /// "Review": opens the consent dialog again.
    Review,
    /// "Cancel" ([`AppStore::cancel_flows`](crate::AppStore::cancel_flows)).
    Cancel,
    /// "Try again" (find again).
    Retry,
    /// "Retry at lower effort".
    LowerEffort,
    /// "Add an API key": the analysis settings.
    AddKey,
    /// "Claude analysis settings".
    Settings,
}

impl FlowsAction {
    /// The button's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Find => FIND_FLOWS_LABEL,
            Self::FindAgain => FIND_FLOWS_AGAIN_LABEL,
            Self::Review => "Review",
            Self::Cancel => "Cancel",
            Self::Retry => "Try again",
            Self::LowerEffort => "Retry at lower effort",
            Self::AddKey => "Add an API key",
            Self::Settings => "Claude analysis settings",
        }
    }

    /// A stable word for element ids and test selectors (`flows-find`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Find => "flows-find",
            Self::FindAgain => "flows-find-again",
            Self::Review => "flows-review",
            Self::Cancel => "flows-cancel",
            Self::Retry => "flows-retry",
            Self::LowerEffort => "flows-lower-effort",
            Self::AddKey => "flows-add-key",
            Self::Settings => "flows-settings",
        }
    }
}

/// The Flows tab's status card.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowsCard {
    /// Its title.
    pub title: String,
    /// A failure's sentence (an alert).
    pub alert: Option<String>,
    /// A run's status line ("Finding flows: Waiting for Claude"; a live status).
    pub status: Option<String>,
    /// A run's phase, for its progress bar (`None` before the first one).
    pub phase: Option<Phase>,
    /// Its sentences, in order.
    pub lines: Vec<String>,
    /// Its buttons, in order.
    pub actions: Vec<FlowsAction>,
}

impl FlowsCard {
    fn new(title: impl Into<String>, lines: Vec<String>, actions: Vec<FlowsAction>) -> Self {
        Self {
            title: title.into(),
            alert: None,
            status: None,
            phase: None,
            lines,
            actions,
        }
    }
}

/// Why flows are turned off by the settings `state` holds, when it holds them.
pub(crate) fn flows_turned_off(state: &AppState) -> Option<&'static str> {
    let settings = state.analysis.settings.as_ref()?;
    if !settings.enabled_global {
        Enabled::OffGlobal.reason()
    } else if settings.enabled_repo == Some(false) {
        Enabled::OffRepo.reason()
    } else {
        None
    }
}

/// The title of a failure card of `kind`: the analysis's.
pub fn failure_title(kind: AnalysisErrorKind) -> &'static str {
    match kind {
        AnalysisErrorKind::NoKey => "Add an API key",
        AnalysisErrorKind::CliNotFound => "Claude Code CLI not found",
        AnalysisErrorKind::CliNotLoggedIn => "Log in to Claude Code",
        AnalysisErrorKind::Disabled => "Analysis is turned off",
        AnalysisErrorKind::CutOff => "The answer was cut off",
        AnalysisErrorKind::Refused => "Claude declined",
        AnalysisErrorKind::Unreachable => "Claude could not be reached",
        AnalysisErrorKind::TooLarge => "Too large to analyse",
        AnalysisErrorKind::SecretInPrompt => "Not sent: a secret was found",
        AnalysisErrorKind::Cancelled => "Cancelled",
        _ => "Finding flows failed",
    }
}

/// The line of a charged failure, as the analysis's: the tokens and the cost (a Claude Code
/// run's cost is the one the CLI reported).
pub fn charged_text(e: &AnalysisError, backend: Option<Backend>) -> Option<String> {
    let u = e.usage?;
    let cost = e.cost_usd.map_or_else(
        || "cost unknown".to_owned(),
        |c| match backend {
            Some(Backend::ClaudeCode) => format!(
                "cost {} reported by Claude Code (may be covered by your subscription)",
                usd(c)
            ),
            _ => format!("cost {} (estimate)", usd(c)),
        },
    );
    Some(format!(
        "This run used {} input and {} output tokens; {cost}.",
        thousands(u.input + u.cache_creation + u.cache_read),
        thousands(u.output)
    ))
}

/// The failure card of `e`.
fn failure_card(e: &AnalysisError, backend: Option<Backend>) -> FlowsCard {
    let kind = e.kind();
    let mut lines = Vec::new();
    lines.extend(charged_text(e, backend));
    if kind == AnalysisErrorKind::Refused
        && let Some(c) = &e.category
    {
        lines.push(format!("Category: {c}"));
    }
    if kind == AnalysisErrorKind::Unreachable && e.maybe_charged {
        lines.push("The request may have been charged.".to_owned());
    }
    if kind == AnalysisErrorKind::SecretInPrompt {
        let source = e.source.as_deref().unwrap_or("text");
        let rule = e.rule.as_deref().unwrap_or("unknown");
        lines.push(format!(
            "Found in the {source} (rule {rule}). The text is not shown."
        ));
    }
    let actions = match kind {
        AnalysisErrorKind::NoKey => vec![FlowsAction::AddKey],
        AnalysisErrorKind::Disabled => vec![FlowsAction::Settings],
        AnalysisErrorKind::CliNotFound | AnalysisErrorKind::CliNotLoggedIn => {
            vec![FlowsAction::Retry, FlowsAction::Settings]
        }
        AnalysisErrorKind::CutOff => vec![FlowsAction::LowerEffort],
        _ => vec![FlowsAction::Retry],
    };
    FlowsCard {
        alert: Some(e.message.clone()),
        ..FlowsCard::new(failure_title(kind), lines, actions)
    }
}

/// The Flows tab's card for `view` in `state`: why flows are not offered (a folder without git,
/// analysis turned off), the status card, the run's phase, the consent waiting, a failure; `None`
/// while a result shows.
pub fn flows_card(state: &AppState, view: &ArchView) -> Option<FlowsCard> {
    if !view.repository {
        return Some(FlowsCard::new(
            FLOWS_TITLE,
            vec![FLOWS_NEEDS_GIT_TEXT.to_owned()],
            Vec::new(),
        ));
    }
    let f = &view.flows;
    match &f.status {
        FlowsStatus::Preparing => Some(FlowsCard::new(
            "Preparing",
            vec![FLOWS_PREPARING_TEXT.to_owned()],
            vec![FlowsAction::Cancel],
        )),
        FlowsStatus::Review(_) => Some(FlowsCard::new(
            "Review what will be sent",
            vec![FLOWS_REVIEW_TEXT.to_owned()],
            vec![FlowsAction::Review],
        )),
        FlowsStatus::Running { plan, phase } => {
            let label = phase.map_or("Starting", flows_phase_label);
            let sent = phase.is_some_and(Phase::sent);
            let files = plan.included.len();
            Some(FlowsCard {
                status: Some(format!("Finding flows: {label}")),
                phase: *phase,
                ..FlowsCard::new(
                    "Finding flows",
                    vec![
                        format!(
                            "{files} {} with {}, effort {}.",
                            if files == 1 { "file" } else { "files" },
                            plan.model,
                            plan.effort.label()
                        ),
                        if sent {
                            MAY_BE_CHARGED_TEXT
                        } else {
                            NOT_CHARGED_TEXT
                        }
                        .to_owned(),
                    ],
                    vec![FlowsAction::Cancel],
                )
            })
        }
        FlowsStatus::Failed(e) => Some(failure_card(e, f.plan.as_ref().map(|p| p.backend))),
        FlowsStatus::Ready(_) => None,
        FlowsStatus::Idle => {
            if let Some(reason) = flows_turned_off(state) {
                return Some(FlowsCard {
                    alert: Some(reason.to_owned()),
                    ..FlowsCard::new(
                        failure_title(AnalysisErrorKind::Disabled),
                        Vec::new(),
                        vec![FlowsAction::Settings],
                    )
                });
            }
            if f.cancelled_after_send {
                return Some(FlowsCard::new(
                    "Cancelled",
                    vec![CANCELLED_SENT_TEXT.to_owned()],
                    vec![FlowsAction::Find],
                ));
            }
            if f.shown().is_some() {
                return None;
            }
            Some(FlowsCard::new(
                FLOWS_TITLE,
                vec![FLOWS_STATUS_TEXT.to_owned()],
                vec![FlowsAction::Find],
            ))
        }
    }
}

#[cfg(test)]
#[path = "flows_tests.rs"]
mod tests;
