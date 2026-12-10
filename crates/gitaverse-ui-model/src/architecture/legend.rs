//! The legend under the canvas (ui-spec.md sections 5.5 and 15.5): what the current diagram
//! shows, by kind (or by layer in Components) with counts, and the samples of the lines.
//!
//! A group is a list of entries with keys, so that later waves add the status and age groups.

use super::layout::{ArchLayout, Shape};
use super::texts::{count, to_u64, tone_icon};
use super::{ArchModel, Diagram, ElementKind, LegendKey, Tone};

/// What a legend group is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LegendGroupKind {
    /// The kinds of parts drawn ("Kinds").
    Kinds,
    /// The layers drawn, in Components ("Layers").
    Layers,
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
    /// How many parts (kinds and layers).
    pub count: Option<usize>,
    /// Its accessible name ("Service or API, 1 part, highlight").
    pub name: String,
}

/// One group of the legend.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LegendGroup {
    /// What it is about.
    pub kind: LegendGroupKind,
    /// Its heading ("Kinds", "Layers", "Lines").
    pub title: &'static str,
    /// Its entries, in order.
    pub entries: Vec<LegendEntry>,
}

/// The legend of a diagram.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ArchLegend {
    /// Its groups, in order.
    pub groups: Vec<LegendGroup>,
}

/// The line sample's words.
pub const LINE_SOLID: &str = "read from a file";
/// The dashed sample's words.
pub const LINE_DASHED: &str = "inferred (≈)";
/// The moving dot's words (Motion on).
pub const LINE_DOT: &str = "a moving dot runs the way of the call";
/// The arrowhead's words (Motion off).
pub const LINE_ARROW: &str = "the arrowhead points the way of the call";

/// The legend of `layout` (a diagram of `model`): the kinds it draws in [`Tone::KINDS`] order
/// with how many parts each (Components: its layers, top to bottom, "Other" last), then the
/// three line samples, the last of which says how the way of a call shows: a moving dot with
/// `motion` on ([`motion_on`](super::motion_on)), the arrowhead without.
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
            groups.push(LegendGroup {
                kind: LegendGroupKind::Layers,
                title: "Layers",
                entries,
            });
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
            groups.push(LegendGroup {
                kind: LegendGroupKind::Kinds,
                title: "Kinds",
                entries,
            });
        }
    }
    groups.push(LegendGroup {
        kind: LegendGroupKind::Lines,
        title: "Lines",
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
    }
}
