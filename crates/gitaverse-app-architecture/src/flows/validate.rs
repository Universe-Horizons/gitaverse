//! Checks the model's answer against the request, item by item: a bad step, branch, flow or
//! description is dropped and counted, never the whole answer.
//!
//! A step names two elements of the catalogue that a relation joins (in either direction), or
//! the same container (work inside it). Its calling container is its `from` when that is a
//! container, else its `to` (an external system or an actor calling in, as a webhook does); a
//! step with no container at either end is dropped. Its citations are all known ids of the
//! request and at least one belongs to the calling container: a window of a file under its root,
//! a relation that starts or ends at it, or one of its entry points. A branch is kept only with a
//! citation; a flow keeps at most 12 steps and needs two; at most four flows are kept. A flow
//! about money, authentication or a webhook without a kept failure, retry or timeout branch gets
//! [`NO_FAILURE_NOTE`]. Texts are cut and stripped of control characters; the answer is plain
//! text and is drawn as such.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::flows::FlowsDropped;
use crate::flows::prompt::Catalogue;
use crate::flows::windows::calling_container;
use crate::model::{
    BranchKind, Confidence, ElementId, ElementKind, Flow, FlowBranch, FlowKind, FlowStep, Origin,
    StepKind,
};

/// The note of a flow about money, authentication or a webhook that cites no failure or retry.
pub(crate) const NO_FAILURE_NOTE: &str = "No failure or retry handling was cited for this flow.";

/// The most flows kept.
pub(crate) const MAX_FLOWS: usize = 4;
/// The most steps of a flow.
pub(crate) const MAX_STEPS: usize = 12;
/// The fewest steps of a flow.
pub(crate) const MIN_STEPS: usize = 2;
/// Longest title kept (characters).
pub(crate) const MAX_TITLE: usize = 120;
/// Longest message, condition, note or description kept (characters).
pub(crate) const MAX_TEXT: usize = 200;
/// Longest slug of a flow id (characters).
const MAX_SLUG: usize = 60;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    from: String,
    to: String,
    message: String,
    kind: String,
    cites: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBranch {
    after_step: u64,
    kind: String,
    condition: String,
    steps: Vec<Value>,
    cites: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFlow {
    title: String,
    kind: String,
    steps: Vec<Value>,
    branches: Vec<Value>,
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDescription {
    container: String,
    text: String,
    cites: Vec<String>,
}

/// What verification kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Verified {
    /// The flows, with ids and evidence, origin [`Origin::Model`].
    pub(crate) flows: Vec<Flow>,
    /// One-sentence descriptions of containers.
    pub(crate) descriptions: Vec<(ElementId, String)>,
    /// What was dropped.
    pub(crate) dropped: FlowsDropped,
    /// One line per flow that got [`NO_FAILURE_NOTE`]: its title and the note.
    pub(crate) notes: Vec<String>,
}

/// `text` with every control character replaced by a space, trimmed and cut at `max`
/// characters.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| {
            if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    flat.trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The slug of a flow title: lower-case ASCII letters and digits, other runs as one `-`, at most
/// 60 characters; `flow` when nothing is left.
pub(crate) fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let cut: String = out.chars().take(MAX_SLUG).collect();
    let cut = cut.trim_matches('-');
    if cut.is_empty() {
        "flow".to_owned()
    } else {
        cut.to_owned()
    }
}

/// A unit enum from its wire name.
fn word<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(Value::String(text.to_owned())).ok()
}

/// The items of `key` in `root`, parsed one by one; an item that does not parse (or a value that
/// is not a list) counts in `dropped`.
fn items<T: DeserializeOwned>(
    root: &serde_json::Map<String, Value>,
    key: &str,
    dropped: &mut u32,
) -> Vec<T> {
    match root.get(key) {
        None => Vec::new(),
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| {
                let parsed = serde_json::from_value::<T>(v.clone()).ok();
                if parsed.is_none() {
                    *dropped += 1;
                }
                parsed
            })
            .collect(),
        Some(_) => {
            *dropped += 1;
            Vec::new()
        }
    }
}

/// True when every citation is a known id and there is at least one.
fn all_known(cat: &Catalogue, cites: &[String]) -> bool {
    !cites.is_empty() && cites.iter().all(|c| cat.known(c))
}

/// A verified step, or `None` when it breaks a rule.
fn step(cat: &Catalogue, v: &Value) -> Option<FlowStep> {
    let raw: RawStep = serde_json::from_value(v.clone()).ok()?;
    let from = ElementId::parse(raw.from.trim())?;
    let to = ElementId::parse(raw.to.trim())?;
    cat.element(&from)?;
    cat.element(&to)?;
    let inside = from == to && from.kind() == ElementKind::Container;
    if !inside && !cat.joined(&from, &to) {
        return None;
    }
    let calling = calling_container(&from, &to)?;
    if !all_known(cat, &raw.cites) || !raw.cites.iter().any(|c| cat.supports(c, calling)) {
        return None;
    }
    let kind: StepKind = word(&raw.kind)?;
    let evidence = cat.evidence(&raw.cites);
    Some(FlowStep {
        message: Arc::from(clean(&raw.message, MAX_TEXT)),
        kind,
        evidence,
        from,
        to,
    })
}

/// The flow kinds an answer may give (never a deploy flow: that one is known).
fn flow_kind(text: &str) -> Option<FlowKind> {
    word::<FlowKind>(text).filter(|k| *k != FlowKind::Deploy)
}

/// The best confidence among the evidence of a flow's steps and branches.
fn confidence(steps: &[FlowStep], branches: &[FlowBranch]) -> Confidence {
    steps
        .iter()
        .chain(branches.iter().flat_map(|b| b.steps.iter()))
        .flat_map(|s| s.evidence.iter())
        .chain(branches.iter().flat_map(|b| b.evidence.iter()))
        .map(|e| e.confidence)
        .min()
        .unwrap_or(Confidence::Guess)
}

/// The participants of a flow: the ends of its steps, then of its branches' steps, in order of
/// first appearance.
fn participants(steps: &[FlowStep], branches: &[FlowBranch]) -> Vec<ElementId> {
    let mut seen = BTreeSet::new();
    steps
        .iter()
        .chain(branches.iter().flat_map(|b| b.steps.iter()))
        .flat_map(|s| [&s.from, &s.to])
        .filter(|id| seen.insert((*id).clone()))
        .cloned()
        .collect()
}

/// The verified branches of a flow whose steps `kept` (original index to new index).
fn branches(
    cat: &Catalogue,
    raw: &[Value],
    kept: &[Option<u32>],
    dropped: &mut FlowsDropped,
) -> Vec<FlowBranch> {
    let mut out = Vec::new();
    for v in raw {
        let Some(b) = serde_json::from_value::<RawBranch>(v.clone()).ok() else {
            dropped.steps += 1;
            continue;
        };
        let after = usize::try_from(b.after_step)
            .ok()
            .filter(|i| *i < kept.len());
        let kind: Option<BranchKind> = word(&b.kind);
        let (Some(after), Some(kind)) = (after, kind) else {
            dropped.steps += 1;
            continue;
        };
        if !all_known(cat, &b.cites) {
            dropped.steps += 1;
            continue;
        }
        // The kept step at or before the one it follows.
        let after_step = kept
            .iter()
            .take(after + 1)
            .rev()
            .find_map(|k| *k)
            .unwrap_or(0);
        let mut steps = Vec::new();
        for s in &b.steps {
            match step(cat, s) {
                Some(s) if steps.len() < MAX_STEPS => steps.push(s),
                _ => dropped.steps += 1,
            }
        }
        out.push(FlowBranch {
            after_step,
            kind,
            condition: Arc::from(clean(&b.condition, MAX_TEXT)),
            steps,
            evidence: cat.evidence(&b.cites),
        });
    }
    out
}

/// One flow, or `None` when it is dropped (its dropped steps and branches are counted).
fn flow(cat: &Catalogue, raw: &RawFlow, dropped: &mut FlowsDropped) -> Option<Flow> {
    let kind = flow_kind(&raw.kind)?;
    let title = clean(&raw.title, MAX_TITLE);
    if title.is_empty() {
        return None;
    }
    let mut steps: Vec<FlowStep> = Vec::new();
    let mut kept: Vec<Option<u32>> = Vec::new();
    for v in &raw.steps {
        match step(cat, v) {
            Some(s) if steps.len() < MAX_STEPS => {
                kept.push(Some(u32::try_from(steps.len()).unwrap_or(u32::MAX)));
                steps.push(s);
            }
            _ => {
                kept.push(None);
                dropped.steps += 1;
            }
        }
    }
    if steps.len() < MIN_STEPS {
        return None;
    }
    let branches = branches(cat, &raw.branches, &kept, dropped);
    let handled = branches.iter().any(|b| {
        matches!(
            b.kind,
            BranchKind::Failure | BranchKind::Retry | BranchKind::Timeout
        )
    });
    let needs_handling = matches!(kind, FlowKind::Payment | FlowKind::Auth | FlowKind::Webhook);
    let note = if needs_handling && !handled {
        Some(Arc::from(NO_FAILURE_NOTE))
    } else {
        Some(clean(&raw.note, MAX_TEXT))
            .filter(|n| !n.is_empty())
            .map(Arc::from)
    };
    Some(Flow {
        id: ElementId::flow("flow"),
        title: Arc::from(title),
        kind,
        participants: participants(&steps, &branches),
        confidence: confidence(&steps, &branches),
        steps,
        branches,
        origin: Origin::Model,
        note,
    })
}

/// The id of a flow titled `title`: `flow:<slug>`, with `-2`, `-3`, ... when the model or an
/// earlier flow of the answer has it.
fn flow_id(title: &str, taken: &BTreeSet<ElementId>) -> ElementId {
    let base = slug(title);
    let mut id = ElementId::flow(&base);
    let mut n = 2_u32;
    while taken.contains(&id) {
        id = ElementId::flow(&format!("{base}-{n}"));
        n += 1;
    }
    id
}

/// Parses and verifies `text` against the request `cat`; `None` when it is not a JSON object
/// (nothing is usable then).
pub(crate) fn verify(text: &str, cat: &Catalogue) -> Option<Verified> {
    let root: Value = serde_json::from_str(text).ok()?;
    let root = root.as_object()?;
    let mut dropped = FlowsDropped::default();
    let mut taken = cat.flow_ids.clone();
    let mut flows = Vec::new();
    let mut notes = Vec::new();
    for raw in items::<RawFlow>(root, "flows", &mut dropped.flows) {
        if flows.len() == MAX_FLOWS {
            dropped.flows += 1;
            continue;
        }
        let Some(mut f) = flow(cat, &raw, &mut dropped) else {
            dropped.flows += 1;
            continue;
        };
        f.id = flow_id(&f.title, &taken);
        taken.insert(f.id.clone());
        if f.note.as_deref() == Some(NO_FAILURE_NOTE) {
            notes.push(format!("{}: {NO_FAILURE_NOTE}", f.title));
        }
        flows.push(f);
    }
    let mut descriptions = Vec::new();
    for d in items::<RawDescription>(root, "descriptions", &mut dropped.descriptions) {
        let id = ElementId::parse(d.container.trim())
            .filter(|id| cat.is_container(id))
            .filter(|id| {
                descriptions
                    .iter()
                    .all(|(seen, _): &(ElementId, String)| seen != id)
            });
        let text = clean(&d.text, MAX_TEXT);
        match id {
            Some(id)
                if !text.is_empty()
                    && all_known(cat, &d.cites)
                    && d.cites.iter().any(|c| cat.supports(c, &id)) =>
            {
                descriptions.push((id, text));
            }
            _ => dropped.descriptions += 1,
        }
    }
    Some(Verified {
        flows,
        descriptions,
        dropped,
        notes,
    })
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
