//! Checks the model's answer against the evidence that was sent. The model only names, groups
//! and explains; anything it claims must cite ids that exist in the request, of the kind the
//! claim needs. Parsing is tolerant: each board and each item is read on its own, and a bad item
//! is dropped and counted without failing its board.
//!
//! Two lists never depend on the model: the hunks no tour step covers, and the public symbols
//! the change removed or renamed.

use std::collections::{HashMap, HashSet};

use gitaverse_code_evidence::{
    Change, Confidence, Dependent, EvId, EvKind, Evidence, FileEv, HunkEv, Link, Symbol, Visibility,
};
use gitaverse_domain::DiffStatus;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::model::{
    AiRisk, Chain, ChainStep, Chapter, ChapterKind, Claim, DependentClaim, Dropped, Impact, Ledger,
    ReadMode, RemovedPublic, Signals, Tour, TourStep, Verdict,
};
use crate::sha256::sha256_hex;

/// Longest title kept (characters).
pub const MAX_TITLE: usize = 200;
/// Longest body kept (characters).
pub const MAX_BODY: usize = 1_200;

/// The verdict that replaces one citing unknown evidence.
pub const NO_VERDICT: &str = "No verdict: it cited unknown evidence.";

#[derive(Debug, Clone, Copy)]
enum Entry<'a> {
    File(&'a FileEv),
    Hunk(&'a HunkEv),
    Symbol(&'a Symbol),
    Link(&'a Link),
    Dependent(&'a Dependent),
}

/// The ids of a request.
struct Index<'a> {
    by_id: HashMap<&'a str, Entry<'a>>,
    files: HashMap<&'a EvId, &'a FileEv>,
}

impl<'a> Index<'a> {
    fn new(ev: &'a Evidence, deps: &'a [Dependent]) -> Self {
        let mut by_id = HashMap::new();
        for f in &ev.files {
            by_id.insert(f.id.as_str(), Entry::File(f));
        }
        for h in &ev.hunks {
            by_id.insert(h.id.as_str(), Entry::Hunk(h));
        }
        for s in &ev.symbols {
            by_id.insert(s.id.as_str(), Entry::Symbol(s));
        }
        for l in &ev.links {
            by_id.insert(l.id.as_str(), Entry::Link(l));
        }
        for d in deps {
            by_id.insert(d.id.as_str(), Entry::Dependent(d));
        }
        Self {
            by_id,
            files: ev.files.iter().map(|f| (&f.id, f)).collect(),
        }
    }

    fn get(&self, id: &str) -> Option<Entry<'a>> {
        self.by_id.get(id).copied()
    }

    /// Every id is known and there is at least one.
    fn all_known(&self, ids: &[String]) -> bool {
        !ids.is_empty() && ids.iter().all(|i| self.by_id.contains_key(i.as_str()))
    }

    fn file_status(&self, file: &EvId) -> Option<DiffStatus> {
        self.files.get(file).map(|f| f.status)
    }

    /// The file an id belongs to.
    fn file_of(&self, id: &EvId) -> Option<EvId> {
        match self.get(id.as_str())? {
            Entry::File(f) => Some(f.id.clone()),
            Entry::Hunk(h) => Some(h.file.clone()),
            Entry::Symbol(s) => Some(s.file.clone()),
            Entry::Link(l) => Some(l.at.file.clone()),
            Entry::Dependent(_) => None,
        }
    }

    fn any(&self, ids: &[String], pred: impl Fn(Entry<'a>) -> bool) -> bool {
        ids.iter().filter_map(|i| self.get(i)).any(pred)
    }
}

/// What validation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    /// The verdict.
    pub verdict: Verdict,
    /// Board B.
    pub impact: Impact,
    /// Board C.
    pub ledger: Ledger,
    /// Board D.
    pub tour: Tour,
    /// Dropped claims per board.
    pub dropped: Dropped,
    /// Texts shortened.
    pub truncated_text: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVerdict {
    summary: String,
    risk: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDependent {
    id: String,
    why: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    text: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChain {
    title: String,
    steps: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGained {
    title: String,
    detail: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLost {
    title: String,
    detail: String,
    replaced_by: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChanged {
    title: String,
    before: String,
    after: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReview {
    title: String,
    reason: String,
    evidence: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChapter {
    kind: String,
    title: String,
    mode: String,
    steps: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTourStep {
    hunk: String,
    line_start: i64,
    line_end: i64,
    note: String,
    question: String,
    evidence: Vec<String>,
}

/// Text limits and the count of shortened texts.
#[derive(Default)]
struct Texts {
    truncated: u32,
}

impl Texts {
    fn clean(&mut self, text: &str, max: usize) -> String {
        let cleaned: String = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        let trimmed = cleaned.trim();
        if trimmed.chars().count() <= max {
            return trimmed.to_owned();
        }
        self.truncated += 1;
        let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }

    fn title(&mut self, text: &str) -> String {
        self.clean(text, MAX_TITLE)
    }

    fn body(&mut self, text: &str) -> String {
        self.clean(text, MAX_BODY)
    }
}

fn claim_id(board: &str, title: &str, evidence: &[String]) -> String {
    let mut sorted: Vec<&str> = evidence.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let text = format!("{board}|{title}|{}", sorted.join(","));
    sha256_hex(text.as_bytes())
        .get(..16)
        .unwrap_or_default()
        .to_owned()
}

/// Items of `board[field]` read one by one; malformed ones are counted in `dropped`.
fn items<T: DeserializeOwned>(board: Option<&Value>, field: &str, dropped: &mut u32) -> Vec<T> {
    let Some(list) = board.and_then(|b| b.get(field)) else {
        if board.is_some() {
            *dropped += 1;
        }
        return Vec::new();
    };
    let Some(list) = list.as_array() else {
        *dropped += 1;
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| {
            let item = serde_json::from_value::<T>(v.clone()).ok();
            if item.is_none() {
                *dropped += 1;
            }
            item
        })
        .collect()
}

fn is_added_symbol(e: Entry<'_>) -> bool {
    matches!(e, Entry::Symbol(s) if s.change == Change::Added)
}

fn is_added_file(e: Entry<'_>) -> bool {
    matches!(e, Entry::File(f) if f.status == DiffStatus::Added)
}

/// Parses and validates `text` against the evidence of the request.
///
/// # Errors
///
/// `None` when the text is not a JSON object (nothing is usable then).
pub fn validate(text: &str, ev: &Evidence, deps: &[Dependent]) -> Option<Validated> {
    let root: Value = serde_json::from_str(text).ok()?;
    let root = root.as_object()?;
    let idx = Index::new(ev, deps);
    let mut texts = Texts::default();
    let mut dropped = Dropped::default();

    let mut impact = Impact::default();
    let impact_board = root.get("impact").filter(|v| v.is_object());
    if root.get("impact").is_some() && impact_board.is_none() {
        dropped.impact += 1;
    }
    for d in items::<RawDependent>(impact_board, "dependents", &mut dropped.impact) {
        let ok = idx.all_known(&d.evidence)
            && match idx.get(&d.id) {
                Some(Entry::Dependent(dep)) => d.evidence.iter().any(|e| e == dep.symbol.as_str()),
                _ => false,
            }
            && d.evidence.contains(&d.id);
        if !ok {
            dropped.impact += 1;
            continue;
        }
        impact.dependents.push(DependentClaim {
            claim_id: claim_id("dependent", &d.id, &d.evidence),
            id: d.id,
            why: texts.body(&d.why),
            evidence: d.evidence,
        });
    }
    for c in items::<RawChain>(impact_board, "chains", &mut dropped.impact) {
        let mut steps: Vec<ChainStep> = Vec::new();
        let mut prev: Option<&Link> = None;
        for raw in c.steps {
            let Ok(step) = serde_json::from_value::<RawStep>(raw) else {
                dropped.impact += 1;
                continue;
            };
            let link = step.evidence.iter().find_map(|e| match idx.get(e) {
                Some(Entry::Link(l)) => Some(l),
                _ => None,
            });
            let continues = match (prev, link) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(p), Some(l)) => {
                    p.to == l.from
                        || (idx.file_of(&p.to).is_some()
                            && idx.file_of(&p.to) == idx.file_of(&l.from))
                }
            };
            if !idx.all_known(&step.evidence) || !continues {
                dropped.impact += 1;
                continue;
            }
            prev = link;
            steps.push(ChainStep {
                text: texts.body(&step.text),
                evidence: step.evidence,
            });
        }
        if steps.len() < 2 {
            dropped.impact += 1;
            continue;
        }
        let all: Vec<String> = steps.iter().flat_map(|s| s.evidence.clone()).collect();
        let title = texts.title(&c.title);
        impact.chains.push(Chain {
            claim_id: claim_id("chain", &title, &all),
            title,
            steps,
        });
    }

    let mut ledger = Ledger::default();
    let ledger_board = root.get("ledger").filter(|v| v.is_object());
    if root.get("ledger").is_some() && ledger_board.is_none() {
        dropped.ledger += 1;
    }
    for g in items::<RawGained>(ledger_board, "gained", &mut dropped.ledger) {
        if !idx.all_known(&g.evidence)
            || !idx.any(&g.evidence, |e| is_added_symbol(e) || is_added_file(e))
        {
            dropped.ledger += 1;
            continue;
        }
        let title = texts.title(&g.title);
        ledger.gained.push(Claim {
            claim_id: claim_id("gained", &title, &g.evidence),
            title,
            detail: texts.body(&g.detail),
            extra: String::new(),
            evidence: g.evidence,
        });
    }
    for l in items::<RawLost>(ledger_board, "lost", &mut dropped.ledger) {
        let supported = idx.any(&l.evidence, |e| match e {
            Entry::Symbol(s) => matches!(s.change, Change::Removed | Change::Renamed { .. }),
            Entry::File(f) => f.status == DiffStatus::Deleted,
            Entry::Hunk(h) => h.pure_deletion,
            _ => false,
        });
        let replaced_ok = l.replaced_by.trim().is_empty()
            || idx.get(l.replaced_by.trim()).is_some_and(|e| {
                is_added_file(e)
                    || matches!(e, Entry::Symbol(s)
                        if matches!(s.change, Change::Added | Change::Modified { .. }))
            });
        if !idx.all_known(&l.evidence) || !supported || !replaced_ok {
            dropped.ledger += 1;
            continue;
        }
        let title = texts.title(&l.title);
        ledger.lost.push(Claim {
            claim_id: claim_id("lost", &title, &l.evidence),
            title,
            detail: texts.body(&l.detail),
            extra: l.replaced_by.trim().to_owned(),
            evidence: l.evidence,
        });
    }
    for c in items::<RawChanged>(ledger_board, "changed", &mut dropped.ledger) {
        let supported = idx.any(&c.evidence, |e| match e {
            Entry::Symbol(s) => matches!(s.change, Change::Modified { .. }),
            Entry::Hunk(h) => idx.file_status(&h.file) == Some(DiffStatus::Modified),
            _ => false,
        });
        if !idx.all_known(&c.evidence) || !supported {
            dropped.ledger += 1;
            continue;
        }
        let title = texts.title(&c.title);
        ledger.changed.push(Claim {
            claim_id: claim_id("changed", &title, &c.evidence),
            title,
            detail: texts.body(&c.before),
            extra: texts.body(&c.after),
            evidence: c.evidence,
        });
    }
    for r in items::<RawReview>(ledger_board, "needs_review", &mut dropped.ledger) {
        if !idx.all_known(&r.evidence) {
            dropped.ledger += 1;
            continue;
        }
        let title = texts.title(&r.title);
        ledger.needs_review.push(Claim {
            claim_id: claim_id("review", &title, &r.evidence),
            title,
            detail: texts.body(&r.reason),
            extra: String::new(),
            evidence: r.evidence,
        });
    }

    let mut tour = Tour::default();
    let tour_board = root.get("tour").filter(|v| v.is_object());
    if root.get("tour").is_some() && tour_board.is_none() {
        dropped.tour += 1;
    }
    for ch in items::<RawChapter>(tour_board, "chapters", &mut dropped.tour) {
        let kind = match ch.kind.as_str() {
            "contracts" => ChapterKind::Contracts,
            "core" => ChapterKind::Core,
            "store" => ChapterKind::Store,
            "ui" => ChapterKind::Ui,
            "tests" => ChapterKind::Tests,
            "docs" => ChapterKind::Docs,
            "other" => ChapterKind::Other,
            _ => {
                dropped.tour += 1;
                continue;
            }
        };
        let mode = match ch.mode.as_str() {
            "read" => ReadMode::Read,
            "skim" => ReadMode::Skim,
            "skip" => ReadMode::Skip,
            _ => {
                dropped.tour += 1;
                continue;
            }
        };
        let mut steps = Vec::new();
        for raw in ch.steps {
            let Ok(s) = serde_json::from_value::<RawTourStep>(raw) else {
                dropped.tour += 1;
                continue;
            };
            let in_range = match idx.get(&s.hunk) {
                Some(Entry::Hunk(h)) => {
                    let range = if h.pure_deletion { h.old } else { h.new };
                    let (Ok(a), Ok(b)) = (u32::try_from(s.line_start), u32::try_from(s.line_end))
                    else {
                        dropped.tour += 1;
                        continue;
                    };
                    range.lines > 0 && a <= b && a >= range.start && b <= range.end()
                }
                _ => false,
            };
            let mut cited = s.evidence.clone();
            cited.push(s.hunk.clone());
            if !in_range || !idx.all_known(&cited) {
                dropped.tour += 1;
                continue;
            }
            steps.push(TourStep {
                hunk: s.hunk,
                line_start: u32::try_from(s.line_start).unwrap_or(0),
                line_end: u32::try_from(s.line_end).unwrap_or(0),
                note: texts.body(&s.note),
                question: texts.title(&s.question),
                evidence: s.evidence,
            });
        }
        tour.chapters.push(Chapter {
            kind,
            title: texts.title(&ch.title),
            mode,
            steps,
        });
    }
    let covered: HashSet<&str> = tour
        .chapters
        .iter()
        .flat_map(|c| c.steps.iter().map(|s| s.hunk.as_str()))
        .collect();
    tour.uncovered = ev
        .hunks
        .iter()
        .filter(|h| !covered.contains(h.id.as_str()))
        .map(|h| h.id.as_str().to_owned())
        .collect();

    let lost_cited: HashSet<&str> = ledger
        .lost
        .iter()
        .flat_map(|c| c.evidence.iter().map(String::as_str))
        .collect();
    ledger.removed_public = ev
        .symbols
        .iter()
        .filter(|s| {
            s.visibility == Visibility::Public
                && matches!(s.change, Change::Removed | Change::Renamed { .. })
        })
        .map(|s| RemovedPublic {
            symbol: s.id.as_str().to_owned(),
            name: s.name.clone(),
            path: idx
                .files
                .get(&s.file)
                .map_or_else(|| std::sync::Arc::from(""), |f| f.path.clone()),
            mentioned: lost_cited.contains(s.id.as_str()),
        })
        .collect();

    let raw_verdict = root
        .get("verdict")
        .and_then(|v| serde_json::from_value::<RawVerdict>(v.clone()).ok());
    let signals = signals(ev, deps, &tour, &ledger);
    let verdict = match raw_verdict {
        Some(v) if idx.all_known(&v.evidence) => Verdict {
            summary: texts.body(&v.summary),
            ai_risk: match v.risk.as_str() {
                "low" => AiRisk::Low,
                "medium" => AiRisk::Medium,
                "high" => AiRisk::High,
                _ => AiRisk::Unknown,
            },
            evidence: v.evidence,
            signals,
        },
        _ => {
            dropped.verdict = 1;
            Verdict {
                summary: NO_VERDICT.to_owned(),
                ai_risk: AiRisk::Unknown,
                evidence: Vec::new(),
                signals,
            }
        }
    };
    Some(Validated {
        verdict,
        impact,
        ledger,
        tour,
        dropped,
        truncated_text: texts.truncated,
    })
}

fn signals(ev: &Evidence, deps: &[Dependent], tour: &Tour, ledger: &Ledger) -> Signals {
    let total = ev.symbols.len() + ev.links.len();
    let approx = ev
        .symbols
        .iter()
        .map(|s| s.confidence)
        .chain(ev.links.iter().map(|l| l.confidence))
        .filter(|c| *c != Confidence::Exact)
        .count();
    Signals {
        removed_public: u32::try_from(ledger.removed_public.len()).unwrap_or(u32::MAX),
        uncovered_hunks: u32::try_from(tour.uncovered.len()).unwrap_or(u32::MAX),
        approximate_permille: (approx * 1000)
            .checked_div(total)
            .map_or(0, |p| u32::try_from(p).unwrap_or(1000)),
        candidates: u32::try_from(deps.len()).unwrap_or(u32::MAX),
    }
}

/// The kind of an id's text, when it is one (`F12` is a file).
pub fn id_kind(id: &str) -> Option<EvKind> {
    EvId::parse(id).map(|i| i.kind())
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
