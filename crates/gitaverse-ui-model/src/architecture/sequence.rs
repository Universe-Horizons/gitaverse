//! A flow as a sequence diagram (ui-spec.md sections 10 and 15.6 to 15.8): its participants as
//! column heads, its messages as numbered rows, its failure and retry blocks, all with their
//! places in layout units (pixels at 100 %); what lights up when a participant or a message is
//! pointed at, focused or selected; the evidence of a selected message; and the dot that runs
//! along the lit messages.
//!
//! The sequence answers and moves by the rules of the other diagrams, with the same state
//! ([`ArchView::hover`], [`ArchView::cursor`], [`ArchView::canvas_focus`],
//! [`ArchView::flow_since_ms`]) and the same constants ([`FLOW_FADE`], [`FLOW_LIT_RADIUS`]).
//! A message has no element id, so the selected message and the keyboard's are
//! [`FlowsState::step`](super::FlowsState::step) and
//! [`FlowsState::step_cursor`](super::FlowsState::step_cursor).

use crate::graph::Point;

use super::ages::{AgeView, age_of, age_view};
use super::details::{DetailEvidence, evidence_rows};
use super::flows::{block_title, flow_marker};
use super::highlight::Strength;
use super::motion::{FLOW_FADE, FLOW_LIT_RADIUS, FlowMark, narrow};
use super::since::{compared_label, shown_status, status_sentence};
use super::texts::{element_kind_line, element_name, part_name, tone_and_icon};
use super::{
    ArchModel, ArchView, BranchKind, ElementId, Evidence, Flow, FlowKind, FlowStep, Status,
    StepKind, Tone,
};

/// The width of a participant's column.
pub const SEQUENCE_COLUMN_W: f64 = 200.0;
/// The height of the participants' heads, above the first row.
pub const SEQUENCE_HEAD_H: f64 = 72.0;
/// The height of a row (a message, or a block's start or end).
pub const SEQUENCE_ROW_H: f64 = 40.0;
/// The margin around the sequence.
pub const SEQUENCE_MARGIN: f64 = 16.0;
/// How long the dot takes along one lit message.
pub const SEQUENCE_STEP_MS: u32 = 700;

/// A participant: a column head, drawn as a part's card without the path line.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowParticipant {
    /// The element.
    pub id: ElementId,
    /// Its name.
    pub title: String,
    /// The kind in words, then the technology (the card's kind line).
    pub subtitle: String,
    /// The kind whose colour it wears ([`tone_of`](super::tone_of)).
    pub tone: Tone,
    /// The Material Symbols name of its icon.
    pub icon: &'static str,
    /// Its status against the baseline: new, changed or removed.
    pub status: Option<Status>,
    /// Its age when it is fairly new.
    pub age: Option<AgeView>,
    /// Its accessible name, with the status and age sentences.
    pub name: String,
    /// The centre of its column.
    pub x: f64,
}

/// What a row of a sequence is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlowRowKind {
    /// A message.
    Message {
        /// Its number, from 1, in the order of the rows.
        number: usize,
        /// The sender: an index of [`FlowLayout::participants`].
        from: usize,
        /// The receiver.
        to: usize,
        /// What it does.
        step: StepKind,
        /// Drawn dashed: a response or an asynchronous message.
        dashed: bool,
    },
    /// The start of a failure, retry, timeout or alternative block.
    BlockStart(BranchKind),
    /// Its end.
    BlockEnd(BranchKind),
}

/// A row of a sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowRow {
    /// What it is.
    pub kind: FlowRowKind,
    /// A message's text, or a block's title ("if payment fails", "retry, 3 times").
    pub text: String,
    /// The block it belongs to: the index of the block's start row (a start or end row names
    /// its own block); `None` on the main path.
    pub block: Option<usize>,
    /// Its line's height in the sequence.
    pub y: f64,
    /// A message's start: the sender's centre. A block row: the left of its frame (the
    /// leftmost centre of its messages' participants).
    pub from_x: f64,
    /// A message's end: the receiver's centre. A block row: the right of its frame.
    pub to_x: f64,
    /// A message's evidence (a block's for its start row).
    pub evidence: Vec<Evidence>,
}

impl FlowRow {
    /// Whether it is a message (not a block's start or end).
    pub fn is_message(&self) -> bool {
        matches!(self.kind, FlowRowKind::Message { .. })
    }

    /// A message's sender and receiver.
    pub fn ends(&self) -> Option<(usize, usize)> {
        match self.kind {
            FlowRowKind::Message { from, to, .. } => Some((from, to)),
            _ => None,
        }
    }
}

/// A flow laid out as a sequence diagram, in layout units (pixels at 100 %). The view paints at
/// these places and adds nothing of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowLayout {
    /// The flow.
    pub flow: ElementId,
    /// Its title.
    pub title: String,
    /// What it is about.
    pub kind: FlowKind,
    /// [`AI_CITED_TEXT`](super::AI_CITED_TEXT) for a flow from Claude.
    pub marker: Option<&'static str>,
    /// The participants, in the order they first appear.
    pub participants: Vec<FlowParticipant>,
    /// The rows, top to bottom.
    pub rows: Vec<FlowRow>,
    /// The flow's note ("No failure or retry handling was cited for this flow.").
    pub note: Option<String>,
    /// The whole width.
    pub width: f64,
    /// The whole height.
    pub height: f64,
}

impl FlowLayout {
    /// The participant `id`, as an index of [`participants`](Self::participants).
    pub fn participant_of(&self, id: &ElementId) -> Option<usize> {
        self.participants.iter().position(|p| p.id == *id)
    }

    /// The message rows, in order.
    pub fn messages(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.is_message())
            .map(|(i, _)| i)
    }
}

/// The centre of column `i`.
fn column_x(i: usize) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "a column index")]
    let i = i as f64;
    SEQUENCE_MARGIN + SEQUENCE_COLUMN_W * (i + 0.5)
}

/// The line of row `r`.
fn row_y(r: usize) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "a row index")]
    let r = r as f64;
    SEQUENCE_MARGIN + SEQUENCE_HEAD_H + SEQUENCE_ROW_H * (r + 0.5)
}

/// What the rows of a flow are before they are placed.
enum Item<'a> {
    Step(&'a FlowStep, bool),
    Start(BranchKind, String, &'a [Evidence]),
    End(BranchKind),
}

/// The rows of `flow` in order: each step of the main path, each branch after the step it
/// follows (a branch after the last step, or beyond, at the end).
fn items<'a>(flow: &'a Flow) -> Vec<Item<'a>> {
    let mut out = Vec::new();
    let push_branches = |out: &mut Vec<Item<'a>>, keep: &dyn Fn(usize) -> bool| {
        for b in flow
            .branches
            .iter()
            .filter(|b| keep(usize::try_from(b.after_step).unwrap_or(usize::MAX)))
        {
            out.push(Item::Start(
                b.kind,
                block_title(b.kind, &b.condition),
                &b.evidence,
            ));
            for s in &b.steps {
                out.push(Item::Step(s, true));
            }
            out.push(Item::End(b.kind));
        }
    };
    let last = flow.steps.len().saturating_sub(1);
    for (i, s) in flow.steps.iter().enumerate() {
        out.push(Item::Step(s, false));
        if i < last {
            push_branches(&mut out, &|after| after == i);
        }
    }
    push_branches(&mut out, &|after| after >= last);
    out
}

/// `flow` laid out as a sequence for `view` at `now_ms`: its participants in the order they
/// first appear (then any it lists that no message names), each with the tone, icon, status
/// and age its card has in the other diagrams; its messages numbered, a response or an
/// asynchronous message dashed; each block framed by a start row titled "if …" or "retry, …"
/// and an end row; and its note.
pub fn flow_layout(view: &ArchView, flow: &Flow, now_ms: i64) -> FlowLayout {
    let empty = ArchModel::default();
    let model = view.model.as_deref().unwrap_or(&empty);
    let items = items(flow);
    let mut order: Vec<ElementId> = Vec::new();
    let mut note = |id: &ElementId| {
        if !order.contains(id) {
            order.push(id.clone());
        }
    };
    for it in &items {
        if let Item::Step(s, _) = it {
            note(&s.from);
            note(&s.to);
        }
    }
    for p in &flow.participants {
        note(p);
    }
    let label = compared_label(view);
    let participants: Vec<FlowParticipant> = order
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let (tone, icon) = tone_and_icon(model, id);
            let status = shown_status(view.diff.as_deref(), id);
            let age = age_of(view, id).and_then(|a| age_view(&a, now_ms));
            let mut name = part_name(model, id);
            name.status = status
                .zip(label)
                .map(|(s, l)| status_sentence(s, l))
                .filter(|s| !s.is_empty());
            name.age = age.as_ref().map(|a| a.sentence.clone());
            FlowParticipant {
                id: id.clone(),
                title: element_name(model, id),
                subtitle: element_kind_line(model, id),
                tone,
                icon,
                status,
                age,
                name: name.text(),
                x: column_x(i),
            }
        })
        .collect();
    let at = |id: &ElementId| order.iter().position(|x| x == id).unwrap_or(0);
    let mut rows: Vec<FlowRow> = Vec::with_capacity(items.len());
    let mut number = 0usize;
    let mut open: Option<usize> = None;
    for (r, it) in items.iter().enumerate() {
        match it {
            Item::Step(s, in_block) => {
                number += 1;
                let (from, to) = (at(&s.from), at(&s.to));
                rows.push(FlowRow {
                    kind: FlowRowKind::Message {
                        number,
                        from,
                        to,
                        step: s.kind,
                        dashed: matches!(s.kind, StepKind::Response | StepKind::Async),
                    },
                    text: s.message.to_string(),
                    block: open.filter(|_| *in_block),
                    y: row_y(r),
                    from_x: column_x(from),
                    to_x: column_x(to),
                    evidence: s.evidence.clone(),
                });
            }
            Item::Start(kind, title, evidence) => {
                open = Some(r);
                rows.push(FlowRow {
                    kind: FlowRowKind::BlockStart(*kind),
                    text: title.clone(),
                    block: open,
                    y: row_y(r),
                    from_x: 0.0,
                    to_x: 0.0,
                    evidence: evidence.to_vec(),
                });
            }
            Item::End(kind) => {
                rows.push(FlowRow {
                    kind: FlowRowKind::BlockEnd(*kind),
                    text: String::new(),
                    block: open,
                    y: row_y(r),
                    from_x: 0.0,
                    to_x: 0.0,
                    evidence: Vec::new(),
                });
                open = None;
            }
        }
    }
    frame_blocks(&mut rows);
    #[expect(clippy::cast_precision_loss, reason = "counts of columns and rows")]
    let (columns, lines) = (participants.len() as f64, rows.len() as f64);
    FlowLayout {
        flow: flow.id.clone(),
        title: flow.title.to_string(),
        kind: flow.kind,
        marker: flow_marker(flow),
        participants,
        rows,
        note: flow.note.as_ref().map(ToString::to_string),
        width: 2.0 * SEQUENCE_MARGIN + SEQUENCE_COLUMN_W * columns,
        height: 2.0 * SEQUENCE_MARGIN + SEQUENCE_HEAD_H + SEQUENCE_ROW_H * lines,
    }
}

/// Gives each block's start and end rows the horizontal extent of its messages.
fn frame_blocks(rows: &mut [FlowRow]) {
    let mut extents: Vec<(usize, f64, f64)> = Vec::new();
    for r in rows.iter() {
        let (Some(b), true) = (r.block, r.is_message()) else {
            continue;
        };
        let (lo, hi) = (r.from_x.min(r.to_x), r.from_x.max(r.to_x));
        match extents.iter_mut().find(|(k, _, _)| *k == b) {
            Some(e) => {
                e.1 = e.1.min(lo);
                e.2 = e.2.max(hi);
            }
            None => extents.push((b, lo, hi)),
        }
    }
    for r in rows.iter_mut().filter(|r| !r.is_message()) {
        if let Some((_, lo, hi)) = extents.iter().find(|(k, _, _)| Some(*k) == r.block) {
            r.from_x = *lo;
            r.to_x = *hi;
        }
    }
}

/// What a sequence lights.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SequenceHighlight {
    /// The participant whose messages are lit (an index of [`FlowLayout::participants`]);
    /// `None` when a message lights itself.
    pub participant: Option<usize>,
    /// The lit message rows, in order.
    pub lit: Vec<usize>,
}

/// What `view` lights in `layout`: the participant under the pointer ([`ArchView::hover`]),
/// else the keyboard's ([`ArchView::cursor`], while [`ArchView::canvas_focus`]), lights the
/// messages that leave it or reach it, in their order; with neither, the keyboard's message
/// ([`FlowsState::step_cursor`](super::FlowsState::step_cursor), while the canvas has the
/// focus) or else the selected message ([`FlowsState::step`](super::FlowsState::step)) lights
/// itself. `None` when nothing applies.
pub fn sequence_highlight(view: &ArchView, layout: &FlowLayout) -> Option<SequenceHighlight> {
    let participant = view
        .hover
        .as_ref()
        .and_then(|id| layout.participant_of(id))
        .or_else(|| {
            view.cursor
                .as_ref()
                .filter(|_| view.canvas_focus)
                .and_then(|id| layout.participant_of(id))
        });
    if let Some(p) = participant {
        let lit = layout
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.ends().is_some_and(|(f, t)| f == p || t == p))
            .map(|(i, _)| i)
            .collect();
        return Some(SequenceHighlight {
            participant: Some(p),
            lit,
        });
    }
    let message = |i: &usize| layout.rows.get(*i).is_some_and(FlowRow::is_message);
    view.flows
        .step_cursor
        .filter(|_| view.canvas_focus)
        .filter(message)
        .or_else(|| view.flows.step.filter(message))
        .map(|row| SequenceHighlight {
            participant: None,
            lit: vec![row],
        })
}

/// How strongly the row `i` is drawn: [`Strength::Normal`] without a highlight; with one, a lit
/// message is [`Strength::Lit`], and so are a block's start and end rows when one of its
/// messages is lit; the rest [`Strength::Stepped`].
pub fn sequence_row_strength(
    layout: &FlowLayout,
    hl: Option<&SequenceHighlight>,
    i: usize,
) -> Strength {
    let Some(hl) = hl else {
        return Strength::Normal;
    };
    let lit = match layout.rows.get(i) {
        Some(r) if r.is_message() => hl.lit.contains(&i),
        Some(r) => r.block.is_some_and(|b| {
            hl.lit
                .iter()
                .any(|l| layout.rows.get(*l).is_some_and(|x| x.block == Some(b)))
        }),
        None => false,
    };
    if lit {
        Strength::Lit
    } else {
        Strength::Stepped
    }
}

/// How strongly the participant `p` is drawn: [`Strength::Normal`] without a highlight; with
/// one, [`Strength::Lit`] when it is the highlighted participant or an end of a lit message,
/// else [`Strength::Stepped`].
pub fn sequence_participant_strength(
    layout: &FlowLayout,
    hl: Option<&SequenceHighlight>,
    p: usize,
) -> Strength {
    let Some(hl) = hl else {
        return Strength::Normal;
    };
    let end = hl.lit.iter().any(|i| {
        layout
            .rows
            .get(*i)
            .and_then(FlowRow::ends)
            .is_some_and(|(f, t)| f == p || t == p)
    });
    if hl.participant == Some(p) || end {
        Strength::Lit
    } else {
        Strength::Stepped
    }
}

/// What the Details panel shows for a selected message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StepDetails {
    /// Its number.
    pub number: usize,
    /// The sender's name.
    pub from: String,
    /// The receiver's name.
    pub to: String,
    /// The message.
    pub text: String,
    /// What it does.
    pub kind: StepKind,
    /// That in words ("request", "response").
    pub kind_word: &'static str,
    /// Its evidence, as a part's Details lists its own.
    pub evidence: Vec<DetailEvidence>,
}

/// What a step of kind `kind` does, in words.
pub fn step_kind_word(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Request => "request",
        StepKind::Response => "response",
        StepKind::Async => "asynchronous message",
        StepKind::Store => "write to a store",
        StepKind::Publish => "message published",
        StepKind::Consume => "message consumed",
        StepKind::Internal => "work inside one part",
    }
}

/// The Details of the message in row `row` of `layout`: its number, its two participants'
/// names (from `view`'s model, as the cards name them), its text, its kind and its evidence;
/// `None` for a block row and an index out of range.
pub fn step_details(view: &ArchView, layout: &FlowLayout, row: usize) -> Option<StepDetails> {
    let r = layout.rows.get(row)?;
    let FlowRowKind::Message {
        number,
        from,
        to,
        step,
        ..
    } = r.kind
    else {
        return None;
    };
    let name = |i: usize| {
        let p = layout.participants.get(i)?;
        Some(
            view.model
                .as_deref()
                .map_or_else(|| p.title.clone(), |m| element_name(m, &p.id)),
        )
    };
    Some(StepDetails {
        number,
        from: name(from)?,
        to: name(to)?,
        text: r.text.clone(),
        kind: step,
        kind_word: step_kind_word(step),
        evidence: evidence_rows(&r.evidence),
    })
}

/// The dot of a sequence at `now_ms` (ui-spec.md section 15.8): one dot at a time, which
/// travels the lit messages of `hl` one after the other in their order, [`SEQUENCE_STEP_MS`]
/// along each, then rests for one step and starts again from the first. `since_ms` is when the
/// highlight began ([`ArchView::flow_since_ms`]), so the dot starts on the first lit message.
///
/// [`FlowMark::edge`] is the index of the message's row in [`FlowLayout::rows`], and
/// [`FlowMark::at`] lies on that row, between its `from_x` and `to_x` at its `y`. The dot wears
/// the tone of the participant the message leaves, fades in and out over [`FLOW_FADE`] of the
/// way, and its opacity carries `level` ([`flow_level`](super::flow_level)). Empty when `level`
/// is 0.0 (motion off, or the diagram at rest) or nothing is lit: a sequence at rest does not
/// move, its numbers give the order.
pub fn sequence_marks(
    layout: &FlowLayout,
    hl: &SequenceHighlight,
    level: f32,
    since_ms: i64,
    now_ms: i64,
) -> Vec<FlowMark> {
    if level <= 0.0 || hl.lit.is_empty() {
        return Vec::new();
    }
    let step = i64::from(SEQUENCE_STEP_MS);
    let n = i64::try_from(hl.lit.len()).unwrap_or(i64::MAX - 1);
    let cycle = step.saturating_mul(n.saturating_add(1));
    let into = now_ms.saturating_sub(since_ms).max(0).rem_euclid(cycle);
    let Some(row) = usize::try_from(into / step)
        .ok()
        .and_then(|k| hl.lit.get(k).copied())
    else {
        return Vec::new();
    };
    let Some(r) = layout.rows.get(row) else {
        return Vec::new();
    };
    let Some((from, _)) = r.ends() else {
        return Vec::new();
    };
    #[expect(clippy::cast_precision_loss, reason = "milliseconds within one step")]
    let t = (into % step) as f64 / f64::from(SEQUENCE_STEP_MS);
    let fade = (narrow(t.min(1.0 - t)) / FLOW_FADE).clamp(0.0, 1.0);
    vec![FlowMark {
        edge: row,
        at: Point {
            x: r.from_x + (r.to_x - r.from_x) * t,
            y: r.y,
        },
        radius: FLOW_LIT_RADIUS,
        opacity: fade * level,
        tone: layout.participants.get(from).map(|p| p.tone),
        status: None,
    }]
}

#[cfg(test)]
#[path = "sequence_tests.rs"]
mod tests;
