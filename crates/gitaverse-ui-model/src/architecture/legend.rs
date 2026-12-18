//! The legend under the canvas (ui-spec.md sections 5.5 and 15.5): what the current diagram
//! shows, by kind (or by layer in Components) with counts, and the samples of the lines.
//!
//! With a baseline it holds the statuses with their counts and the **Show removed** chip
//! ("Status since 30 days ago"), and when a drawn part is fairly new the four age steps
//! ("Fairly new").

use super::ages::{AGES_CUT_TEXT, AgeStep};
use super::layout::{ArchLayout, Shape};
use super::since::{status_entry_name, status_icon, status_word};
use super::texts::{count, to_u64, tone_icon};
use super::{
    ArchModel, ArchView, BaselineState, Diagram, ElementKind, LegendKey, Since, Status, Tone,
};

/// What a legend group is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LegendGroupKind {
    /// The kinds of parts drawn ("Kinds").
    Kinds,
    /// The layers drawn, in Components ("Layers").
    Layers,
    /// The statuses against the baseline, with their counts ("Status since 30 days ago").
    Status,
    /// The steps of "fairly new" ("Fairly new").
    Age,
    /// The samples of the lines ("Lines").
    Lines,
}

/// The sample a line entry shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineSample {
    /// A solid line: read from a file.
    Solid,
    /// A dashed line: inferred.
    Dashed,
    /// A moving dot: the way of the call (Motion on).
    Dot,
    /// An arrowhead: the way of the call (Motion off).
    Arrow,
}

/// One entry of the legend.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LegendEntry {
    /// What it stands for, when hovering or focusing it highlights something.
    pub key: Option<LegendKey>,
    /// The chip's tone (kinds and layers).
    pub tone: Option<Tone>,
    /// The chip's icon (kinds and layers).
    pub icon: Option<&'static str>,
    /// The line sample (lines).
    pub sample: Option<LineSample>,
    /// Its words ("Service or API", "Core", "read from a file").
    pub label: String,
    /// How many parts (kinds, layers and statuses).
    pub count: Option<usize>,
    /// Its accessible name ("Service or API, 1 part, highlight"; "New, 1 part, show only
    /// these").
    pub name: String,
    /// The age step whose glow swatch it shows (the "Fairly new" group).
    pub step: Option<AgeStep>,
    /// A status entry that is the status filter ([`arch_legend`]).
    pub pressed: bool,
}

/// One group of the legend.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LegendGroup {
    /// What it is about.
    pub kind: LegendGroupKind,
    /// Its short heading ("Kinds", "Layers", "Status", "Fairly new", "Lines"), also a stable
    /// key.
    pub title: &'static str,
    /// Its heading as shown ("Kinds", "Status since 30 days ago").
    pub heading: String,
    /// Its entries, in order.
    pub entries: Vec<LegendEntry>,
    /// The Status group's **Show removed** chip: whether removed parts are drawn.
    pub removed_shown: Option<bool>,
    /// A line after the entries ("Only the last 512 commits were searched for ages.").
    pub note: Option<&'static str>,
}

/// The legend of a diagram.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ArchLegend {
    /// Its groups, in order.
    pub groups: Vec<LegendGroup>,
}

/// The note of the Status group while nothing is compared (Since is Nothing): the sentence of
/// the approved mock's counts strip.
pub const STATUS_HIDDEN_TEXT: &str =
    "Changes are hidden. Choose a baseline in Since to see what is new, changed or removed.";
/// The note of the Status group when the chosen baseline cannot be read.
pub const STATUS_UNAVAILABLE_TEXT: &str = "This baseline is not available.";
/// The note of the Status group while the default baseline is decided or the baseline is read.
pub const STATUS_READING_TEXT: &str = "Reading the baseline…";

/// The line sample's words.
pub const LINE_SOLID: &str = "read from a file";
/// The dashed sample's words.
pub const LINE_DASHED: &str = "inferred (≈)";
/// The moving dot's words (Motion on).
pub const LINE_DOT: &str = "a moving dot runs the way of the call";
/// The arrowhead's words (Motion off).
pub const LINE_ARROW: &str = "the arrowhead points the way of the call";

/// The legend of `layout` (a diagram of `model`): the kinds it draws in [`Tone::KINDS`] order
/// with how many parts each (Components: its layers, top to bottom, "Other" last); with a
/// baseline ([`ArchLayout::since`]) the three statuses with how many parts of this diagram have
/// each (removed ones that "Show removed" hides included) and whether removed parts are shown;
/// when a drawn part is fairly new the four age steps, with the line that says the ages were cut
/// when they were; then the three line samples, the last of which says how the way of a call
/// shows: a moving dot with `motion` on ([`motion_on`](super::motion_on)), the arrowhead
/// without.
pub fn legend(model: &ArchModel, layout: &ArchLayout, motion: bool) -> ArchLegend {
    let _ = model;
    let mut groups = Vec::new();
    if layout.diagram == Diagram::Components {
        let entries: Vec<LegendEntry> = layout
            .groups
            .iter()
            .map(|g| {
                let parts: usize = layout
                    .nodes
                    .iter()
                    .filter(|n| g.lanes.contains(&n.lane))
                    .map(|n| if n.shape == Shape::Group { n.holds } else { 1 })
                    .sum();
                tone_entry(
                    g.tone,
                    &g.label,
                    parts,
                    tone_icon(Some(ElementKind::Component), g.tone),
                )
            })
            .collect();
        if !entries.is_empty() {
            groups.push(group(LegendGroupKind::Layers, "Layers", entries));
        }
    } else {
        let entries: Vec<LegendEntry> = Tone::KINDS
            .into_iter()
            .filter_map(|tone| {
                let n = layout.nodes.iter().filter(|n| n.tone == tone).count();
                (n > 0).then(|| tone_entry(tone, tone.label(), n, tone_icon(None, tone)))
            })
            .collect();
        if !entries.is_empty() {
            groups.push(group(LegendGroupKind::Kinds, "Kinds", entries));
        }
    }
    if let Some(label) = &layout.since {
        let counts = status_counts(layout);
        let entries = [Status::New, Status::Changed, Status::Removed]
            .into_iter()
            .map(|status| {
                let n = match status {
                    Status::New => counts.new,
                    Status::Changed => counts.changed,
                    Status::Removed | Status::Unchanged => counts.removed,
                };
                LegendEntry {
                    key: Some(LegendKey::Status(status)),
                    tone: None,
                    icon: Some(status_icon(status)),
                    sample: None,
                    label: status_word(status).to_owned(),
                    count: Some(n),
                    name: status_entry_name(status, u32::try_from(n).unwrap_or(u32::MAX)),
                    step: None,
                    pressed: false,
                }
            })
            .collect();
        let mut g = group(LegendGroupKind::Status, "Status", entries);
        g.heading = format!("Status since {label}");
        g.removed_shown = Some(layout.show_removed);
        groups.push(g);
    }
    if layout.nodes.iter().any(|n| n.age.is_some()) {
        let entries = AgeStep::ALL
            .into_iter()
            .map(|step| LegendEntry {
                key: None,
                tone: None,
                icon: None,
                sample: None,
                label: step.label().to_owned(),
                count: None,
                name: step.label().to_owned(),
                step: Some(step),
                pressed: false,
            })
            .collect();
        let mut g = group(LegendGroupKind::Age, "Fairly new", entries);
        g.note = layout.ages_cut.then_some(AGES_CUT_TEXT);
        groups.push(g);
    }
    groups.push(LegendGroup {
        kind: LegendGroupKind::Lines,
        title: "Lines",
        heading: "Lines".to_owned(),
        removed_shown: None,
        note: None,
        entries: vec![
            line_entry(None, LineSample::Solid, LINE_SOLID),
            line_entry(Some(LegendKey::Inferred), LineSample::Dashed, LINE_DASHED),
            if motion {
                line_entry(None, LineSample::Dot, LINE_DOT)
            } else {
                line_entry(None, LineSample::Arrow, LINE_ARROW)
            },
        ],
    });
    ArchLegend { groups }
}

/// How many parts of `layout` have each status, as the legend's Status group counts them: the
/// drawn parts that wear a badge (new, changed, removed), and the removed parts that **Show
/// removed** off leaves out counted with the removed. The Since button's tooltip counts from
/// here too ([`since_tooltip`](super::since_tooltip)), so the two never disagree.
pub fn status_counts(layout: &ArchLayout) -> StatusCounts {
    let of = |status: Status| {
        layout
            .nodes
            .iter()
            .filter(|x| x.status == Some(status))
            .count()
    };
    StatusCounts {
        new: of(Status::New),
        changed: of(Status::Changed),
        removed: of(Status::Removed) + layout.hidden_removed,
        removed_drawn: layout.show_removed,
    }
}

/// How many parts of a diagram have each status ([`status_counts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StatusCounts {
    /// New parts.
    pub new: usize,
    /// Changed parts.
    pub changed: usize,
    /// Removed parts, drawn or left out.
    pub removed: usize,
    /// The removed parts are drawn (**Show removed** is on), so they wear their badge.
    pub removed_drawn: bool,
}

impl StatusCounts {
    /// The parts that wear a status badge: the new, the changed, and the removed while they are
    /// drawn.
    pub const fn badged(&self) -> usize {
        let removed = if self.removed_drawn { self.removed } else { 0 };
        self.new
            .saturating_add(self.changed)
            .saturating_add(removed)
    }
}

/// The legend of `layout` as `view` shows it: [`legend`], the status entry of the status filter
/// pressed. A tab that can have a baseline (a repository, or a folder with a saved model) keeps
/// its Status group while nothing is compared, so the legend is as high with a comparison as
/// without one: the group then has no entries and says why ([`STATUS_HIDDEN_TEXT`] when Since
/// is Nothing, [`STATUS_UNAVAILABLE_TEXT`] when the baseline cannot be read,
/// [`STATUS_READING_TEXT`] while it is decided or read).
pub fn arch_legend(view: &ArchView, layout: &ArchLayout, motion: bool) -> ArchLegend {
    let Some(model) = view.merged.as_deref().or(view.model.as_deref()) else {
        return ArchLegend::default();
    };
    let mut out = legend(model, layout, motion);
    let has_status = out.groups.iter().any(|g| g.kind == LegendGroupKind::Status);
    if !has_status && (view.repository || view.saved_document.is_some()) {
        let at = out
            .groups
            .iter()
            .position(|g| matches!(g.kind, LegendGroupKind::Kinds | LegendGroupKind::Layers))
            .map_or(0, |i| i + 1);
        let mut g = group(LegendGroupKind::Status, "Status", Vec::new());
        g.note = Some(status_note(view));
        out.groups.insert(at, g);
    }
    let pressed = view.status_filter.status();
    for g in &mut out.groups {
        for e in &mut g.entries {
            e.pressed = matches!(e.key, Some(LegendKey::Status(s)) if Some(s) == pressed);
        }
    }
    out
}

/// Why the Status group has no entries.
fn status_note(view: &ArchView) -> &'static str {
    if view.since == Since::Nothing {
        STATUS_HIDDEN_TEXT
    } else if matches!(view.baseline, BaselineState::Unavailable(_)) {
        STATUS_UNAVAILABLE_TEXT
    } else {
        STATUS_READING_TEXT
    }
}

fn group(kind: LegendGroupKind, title: &'static str, entries: Vec<LegendEntry>) -> LegendGroup {
    LegendGroup {
        kind,
        title,
        heading: title.to_owned(),
        entries,
        removed_shown: None,
        note: None,
    }
}

fn tone_entry(tone: Tone, label: &str, parts: usize, icon: &'static str) -> LegendEntry {
    LegendEntry {
        key: Some(LegendKey::Tone(tone)),
        tone: Some(tone),
        icon: Some(icon),
        sample: None,
        label: label.to_owned(),
        count: Some(parts),
        name: format!(
            "{label}, {}, highlight",
            count(to_u64(parts), "part", "parts")
        ),
        step: None,
        pressed: false,
    }
}

fn line_entry(key: Option<LegendKey>, sample: LineSample, label: &str) -> LegendEntry {
    LegendEntry {
        key,
        tone: None,
        icon: None,
        sample: Some(sample),
        label: label.to_owned(),
        count: None,
        name: label.to_owned(),
        step: None,
        pressed: false,
    }
}
