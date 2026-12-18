//! What a diagram lights up, and how that change fades (ui-spec.md sections 15.6 and 15.7).
//!
//! One rule: a part that is pointed at, focused or selected lights its neighbourhood. Which of
//! those shows is decided in one place ([`highlight`]), first to last: what the pointer is on,
//! a legend entry, the status filter, the keyboard's part while the canvas has the focus, the
//! selection. What is lit is drawn at full strength; the rest steps back.
//!
//! A change of highlight fades over [`HIGHLIGHT_MS`] from what was on screen. The fade is a
//! value of the view model ([`ArchFade`], kept in [`ArchView::fade`]) and [`highlight_frame`]
//! gives every part's and link's opacity for a moment, so that a view paints it on elements
//! whose ids never change: no card is ever wrapped in a toolkit animation (section 15.12).
//! Hover, focus and selection never lay anything out again: they only read the layout.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::graph::Point;

use super::layout::{ArchLayout, LABEL_H, Rect, label_scale};
use super::motion::{FLOW_MAX_LINKS, HIGHLIGHT_MS, ease_out_cubic, unit};
use super::routes::point_at;
use super::{ArchView, Confidence, ElementId, LegendKey, Status};

/// The opacity of a part that steps back.
pub const NODE_STEPPED: f32 = 0.30;
/// The opacity of a link that steps back.
pub const EDGE_STEPPED: f32 = 0.14;
/// The opacity at which a link rests in a busy picture (more than
/// [`FLOW_MAX_LINKS`](super::FLOW_MAX_LINKS) links), so that the cards lead; a part's own
/// links come up to full strength when it is pointed at, focused or selected (the owner's
/// decision D7 of 2026-12-17).
pub const EDGE_QUIET: f32 = 0.5;
/// The width of a link at rest.
pub const EDGE_WIDTH: f32 = 1.5;
/// The width of a lit link.
pub const EDGE_LIT_WIDTH: f32 = 2.2;
/// The smallest zoom at which a card is complete.
pub const LOD_FULL: f64 = 0.56;
/// The smallest zoom at which a card shows its name.
pub const LOD_NAMES: f64 = 0.40;
/// The smallest a card's name is drawn, at every zoom and level of detail: the floor link
/// labels and lane headings have ([`LABEL_MIN_FONT`](super::LABEL_MIN_FONT)), so that Fit gives
/// a readable overview (the owner's decision D7 of 2026-12-17).
pub const NAME_MIN_FONT: f64 = 9.0;

/// What decides the highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HighlightSource {
    /// Nothing is highlighted: everything is drawn at rest.
    #[default]
    None,
    /// What the pointer is on: a part (also through its outline row), or a relation (through a
    /// relation row of Details).
    Hover,
    /// A legend entry under the pointer or focused.
    Legend,
    /// The status filter (a pressed status chip or legend entry): the parts of that status and
    /// the selected part.
    Filter,
    /// The keyboard's part, while the canvas has the focus.
    Cursor,
    /// The selection: a part or a relation.
    Selection,
}

/// What is lit, by the layout's indexes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Highlight {
    /// What decided it.
    pub source: HighlightSource,
    /// The lit parts.
    pub lit_nodes: BTreeSet<usize>,
    /// The lit links.
    pub lit_edges: BTreeSet<usize>,
    /// The part whose neighbourhood is lit (a part under the pointer, the keyboard's part, a
    /// selected part): its links' labels stand where [`LabelPlaces::of_part`] puts them. `None`
    /// for a relation, a legend entry and the status filter.
    ///
    /// [`LabelPlaces::of_part`]: super::LabelPlaces::of_part
    pub centre: Option<usize>,
}

/// How strongly a part or a link is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Strength {
    /// Lit: full strength; a link is [`EDGE_LIT_WIDTH`] wide in `text` and shows its label.
    Lit,
    /// At rest: nothing is highlighted, or a link between two parts a legend entry or the
    /// status filter lights.
    Normal,
    /// Stepped back: [`NODE_STEPPED`] or [`EDGE_STEPPED`].
    Stepped,
}

/// How much of a card a zoom shows (ui-spec.md section 15.6, "Level of detail").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lod {
    /// The whole card ([`LOD_FULL`] and above).
    Full,
    /// The chip, the name (larger) and the badge (from [`LOD_NAMES`]).
    Names,
    /// The chip and the badge's icon (below [`LOD_NAMES`]).
    Marks,
}

/// The opacities of every part and link at the moment the highlight last changed: where its fade
/// starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchFade {
    /// When the highlight changed (the store's clock).
    pub started_ms: i64,
    /// Each part's opacity on screen then, by the layout's indexes.
    pub nodes: Vec<f32>,
    /// Each link's opacity on screen then.
    pub edges: Vec<f32>,
}

/// Every part's and link's opacity for a moment of a highlight's fade.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightFrame {
    /// Each part's opacity, by the layout's indexes.
    pub nodes: Vec<f32>,
    /// Each link's opacity.
    pub edges: Vec<f32>,
    /// The frame is the end state: no further frame is needed.
    pub done: bool,
}

/// What `view` lights in `layout`, by the order of ui-spec.md section 15.6: what the pointer is
/// on (`hover`), a legend entry (`legend_hover`), the status filter (with a comparison), the
/// keyboard's part (`cursor`) while the canvas has the focus, the selection. A source that
/// lights nothing drawn gives way to the next.
///
/// A part lights itself, the parts one link away in either direction and the links between
/// them and it; a relation lights its link and its two ends; a legend entry lights the parts it
/// stands for and no link; the status filter lights the parts of its status and the selected
/// part, and no link. So a pressed status chip shows while a part is selected or the keyboard is
/// on the canvas, and only what is pointed at shows instead, for as long as it is.
pub fn highlight(view: &ArchView, layout: &ArchLayout) -> Highlight {
    let element = |id: Option<&ElementId>, source| id.and_then(|id| of_element(layout, id, source));
    element(view.hover.as_ref(), HighlightSource::Hover)
        .or_else(|| view.legend_hover.and_then(|key| of_legend(layout, key)))
        .or_else(|| of_filter(view, layout))
        .or_else(|| {
            element(
                view.cursor.as_ref().filter(|_| view.canvas_focus),
                HighlightSource::Cursor,
            )
        })
        .or_else(|| element(view.selection.as_ref(), HighlightSource::Selection))
        .unwrap_or_default()
}

/// The highlight of the element `id`: a drawn part's neighbourhood, or a drawn relation's link
/// and its two ends.
fn of_element(layout: &ArchLayout, id: &ElementId, source: HighlightSource) -> Option<Highlight> {
    if let Some(i) = layout.node_of(id) {
        let mut lit_nodes: BTreeSet<usize> = layout
            .neighbours
            .get(i)
            .map(|n| n.iter().copied().collect())
            .unwrap_or_default();
        lit_nodes.insert(i);
        let lit_edges = layout
            .edges_of
            .get(i)
            .map(|e| e.iter().copied().collect())
            .unwrap_or_default();
        return Some(Highlight {
            source,
            lit_nodes,
            lit_edges,
            centre: Some(i),
        });
    }
    let k = layout.edge_of(id)?;
    let e = layout.edges.get(k)?;
    Some(Highlight {
        source,
        lit_nodes: [e.from, e.to].into_iter().collect(),
        lit_edges: [k].into_iter().collect(),
        centre: None,
    })
}

/// The highlight of a legend entry: the drawn parts it stands for, and no link. `None` when it
/// stands for no drawn part.
fn of_legend(layout: &ArchLayout, key: LegendKey) -> Option<Highlight> {
    let lit_nodes: BTreeSet<usize> = layout
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| match key {
            LegendKey::Tone(tone) => n.tone == tone,
            LegendKey::Status(status) => n.status == Some(status),
            LegendKey::Inferred => n.confidence != Confidence::Exact,
            LegendKey::Age => n.age.is_some(),
        })
        .map(|(i, _)| i)
        .collect();
    (!lit_nodes.is_empty()).then(|| Highlight {
        source: HighlightSource::Legend,
        lit_nodes,
        lit_edges: BTreeSet::new(),
        centre: None,
    })
}

/// The highlight of the status filter: the drawn parts of its status and the selected part, and
/// no link. `None` for [`StatusFilter::All`](super::StatusFilter::All), without a comparison, and
/// when it would light nothing drawn.
fn of_filter(view: &ArchView, layout: &ArchLayout) -> Option<Highlight> {
    let status = view.status_filter.status()?;
    view.diff.as_ref()?;
    let selected = view.selection.as_ref().and_then(|id| layout.node_of(id));
    let lit_nodes: BTreeSet<usize> = layout
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, n)| n.status == Some(status) || Some(*i) == selected)
        .map(|(i, _)| i)
        .collect();
    (!lit_nodes.is_empty()).then(|| Highlight {
        source: HighlightSource::Filter,
        lit_nodes,
        lit_edges: BTreeSet::new(),
        centre: None,
    })
}

/// How strongly the part `i` is drawn: everything is [`Strength::Normal`] without a highlight;
/// with one, what is lit is [`Strength::Lit`] and the rest [`Strength::Stepped`].
pub fn node_strength(hl: &Highlight, i: usize) -> Strength {
    if hl.source == HighlightSource::None {
        Strength::Normal
    } else if hl.lit_nodes.contains(&i) {
        Strength::Lit
    } else {
        Strength::Stepped
    }
}

/// How strongly the link `i` of `layout` is drawn: as [`node_strength`], except that under a
/// legend entry or the status filter a link between two lit parts stays [`Strength::Normal`].
pub fn edge_strength(hl: &Highlight, layout: &ArchLayout, i: usize) -> Strength {
    if hl.source == HighlightSource::None {
        return Strength::Normal;
    }
    if hl.lit_edges.contains(&i) {
        return Strength::Lit;
    }
    let between_lit = layout
        .edges
        .get(i)
        .is_some_and(|e| hl.lit_nodes.contains(&e.from) && hl.lit_nodes.contains(&e.to));
    let by_parts = matches!(hl.source, HighlightSource::Legend | HighlightSource::Filter);
    if by_parts && between_lit {
        Strength::Normal
    } else {
        Strength::Stepped
    }
}

/// Whether the link `i` shows its label: every link with **Labels** on, else only a lit one.
pub fn label_shown(view: &ArchView, hl: &Highlight, i: usize) -> bool {
    view.labels_always || hl.lit_edges.contains(&i)
}

/// The fraction of the link `k`'s route where its label stands: with **Labels** on, where all
/// the links placed together put it ([`LabelPlaces::all`]); else, with a part at the centre of
/// the highlight, where that part's links placed alone put it ([`LabelPlaces::of_part`]); else
/// [`LabelPlaces::all`] again. 0.5 for a link the layout did not place.
///
/// [`LabelPlaces::all`]: super::LabelPlaces::all
/// [`LabelPlaces::of_part`]: super::LabelPlaces::of_part
pub fn label_frac(view: &ArchView, layout: &ArchLayout, hl: &Highlight, k: usize) -> f64 {
    let all = || layout.labels.all.get(k).copied().unwrap_or(0.5);
    if view.labels_always {
        return all();
    }
    hl.centre
        .and_then(|c| {
            let at = layout.edges_of.get(c)?.iter().position(|e| *e == k)?;
            layout.labels.of_part.get(c)?.get(at).copied()
        })
        .unwrap_or_else(all)
}

/// The point where the link `k`'s label stands: [`point_at`] of its route at [`label_frac`].
pub fn label_point(view: &ArchView, layout: &ArchLayout, hl: &Highlight, k: usize) -> Point {
    layout.edges.get(k).map_or(Point { x: 0.0, y: 0.0 }, |e| {
        point_at(&e.route, label_frac(view, layout, hl, k))
    })
}

/// Whether the link `k` of `layout` draws its label: it has one, and [`label_shown`] says so.
pub fn draws_label(view: &ArchView, layout: &ArchLayout, hl: &Highlight, k: usize) -> bool {
    layout.edges.get(k).is_some_and(|e| !e.label.is_empty()) && label_shown(view, hl, k)
}

/// A link's round status mark (ui-spec.md section 5.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinkMark {
    /// The link: an index of the layout's links (of a frame's links for
    /// [`frame_link_marks`](super::frame_link_marks)).
    pub edge: usize,
    /// Where it stands, on its link's route.
    pub at: Point,
    /// The link's status: new, changed or removed.
    pub status: Status,
}

/// The status marks of `layout` for the highlight `hl`: one for every new, changed or removed
/// link whose label does not show (a shown label carries the status itself), at
/// [`LabelPlaces::all`] of its own route, where the layout kept the marks apart.
///
/// [`LabelPlaces::all`]: super::LabelPlaces::all
pub fn link_marks(view: &ArchView, layout: &ArchLayout, hl: &Highlight) -> Vec<LinkMark> {
    layout
        .edges
        .iter()
        .enumerate()
        .filter(|(k, _)| !draws_label(view, layout, hl, *k))
        .filter_map(|(k, e)| {
            let status = e.status.filter(|s| *s != Status::Unchanged)?;
            let f = layout.labels.all.get(k).copied().unwrap_or(0.5);
            Some(LinkMark {
                edge: k,
                at: point_at(&e.route, f),
                status,
            })
        })
        .collect()
}

/// The boxes of the labels `layout` draws for `hl` at the zoom `zoom`, in the picture's own
/// units (pixels at 100 %): [`label_w`](super::ArchEdge::label_w) by [`LABEL_H`], both times
/// [`label_scale`], centred on [`label_point`]. The dots leave them free.
pub fn shown_label_boxes(
    view: &ArchView,
    layout: &ArchLayout,
    hl: &Highlight,
    zoom: f64,
) -> Vec<Rect> {
    let s = label_scale(zoom);
    layout
        .edges
        .iter()
        .enumerate()
        .filter(|(k, _)| draws_label(view, layout, hl, *k))
        .map(|(k, e)| {
            let p = label_point(view, layout, hl, k);
            let (w, h) = (e.label_w * s, LABEL_H * s);
            Rect {
                x: p.x - w / 2.0,
                y: p.y - h / 2.0,
                w,
                h,
            }
        })
        .collect()
}

/// How much of a card the zoom `zoom` shows: [`Lod::Full`] from [`LOD_FULL`], [`Lod::Names`]
/// from [`LOD_NAMES`], [`Lod::Marks`] below.
pub fn level_of_detail(zoom: f64) -> Lod {
    // Zoom steps land on hundredths: a hair of tolerance keeps 0.56 complete.
    const EPS: f64 = 1e-9;
    if zoom + EPS >= LOD_FULL {
        Lod::Full
    } else if zoom + EPS >= LOD_NAMES {
        Lod::Names
    } else {
        Lod::Marks
    }
}

/// The opacity a part settles at.
fn node_target(hl: &Highlight, i: usize) -> f32 {
    if node_strength(hl, i) == Strength::Stepped {
        NODE_STEPPED
    } else {
        1.0
    }
}

/// The opacity a link settles at: a lit link at full strength, one that steps back at
/// [`EDGE_STEPPED`], and one at rest at full strength, or at [`EDGE_QUIET`] in a layout of more
/// than [`FLOW_MAX_LINKS`] links.
fn edge_target(hl: &Highlight, layout: &ArchLayout, i: usize) -> f32 {
    match edge_strength(hl, layout, i) {
        Strength::Stepped => EDGE_STEPPED,
        Strength::Normal if layout.edges.len() > FLOW_MAX_LINKS => EDGE_QUIET,
        Strength::Lit | Strength::Normal => 1.0,
    }
}

/// Every part's and link's opacity at `now_ms` for the highlight `hl` of `view` on `layout`.
///
/// Each settles at its target: 1.0 (lit or at rest), [`NODE_STEPPED`] or [`EDGE_STEPPED`], and
/// a link at rest in a busy layout [`EDGE_QUIET`].
/// Without a fade, with `motion` off, or once [`HIGHLIGHT_MS`] have passed since the fade
/// started, the frame is the targets and `done`. Otherwise each value goes from the fade's value
/// at its index (the target where the fade holds none) to the target with [`ease_out_cubic`].
pub fn highlight_frame(
    view: &ArchView,
    layout: &ArchLayout,
    hl: &Highlight,
    motion: bool,
    now_ms: i64,
) -> HighlightFrame {
    let nodes = (0..layout.nodes.len()).map(|i| node_target(hl, i));
    let edges = (0..layout.edges.len()).map(|i| edge_target(hl, layout, i));
    let fade = view.fade.as_deref().filter(|_| motion);
    let Some(fade) = fade else {
        return HighlightFrame {
            nodes: nodes.collect(),
            edges: edges.collect(),
            done: true,
        };
    };
    let t = unit(now_ms.saturating_sub(fade.started_ms), HIGHLIGHT_MS);
    if t >= 1.0 {
        return HighlightFrame {
            nodes: nodes.collect(),
            edges: edges.collect(),
            done: true,
        };
    }
    let e = ease_out_cubic(t);
    let blend = |from: Option<&f32>, to: f32| {
        let from = from.copied().unwrap_or(to);
        from + (to - from) * e
    };
    HighlightFrame {
        nodes: nodes
            .enumerate()
            .map(|(i, to)| blend(fade.nodes.get(i), to))
            .collect(),
        edges: edges
            .enumerate()
            .map(|(i, to)| blend(fade.edges.get(i), to))
            .collect(),
        done: false,
    }
}

/// Applies `edit` to `view` as a touch of the diagram (ui-spec.md sections 15.6 to 15.8):
/// returns whether `edit` changed something, and when it did, notes `now_ms` as the last touch
/// (the dots run again) and, with motion on and a layout, starts a fade when the highlight
/// changed, from the opacities on screen at `now_ms`. So a second change in mid-fade starts
/// where the first had got to. With motion off there is no fade.
pub(crate) fn touch(
    view: &mut ArchView,
    reduce_motion: bool,
    now_ms: i64,
    edit: impl FnOnce(&mut ArchView) -> bool,
) -> bool {
    let layout = view.layout.clone();
    let before = layout
        .as_deref()
        .filter(|_| view.motion && !reduce_motion)
        .map(|l| {
            let hl = highlight(view, l);
            let frame = highlight_frame(view, l, &hl, true, now_ms);
            (hl, frame)
        });
    if !edit(view) {
        return false;
    }
    view.flow_since_ms = now_ms;
    if !view.motion || reduce_motion {
        view.fade = None;
        return true;
    }
    if let (Some((hl, frame)), Some(l)) = (before, layout.as_deref())
        && highlight(view, l) != hl
    {
        view.fade = Some(Arc::new(ArchFade {
            started_ms: now_ms,
            nodes: frame.nodes,
            edges: frame.edges,
        }));
    }
    true
}

/// Whether `id` is drawn in `layout`, as a part or as a relation's link.
pub(crate) fn is_drawn(layout: Option<&ArchLayout>, id: &ElementId) -> bool {
    layout.is_some_and(|l| l.node_of(id).is_some() || l.edge_of(id).is_some())
}

/// Whether `id` is a part drawn in `layout`.
pub(crate) fn is_drawn_part(layout: Option<&ArchLayout>, id: &ElementId) -> bool {
    layout.is_some_and(|l| l.node_of(id).is_some())
}

#[cfg(test)]
#[path = "highlight_tests.rs"]
mod tests;
