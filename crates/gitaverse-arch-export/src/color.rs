//! The colours of the exported diagrams: one table per tone, one table of status colours, and
//! the `classDef` lines built from them.
//!
//! These two tables are the only place of the crate that spells a colour (ui-spec.md §15.1 and
//! §15.11). The palette is the proposal of decision J15; a change of it is one edit here and a
//! new recording of the golden files (`GOLDEN_RECORD=1`).

use gitaverse_arch_model::Tone;

use crate::DocColor;

/// The fill, border and text of a node of each tone: the fill is the kind's dark-theme colour,
/// the border its light-theme colour, the text the app's dark ink (white on the pipeline's deep
/// blue, where the dark ink would have only 3.6:1).
pub(crate) const fn doc_color(tone: Tone) -> DocColor {
    let (fill, stroke, ink) = match tone {
        Tone::Actor => ("#FFAE93", "#C2736E", "#0D0F13"),
        Tone::Frontend => ("#E679B4", "#B43278", "#0D0F13"),
        Tone::Service => ("#56B4E9", "#0072B2", "#0D0F13"),
        Tone::Worker => ("#CB5A01", "#8B3111", "#0D0F13"),
        Tone::Queue => ("#A959D4", "#721D99", "#0D0F13"),
        Tone::Cache => ("#C6A002", "#757313", "#0D0F13"),
        Tone::Database => ("#019A78", "#015F4D", "#0D0F13"),
        Tone::Storage => ("#48EDFF", "#049A99", "#0D0F13"),
        Tone::External => ("#E6E84F", "#4C9D00", "#0D0F13"),
        Tone::Pipeline => ("#00729E", "#0030DE", "#FFFFFF"),
        Tone::Neutral => ("#D7DBE3", "#566070", "#0D0F13"),
    };
    DocColor { fill, stroke, ink }
}

/// The colours of the "What changed" section (ui-spec.md §15.11), read by the status classes
/// and by the `linkStyle` lines.
pub(crate) struct StatusColors {
    /// The border and link of a new part.
    pub(crate) new: &'static str,
    /// The border and link of a changed part.
    pub(crate) changed: &'static str,
    /// The border and link of a removed part.
    pub(crate) removed: &'static str,
    /// The pale fill of a removed part.
    pub(crate) removed_fill: &'static str,
}

/// The four status colours, the only colours of the crate outside [`doc_color`]'s table.
pub(crate) const STATUS: StatusColors = StatusColors {
    new: "#167A55",
    changed: "#9A6200",
    removed: "#C13636",
    removed_fill: "#ECEEF2",
};

/// How a node wears its tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Style {
    /// Exact: the kind's colours.
    Plain,
    /// Inferred: the kind's colours with a dashed border.
    Approx,
    /// New since the baseline: a thick border in the new colour.
    New,
    /// Changed since the baseline: a thick border in the changed colour.
    Changed,
    /// Removed since the baseline: pale, dotted, grey text (the tone is not shown).
    Removed,
}

/// The class name of a node of `tone` in `style`.
pub(crate) fn class_name(tone: Tone, style: Style) -> String {
    let base = format!("k_{}", tone.name());
    match style {
        Style::Plain => base,
        Style::Approx => format!("{base}_approx"),
        Style::New => format!("{base}_new"),
        Style::Changed => format!("{base}_changed"),
        Style::Removed => "removed".to_owned(),
    }
}

/// The `classDef` line of the class of `tone` in `style`, without indentation.
pub(crate) fn class_def(tone: Tone, style: Style) -> String {
    let c = doc_color(tone);
    let name = class_name(tone, style);
    match style {
        Style::Plain => format!(
            "classDef {name} fill:{},stroke:{},stroke-width:1.5px,color:{};",
            c.fill, c.stroke, c.ink
        ),
        Style::Approx => format!(
            "classDef {name} fill:{},stroke:{},stroke-width:1.5px,color:{},stroke-dasharray:4 3;",
            c.fill, c.stroke, c.ink
        ),
        Style::New => format!(
            "classDef {name} fill:{},stroke:{},stroke-width:3px,color:{};",
            c.fill, STATUS.new, c.ink
        ),
        Style::Changed => format!(
            "classDef {name} fill:{},stroke:{},stroke-width:3px,color:{};",
            c.fill, STATUS.changed, c.ink
        ),
        Style::Removed => format!(
            "classDef {name} fill:{},stroke:{},stroke-width:2px,stroke-dasharray:2 3,color:{};",
            STATUS.removed_fill,
            STATUS.removed,
            doc_color(Tone::Neutral).stroke
        ),
    }
}

/// The `linkStyle` attributes of a new, removed and changed link.
pub(crate) fn link_style(style: Style) -> Option<String> {
    match style {
        Style::New => Some(format!("stroke:{},stroke-width:2.5px;", STATUS.new)),
        Style::Removed => Some(format!(
            "stroke:{},stroke-width:1.5px,stroke-dasharray:2 3;",
            STATUS.removed
        )),
        Style::Changed => Some(format!("stroke:{},stroke-width:2.5px;", STATUS.changed)),
        Style::Plain | Style::Approx => None,
    }
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod tests;
