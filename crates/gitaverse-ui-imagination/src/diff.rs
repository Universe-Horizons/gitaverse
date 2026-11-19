//! Comparing two versions of a drawing (the history's visual compare).
//!
//! [`diff_notebooks`] matches the pages of two notebooks by id (so a renamed or moved page is
//! still the same page) and compares each pair with [`diff_drawings`]; a page only on one side
//! is compared with an empty copy of itself. [`diff_drawings`] is pure. Layers are matched by name first; layers left over on both sides
//! are paired in stacking order and count as renamed, and the rest were added or removed.
//! Within a matched pair of layers, strokes are matched by their canonical line
//! ([`format::stroke_line`]: the writer is deterministic, so an unchanged stroke has the same
//! line), as a multiset: a stroke drawn twice and removed once leaves one unchanged and one
//! removed. Strokes of an added layer are all added; those of a removed layer all removed.
//! Groups are matched by id. A change of the paired layers' stacking order, or of a group's
//! parent, is a layer change too, since it changes what the page looks like.
//!
//! [`render_compare`] draws the result: the newer version dimmed, strokes only in the older
//! one as red ghosts, and strokes only in the newer one at full strength with a green halo.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "pixel sizes of a canvas of at most 8192 per side"
)]

use std::collections::HashMap;

use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};

use crate::export::fit_scale;
use crate::format;
use crate::model::{BrushKind, Drawing, GroupId, Layer, Notebook, PageId, Rgb8, Stroke};
use crate::raster;

/// A stroke of one side of a diff: its layer and its index in that layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StrokeAt {
    /// The layer's index (in the drawing the stroke belongs to).
    pub layer: usize,
    /// The stroke's index in the layer.
    pub index: usize,
}

/// A change of the layer stack.
#[derive(Debug, Clone, PartialEq)]
pub enum LayerChange {
    /// Only in the newer version.
    Added {
        /// Its name.
        name: String,
    },
    /// Only in the older version.
    Removed {
        /// Its name.
        name: String,
    },
    /// Renamed.
    Renamed {
        /// The old name.
        from: String,
        /// The new name.
        to: String,
    },
    /// Its opacity changed.
    Opacity {
        /// The layer (its newer name).
        name: String,
        /// The old opacity.
        before: f32,
        /// The new opacity.
        after: f32,
    },
    /// Shown or hidden.
    Visibility {
        /// The layer (its newer name).
        name: String,
        /// Whether it is visible in the newer version.
        visible: bool,
    },
    /// Locked or unlocked.
    Locked {
        /// The layer (its newer name).
        name: String,
        /// Whether it is locked in the newer version.
        locked: bool,
    },
    /// Moved into, out of or between groups.
    Regrouped {
        /// The layer (its newer name).
        name: String,
        /// The older group's name (`None`: the top level).
        from: Option<String>,
        /// The newer group's name (`None`: the top level).
        to: Option<String>,
    },
    /// Layers in both versions are stacked in another order.
    Reordered,
    /// A group moved into, out of or between groups.
    GroupMoved {
        /// The group (its newer name).
        name: String,
        /// The older parent group's name (`None`: the top level).
        from: Option<String>,
        /// The newer parent group's name (`None`: the top level).
        to: Option<String>,
    },
    /// A group only in the newer version.
    GroupAdded {
        /// Its name.
        name: String,
    },
    /// A group only in the older version.
    GroupRemoved {
        /// Its name.
        name: String,
    },
    /// A group renamed.
    GroupRenamed {
        /// The old name.
        from: String,
        /// The new name.
        to: String,
    },
    /// A group's opacity changed.
    GroupOpacity {
        /// The group (its newer name).
        name: String,
        /// The old opacity.
        before: f32,
        /// The new opacity.
        after: f32,
    },
    /// A group shown or hidden.
    GroupVisibility {
        /// The group (its newer name).
        name: String,
        /// Whether it is visible in the newer version.
        visible: bool,
    },
}

impl LayerChange {
    /// A sentence for the change list ("Layer “Stars” added").
    pub fn describe(&self) -> String {
        match self {
            Self::Added { name } => format!("Layer “{name}” added"),
            Self::Removed { name } => format!("Layer “{name}” removed"),
            Self::Renamed { from, to } => format!("Layer “{from}” renamed to “{to}”"),
            Self::Opacity {
                name,
                before,
                after,
            } => format!(
                "Layer “{name}” opacity {:.0}% → {:.0}%",
                before * 100.0,
                after * 100.0
            ),
            Self::Visibility { name, visible } => format!(
                "Layer “{name}” {}",
                if *visible { "shown" } else { "hidden" }
            ),
            Self::Locked { name, locked } => format!(
                "Layer “{name}” {}",
                if *locked { "locked" } else { "unlocked" }
            ),
            Self::Regrouped { name, from, to } => match (from, to) {
                (None, Some(to)) => format!("Layer “{name}” moved into group “{to}”"),
                (Some(from), None) => format!("Layer “{name}” moved out of group “{from}”"),
                (Some(from), Some(to)) => {
                    format!("Layer “{name}” moved from group “{from}” to group “{to}”")
                }
                (None, None) => format!("Layer “{name}” regrouped"),
            },
            Self::Reordered => "Layers reordered".to_owned(),
            Self::GroupMoved { name, from, to } => match (from, to) {
                (None, Some(to)) => format!("Group “{name}” moved into group “{to}”"),
                (Some(from), None) => format!("Group “{name}” moved out of group “{from}”"),
                (Some(from), Some(to)) => {
                    format!("Group “{name}” moved from group “{from}” to group “{to}”")
                }
                (None, None) => format!("Group “{name}” moved"),
            },
            Self::GroupAdded { name } => format!("Group “{name}” added"),
            Self::GroupRemoved { name } => format!("Group “{name}” removed"),
            Self::GroupRenamed { from, to } => format!("Group “{from}” renamed to “{to}”"),
            Self::GroupOpacity {
                name,
                before,
                after,
            } => format!(
                "Group “{name}” opacity {:.0}% → {:.0}%",
                before * 100.0,
                after * 100.0
            ),
            Self::GroupVisibility { name, visible } => format!(
                "Group “{name}” {}",
                if *visible { "shown" } else { "hidden" }
            ),
        }
    }
}

/// What changed between an older and a newer version of a drawing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrawingDiff {
    /// Changes of the layer stack, in the newer version's order (removed layers last).
    pub layers: Vec<LayerChange>,
    /// Strokes only in the newer version (indexes into the newer drawing).
    pub added: Vec<StrokeAt>,
    /// Strokes only in the older version (indexes into the older drawing).
    pub removed: Vec<StrokeAt>,
    /// Strokes in both.
    pub unchanged: usize,
    /// The canvas size changed.
    pub resized: bool,
    /// The paper colour changed.
    pub background: bool,
}

impl DrawingDiff {
    /// Whether the two versions draw the same.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && !self.resized
            && !self.background
    }

    /// A one-line summary ("3 strokes added · 1 removed · 2 layer changes").
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return "No changes".to_owned();
        }
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!(
                "{} added",
                plural(self.added.len(), "stroke", "strokes")
            ));
        }
        if !self.removed.is_empty() {
            parts.push(format!(
                "{} removed",
                plural(self.removed.len(), "stroke", "strokes")
            ));
        }
        if !self.layers.is_empty() {
            parts.push(plural(self.layers.len(), "layer change", "layer changes"));
        }
        if self.resized {
            parts.push("canvas resized".to_owned());
        }
        if self.background {
            parts.push("paper colour changed".to_owned());
        }
        parts.join(" · ")
    }
}

/// Pairs the layers of `old` and `new`: by name, then the leftovers in stacking order.
/// Returns the pairs and the unpaired layers of each side.
fn pair_layers(old: &[Layer], new: &[Layer]) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let mut old_free: Vec<bool> = vec![true; old.len()];
    let mut pairs = Vec::new();
    let mut new_left = Vec::new();
    for (ni, nl) in new.iter().enumerate() {
        match (0..old.len()).find(|&oi| old_free[oi] && old[oi].name == nl.name) {
            Some(oi) => {
                old_free[oi] = false;
                pairs.push((oi, ni));
            }
            None => new_left.push(ni),
        }
    }
    let old_left: Vec<usize> = (0..old.len()).filter(|&oi| old_free[oi]).collect();
    // Leftovers on both sides, in order: renamed layers.
    let renamed = old_left.len().min(new_left.len());
    for k in 0..renamed {
        pairs.push((old_left[k], new_left[k]));
    }
    pairs.sort_by_key(|&(_, ni)| ni);
    (
        pairs,
        old_left[renamed..].to_vec(),
        new_left[renamed..].to_vec(),
    )
}

/// What changed from `old` to `new` (see the module docs).
pub fn diff_drawings(old: &Drawing, new: &Drawing) -> DrawingDiff {
    let (pairs, removed_layers, added_layers) = pair_layers(&old.layers, &new.layers);
    let mut out = DrawingDiff {
        resized: (old.width, old.height) != (new.width, new.height),
        background: old.background != new.background,
        ..DrawingDiff::default()
    };
    for &(oi, ni) in &pairs {
        let (ol, nl) = (&old.layers[oi], &new.layers[ni]);
        if ol.name != nl.name {
            out.layers.push(LayerChange::Renamed {
                from: ol.name.clone(),
                to: nl.name.clone(),
            });
        }
        if (ol.opacity - nl.opacity).abs() > f32::EPSILON {
            out.layers.push(LayerChange::Opacity {
                name: nl.name.clone(),
                before: ol.opacity,
                after: nl.opacity,
            });
        }
        if ol.visible != nl.visible {
            out.layers.push(LayerChange::Visibility {
                name: nl.name.clone(),
                visible: nl.visible,
            });
        }
        if ol.locked != nl.locked {
            out.layers.push(LayerChange::Locked {
                name: nl.name.clone(),
                locked: nl.locked,
            });
        }
        if ol.group != nl.group {
            out.layers.push(LayerChange::Regrouped {
                name: nl.name.clone(),
                from: group_name(old, ol.group),
                to: group_name(new, nl.group),
            });
        }
        // The multiset of the older layer's lines; each newer stroke takes one.
        let mut left: HashMap<String, Vec<usize>> = HashMap::new();
        for (si, s) in ol.strokes.iter().enumerate().rev() {
            left.entry(format::stroke_line(s)).or_default().push(si);
        }
        for (si, s) in nl.strokes.iter().enumerate() {
            match left.get_mut(&format::stroke_line(s)).and_then(Vec::pop) {
                Some(_) => out.unchanged += 1,
                None => out.added.push(StrokeAt {
                    layer: ni,
                    index: si,
                }),
            }
        }
        let mut gone: Vec<StrokeAt> = left
            .into_values()
            .flatten()
            .map(|index| StrokeAt { layer: oi, index })
            .collect();
        gone.sort();
        out.removed.extend(gone);
    }
    for &ni in &added_layers {
        out.layers.push(LayerChange::Added {
            name: new.layers[ni].name.clone(),
        });
        out.added
            .extend((0..new.layers[ni].strokes.len()).map(|index| StrokeAt { layer: ni, index }));
    }
    for &oi in &removed_layers {
        out.layers.push(LayerChange::Removed {
            name: old.layers[oi].name.clone(),
        });
        out.removed
            .extend((0..old.layers[oi].strokes.len()).map(|index| StrokeAt { layer: oi, index }));
    }
    // The paired layers are in the newer order; their older indexes must rise with it.
    if pairs.windows(2).any(|w| w[0].0 > w[1].0) {
        out.layers.push(LayerChange::Reordered);
    }
    diff_groups(old, new, &mut out.layers);
    out.added.sort();
    out.removed.sort();
    out
}

fn group_name(d: &Drawing, id: Option<GroupId>) -> Option<String> {
    id.map(|id| d.group(id).map_or_else(|| id.key(), |g| g.name.clone()))
}

/// The group changes from `old` to `new`, groups matched by id.
fn diff_groups(old: &Drawing, new: &Drawing, out: &mut Vec<LayerChange>) {
    for ng in &new.groups {
        let Some(og) = old.group(ng.id) else {
            out.push(LayerChange::GroupAdded {
                name: ng.name.clone(),
            });
            continue;
        };
        if og.name != ng.name {
            out.push(LayerChange::GroupRenamed {
                from: og.name.clone(),
                to: ng.name.clone(),
            });
        }
        if (og.opacity - ng.opacity).abs() > f32::EPSILON {
            out.push(LayerChange::GroupOpacity {
                name: ng.name.clone(),
                before: og.opacity,
                after: ng.opacity,
            });
        }
        if og.visible != ng.visible {
            out.push(LayerChange::GroupVisibility {
                name: ng.name.clone(),
                visible: ng.visible,
            });
        }
        if og.parent != ng.parent {
            out.push(LayerChange::GroupMoved {
                name: ng.name.clone(),
                from: group_name(old, og.parent),
                to: group_name(new, ng.parent),
            });
        }
    }
    for og in old.groups.iter().filter(|g| new.group(g.id).is_none()) {
        out.push(LayerChange::GroupRemoved {
            name: og.name.clone(),
        });
    }
}

/// One page of a [`NotebookDiff`].
#[derive(Debug, Clone, PartialEq)]
pub struct PageDiff {
    /// The page's id.
    pub id: PageId,
    /// Its name (the newer one; the older one for a removed page).
    pub name: String,
    /// Its index in the older notebook.
    pub old: Option<usize>,
    /// Its index in the newer notebook.
    pub new: Option<usize>,
    /// Its older name, when it was renamed.
    pub renamed_from: Option<String>,
    /// What changed on it (an added or removed page against an empty copy of itself).
    pub diff: DrawingDiff,
}

impl PageDiff {
    /// Only in the newer notebook.
    pub fn is_added(&self) -> bool {
        self.old.is_none()
    }

    /// Only in the older notebook.
    pub fn is_removed(&self) -> bool {
        self.new.is_none()
    }

    /// Added, removed, renamed or drawn on.
    pub fn is_changed(&self) -> bool {
        self.is_added() || self.is_removed() || self.renamed_from.is_some() || !self.diff.is_empty()
    }

    /// "Page 2 · Cover", numbered by its position in the newer notebook (the older one for a
    /// removed page), with " (added)", " (removed)" or " (renamed from “X”)".
    pub fn label(&self) -> String {
        let number = self.new.or(self.old).unwrap_or(0) + 1;
        let suffix = if self.is_added() {
            " (added)".to_owned()
        } else if self.is_removed() {
            " (removed)".to_owned()
        } else if let Some(from) = &self.renamed_from {
            format!(" (renamed from “{from}”)")
        } else {
            String::new()
        };
        format!("Page {number} · {}{suffix}", self.name)
    }
}

/// What changed between an older and a newer version of a notebook.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotebookDiff {
    /// Every page: the newer notebook's in its order, then the removed ones in the older order.
    pub pages: Vec<PageDiff>,
    /// The canvas size changed.
    pub resized: bool,
    /// The paper colour changed.
    pub background: bool,
    /// Pages in both versions are in another order.
    pub reordered: bool,
}

impl NotebookDiff {
    /// Whether the two versions are the same.
    pub fn is_empty(&self) -> bool {
        !self.resized
            && !self.background
            && !self.reordered
            && self.pages.iter().all(|p| !p.is_changed())
    }

    /// The changed pages, with their index in [`NotebookDiff::pages`].
    pub fn changed(&self) -> impl Iterator<Item = (usize, &PageDiff)> {
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_changed())
    }

    /// The index in [`NotebookDiff::pages`] of the first changed page.
    pub fn first_changed(&self) -> Option<usize> {
        self.changed().next().map(|(i, _)| i)
    }

    /// A one-line summary: a one-page drawing's is [`DrawingDiff::summary`]; otherwise
    /// "2 pages changed · 1 page added · 5 strokes added · pages reordered".
    pub fn summary(&self) -> String {
        // Both versions are one page with the same id: that page's summary.
        if let [p] = self.pages.as_slice()
            && p.old.is_some()
            && p.new.is_some()
        {
            return p.diff.summary();
        }
        if self.is_empty() {
            return "No changes".to_owned();
        }
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let count = |f: &dyn Fn(&PageDiff) -> bool| self.pages.iter().filter(|p| f(p)).count();
        let changed = count(&|p| p.is_changed() && !p.is_added() && !p.is_removed());
        let added = count(&PageDiff::is_added);
        let removed = count(&PageDiff::is_removed);
        let strokes_added: usize = self.pages.iter().map(|p| p.diff.added.len()).sum();
        let strokes_removed: usize = self.pages.iter().map(|p| p.diff.removed.len()).sum();
        let mut parts = Vec::new();
        if changed > 0 {
            parts.push(format!("{} changed", plural(changed, "page", "pages")));
        }
        if added > 0 {
            parts.push(format!("{} added", plural(added, "page", "pages")));
        }
        if removed > 0 {
            parts.push(format!("{} removed", plural(removed, "page", "pages")));
        }
        if strokes_added > 0 {
            parts.push(format!(
                "{} added",
                plural(strokes_added, "stroke", "strokes")
            ));
        }
        if strokes_removed > 0 {
            parts.push(format!(
                "{} removed",
                plural(strokes_removed, "stroke", "strokes")
            ));
        }
        if self.reordered {
            parts.push("pages reordered".to_owned());
        }
        if self.resized {
            parts.push("canvas resized".to_owned());
        }
        if self.background {
            parts.push("paper colour changed".to_owned());
        }
        parts.join(" · ")
    }
}

/// What changed from `old` to `new` (see the module docs).
pub fn diff_notebooks(old: &Notebook, new: &Notebook) -> NotebookDiff {
    let mut pages = Vec::with_capacity(new.pages.len());
    let mut matched_old = Vec::new();
    for (ni, np) in new.pages.iter().enumerate() {
        match old.index_of(np.id) {
            Some(oi) => {
                matched_old.push(oi);
                let op = &old.pages[oi];
                pages.push(PageDiff {
                    id: np.id,
                    name: np.name.clone(),
                    old: Some(oi),
                    new: Some(ni),
                    renamed_from: (op.name != np.name).then(|| op.name.clone()),
                    diff: diff_drawings(&op.drawing, &np.drawing),
                });
            }
            None => pages.push(PageDiff {
                id: np.id,
                name: np.name.clone(),
                old: None,
                new: Some(ni),
                renamed_from: None,
                diff: diff_drawings(&np.drawing.emptied(), &np.drawing),
            }),
        }
    }
    for (oi, op) in old.pages.iter().enumerate() {
        if new.index_of(op.id).is_none() {
            pages.push(PageDiff {
                id: op.id,
                name: op.name.clone(),
                old: Some(oi),
                new: None,
                renamed_from: None,
                diff: diff_drawings(&op.drawing, &op.drawing.emptied()),
            });
        }
    }
    let (o0, n0) = (old.pages.first(), new.pages.first());
    let both = o0.zip(n0);
    NotebookDiff {
        pages,
        resized: both.is_some_and(|(o, n)| {
            (o.drawing.width, o.drawing.height) != (n.drawing.width, n.drawing.height)
        }),
        background: both.is_some_and(|(o, n)| o.drawing.background != n.drawing.background),
        reordered: matched_old.windows(2).any(|w| w[0] > w[1]),
    }
}

/// The two drawings [`render_compare`] draws for `page` of [`diff_notebooks`]`(old, new)`: an
/// empty copy stands in for the side where the page does not exist.
pub fn page_pair(old: &Notebook, new: &Notebook, page: &PageDiff) -> Option<(Drawing, Drawing)> {
    let o = page.old.and_then(|i| old.pages.get(i)).map(|p| &p.drawing);
    let n = page.new.and_then(|i| new.pages.get(i)).map(|p| &p.drawing);
    match (o, n) {
        (Some(o), Some(n)) => Some((o.clone(), n.clone())),
        (Some(o), None) => Some((o.clone(), o.emptied())),
        (None, Some(n)) => Some((n.emptied(), n.clone())),
        (None, None) => None,
    }
}

/// The colour removed strokes are ghosted in.
pub const REMOVED: Rgb8 = Rgb8::new(0xe5, 0x53, 0x4b);
/// The colour of the halo around added strokes.
pub const ADDED: Rgb8 = Rgb8::new(0x3f, 0xb9, 0x50);

/// A stroke as an overlay mark: in `color` at `opacity`, an eraser drawn as ink so its path
/// shows, `grow` canvas pixels wider.
fn mark(s: &Stroke, color: Rgb8, opacity: f32, grow: f32) -> Stroke {
    let mut m = s.clone();
    m.color = color;
    m.opacity = opacity;
    // A plain mark: the brush's classic response, no tilt shading or flow.
    m.dynamics = None;
    if m.brush == BrushKind::Eraser || m.brush == BrushKind::Pencil {
        m.brush = BrushKind::Ink;
    }
    m.size += grow;
    m
}

/// The compare picture of `diff` (from [`diff_drawings`]`(old, new)`), `max_side` pixels on its
/// long side at most: `new` dimmed, removed strokes as red ghosts, added strokes at full
/// strength over a green halo.
pub fn render_compare(
    old: &Drawing,
    new: &Drawing,
    diff: &DrawingDiff,
    max_side: u32,
) -> Option<Pixmap> {
    let scale = fit_scale(new.width, new.height, max_side);
    let mut out = crate::export::render_flat(new, scale, true)?;
    // Dim what did not change.
    let bg = new.background;
    let mut veil = Pixmap::new(out.width(), out.height())?;
    veil.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 150));
    out.draw_pixmap(
        0,
        0,
        veil.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    drop(veil);
    let mut overlay = Pixmap::new(out.width(), out.height())?;
    let halo = 6.0 / scale.max(0.05);
    for at in &diff.removed {
        if let Some(s) = old
            .layers
            .get(at.layer)
            .and_then(|l| l.strokes.get(at.index))
        {
            raster::render_stroke_scaled(&mut overlay, &mark(s, REMOVED, 0.55, 0.0), scale);
        }
    }
    for at in &diff.added {
        if let Some(s) = new
            .layers
            .get(at.layer)
            .and_then(|l| l.strokes.get(at.index))
            && !s.is_fill()
        {
            // A soft brush's halo stays light, so the glow keeps its own colour.
            let strength = if s.brush == BrushKind::Airbrush {
                0.3
            } else {
                0.7
            };
            raster::render_stroke_scaled(&mut overlay, &mark(s, ADDED, strength, halo), scale);
        }
    }
    for at in &diff.added {
        let Some(layer) = new.layers.get(at.layer) else {
            continue;
        };
        if let Some(s) = layer.strokes.get(at.index) {
            let shown = if s.brush == BrushKind::Eraser && !s.is_fill() {
                mark(s, ADDED, 1.0, 0.0)
            } else {
                s.clone()
            };
            raster::render_stroke_scaled(&mut overlay, &shown, scale);
        }
    }
    out.draw_pixmap(
        0,
        0,
        overlay.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(out)
}

#[cfg(test)]
#[allow(clippy::float_cmp, clippy::assert_is_empty, reason = "test data")]
mod tests {
    use super::*;
    use crate::model::StrokePoint;

    fn line(y: f32, color: Rgb8) -> Stroke {
        let mut s = Stroke {
            brush: BrushKind::Ink,
            color,
            size: 8.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(10.0, y, 1.0),
                StrokePoint::new(90.0, y, 1.0),
            ],
            fill: None,
            dynamics: None,
        };
        s.quantize();
        s
    }

    fn base() -> Drawing {
        let mut d = Drawing::new(100, 100);
        d.layers[0].strokes = vec![line(10.0, Rgb8::BLACK), line(20.0, Rgb8::BLACK)];
        let mut top = Layer::new("Top");
        top.strokes = vec![line(50.0, Rgb8::WHITE)];
        d.layers.push(top);
        d
    }

    #[test]
    fn identical_drawings_have_no_changes() {
        let d = base();
        let diff = diff_drawings(&d, &d);
        assert!(diff.is_empty());
        assert_eq!(diff.unchanged, 3);
        assert_eq!(diff.summary(), "No changes");
    }

    #[test]
    fn strokes_are_matched_by_their_line_as_a_multiset() {
        let old = base();
        let mut new = base();
        // The second line removed, a new one added, and the first one drawn twice.
        new.layers[0].strokes = vec![
            line(10.0, Rgb8::BLACK),
            line(10.0, Rgb8::BLACK),
            line(30.0, Rgb8::new(255, 0, 0)),
        ];
        let diff = diff_drawings(&old, &new);
        assert_eq!(
            diff.added,
            [
                StrokeAt { layer: 0, index: 1 },
                StrokeAt { layer: 0, index: 2 }
            ]
        );
        assert_eq!(diff.removed, [StrokeAt { layer: 0, index: 1 }]);
        assert_eq!(diff.unchanged, 2);
        assert!(diff.layers.is_empty());
        assert_eq!(diff.summary(), "2 strokes added · 1 stroke removed");
        // Reversed, the roles swap.
        let back = diff_drawings(&new, &old);
        assert_eq!(back.added.len(), 1);
        assert_eq!(back.removed.len(), 2);
    }

    #[test]
    fn layer_changes_are_listed() {
        let old = base();
        let mut new = base();
        new.layers[1].name = "Highlights".to_owned();
        new.layers[1].opacity = 0.5;
        new.layers[0].visible = false;
        let mut extra = Layer::new("Notes");
        extra.strokes.push(line(70.0, Rgb8::BLACK));
        new.layers.push(extra);
        let diff = diff_drawings(&old, &new);
        assert_eq!(
            diff.layers,
            [
                LayerChange::Visibility {
                    name: "Layer 1".to_owned(),
                    visible: false
                },
                LayerChange::Renamed {
                    from: "Top".to_owned(),
                    to: "Highlights".to_owned()
                },
                LayerChange::Opacity {
                    name: "Highlights".to_owned(),
                    before: 1.0,
                    after: 0.5
                },
            ]
            .into_iter()
            .chain([LayerChange::Added {
                name: "Notes".to_owned()
            }])
            .collect::<Vec<_>>()
        );
        // The renamed layer's stroke is unchanged; the new layer's stroke is added.
        assert_eq!(diff.added, [StrokeAt { layer: 2, index: 0 }]);
        assert_eq!(diff.unchanged, 3);
        assert_eq!(
            diff.layers[1].describe(),
            "Layer “Top” renamed to “Highlights”"
        );
        // Removing a layer removes its strokes.
        let gone = diff_drawings(&new, &old);
        assert!(gone.layers.contains(&LayerChange::Removed {
            name: "Notes".to_owned()
        }));
        assert_eq!(gone.removed, [StrokeAt { layer: 2, index: 0 }]);
    }

    #[test]
    fn group_changes_are_listed_and_described() {
        use crate::model::Group;
        let mut old = base();
        old.groups.push(Group::new(GroupId(1), "Sky", None));
        old.groups.push(Group::new(GroupId(2), "Gone", None));
        old.layers[1].group = Some(GroupId(1));
        old.layers[0].group = Some(GroupId(2));
        let mut new = base();
        let mut sky = Group::new(GroupId(1), "Night sky", None);
        sky.opacity = 0.5;
        sky.visible = false;
        new.groups.push(sky);
        new.groups.push(Group::new(GroupId(3), "Ground", None));
        new.layers[0].group = Some(GroupId(3));
        new.layers[1].locked = true;
        let diff = diff_drawings(&old, &new);
        let said: Vec<String> = diff.layers.iter().map(LayerChange::describe).collect();
        assert_eq!(
            said,
            [
                "Layer “Layer 1” moved from group “Gone” to group “Ground”",
                "Layer “Top” locked",
                "Layer “Top” moved out of group “Sky”",
                "Group “Sky” renamed to “Night sky”",
                "Group “Night sky” opacity 100% → 50%",
                "Group “Night sky” hidden",
                "Group “Ground” added",
                "Group “Gone” removed",
            ]
        );
        assert_eq!(
            LayerChange::Regrouped {
                name: "Moon".into(),
                from: None,
                to: Some("Sky".into())
            }
            .describe(),
            "Layer “Moon” moved into group “Sky”"
        );
        assert_eq!(
            LayerChange::Locked {
                name: "Moon".into(),
                locked: false
            }
            .describe(),
            "Layer “Moon” unlocked"
        );
        // Strokes are unchanged by regrouping.
        assert!(diff.added.is_empty() && diff.removed.is_empty());
    }

    #[test]
    fn reordering_layers_and_moving_groups_are_changes() {
        use crate::model::Group;
        let old = base();
        let mut new = base();
        new.layers.swap(0, 1);
        let diff = diff_drawings(&old, &new);
        assert_eq!(diff.layers, [LayerChange::Reordered]);
        assert!(!diff.is_empty());
        assert_eq!(diff.summary(), "1 layer change");
        assert_eq!(diff.layers[0].describe(), "Layers reordered");
        // Adding a layer below does not reorder the others.
        let mut added = base();
        added.layers.insert(0, Layer::new("Under"));
        assert_eq!(
            diff_drawings(&old, &added).layers,
            [LayerChange::Added {
                name: "Under".to_owned()
            }]
        );
        // A group nested into another (its parent only changes).
        let mut grouped = base();
        grouped.groups.push(Group::new(GroupId(1), "Outer", None));
        grouped.groups.push(Group::new(GroupId(2), "Inner", None));
        grouped.layers[0].group = Some(GroupId(2));
        grouped.layers[1].group = Some(GroupId(1));
        let mut nested = grouped.clone();
        nested.groups[1].parent = Some(GroupId(1));
        let diff = diff_drawings(&grouped, &nested);
        let said: Vec<String> = diff.layers.iter().map(LayerChange::describe).collect();
        assert_eq!(said, ["Group “Inner” moved into group “Outer”"]);
        // A page whose only change is a reorder is a changed page of the notebook.
        let nd = diff_notebooks(
            &notebook(&[(1, "Cover", base()), (2, "Two", old)]),
            &notebook(&[(1, "Cover", base()), (2, "Two", new)]),
        );
        let changed: Vec<usize> = nd.changed().map(|(i, _)| i).collect();
        assert_eq!(changed, [1]);
    }

    fn notebook(pages: &[(u32, &str, Drawing)]) -> Notebook {
        Notebook {
            pages: pages
                .iter()
                .map(|(id, name, d)| crate::model::Page {
                    id: PageId(*id),
                    name: (*name).to_owned(),
                    drawing: d.clone(),
                })
                .collect(),
        }
    }

    #[test]
    fn one_page_notebooks_summarize_like_drawings() {
        let old = base();
        let mut new = base();
        new.layers[0].strokes.push(line(30.0, Rgb8::BLACK));
        let nd = diff_notebooks(
            &notebook(&[(1, "Page 1", old.clone())]),
            &notebook(&[(1, "Page 1", new.clone())]),
        );
        assert_eq!(nd.summary(), diff_drawings(&old, &new).summary());
        assert_eq!(nd.summary(), "1 stroke added");
        assert_eq!(nd.first_changed(), Some(0));
        assert!(!nd.is_empty());
        let same = diff_notebooks(
            &notebook(&[(1, "Page 1", old.clone())]),
            &notebook(&[(1, "Page 1", old)]),
        );
        assert!(same.is_empty());
        assert_eq!(same.summary(), "No changes");
        assert_eq!(same.first_changed(), None);
    }

    #[test]
    fn pages_are_matched_by_id_across_renames_and_reorders() {
        let a = base();
        let mut b = base();
        b.layers[0].strokes.clear();
        let mut b2 = b.clone();
        b2.layers[0].strokes.push(line(60.0, Rgb8::BLACK));
        let old = notebook(&[
            (1, "Cover", a.clone()),
            (2, "Sketch", b),
            (3, "Old", base()),
        ]);
        // p2 renamed and drawn on, moved first; p3 removed; p4 added.
        let new = notebook(&[(2, "Moon", b2), (1, "Cover", a), (4, "New", base())]);
        let nd = diff_notebooks(&old, &new);
        let ids: Vec<u32> = nd.pages.iter().map(|p| p.id.0).collect();
        assert_eq!(ids, [2, 1, 4, 3], "newer order, then removed pages");
        assert!(nd.reordered);
        assert!(!nd.resized && !nd.background);
        let p2 = &nd.pages[0];
        assert_eq!((p2.old, p2.new), (Some(1), Some(0)));
        assert_eq!(p2.renamed_from.as_deref(), Some("Sketch"));
        assert_eq!(p2.diff.added.len(), 1);
        assert_eq!(p2.label(), "Page 1 · Moon (renamed from “Sketch”)");
        assert!(!nd.pages[1].is_changed(), "the cover only moved");
        let added = &nd.pages[2];
        assert!(added.is_added() && added.is_changed());
        assert_eq!(
            added.diff.added.len(),
            3,
            "every stroke of an added page is added"
        );
        assert_eq!(added.label(), "Page 3 · New (added)");
        let removed = &nd.pages[3];
        assert!(removed.is_removed());
        assert_eq!(removed.diff.removed.len(), 3);
        assert_eq!(removed.label(), "Page 3 · Old (removed)");
        let changed: Vec<usize> = nd.changed().map(|(i, _)| i).collect();
        assert_eq!(changed, [0, 2, 3]);
        assert_eq!(
            nd.summary(),
            "1 page changed · 1 page added · 1 page removed · 4 strokes added · 3 strokes removed · pages reordered"
        );
        // The compare pairs: an empty copy stands in for the missing side.
        let (o, n) = page_pair(&old, &new, added).unwrap();
        assert_eq!(o.stroke_count(), 0);
        assert_eq!(o.layers.len(), n.layers.len());
        assert_eq!(n, new.pages[2].drawing);
        let (o, n) = page_pair(&old, &new, removed).unwrap();
        assert_eq!(o, old.pages[2].drawing);
        assert_eq!(n.stroke_count(), 0);
        let (o, n) = page_pair(&old, &new, p2).unwrap();
        assert_eq!(
            (o, n),
            (old.pages[1].drawing.clone(), new.pages[0].drawing.clone())
        );
    }

    #[test]
    fn the_compare_picture_marks_added_and_removed_strokes() {
        let mut old = base();
        old.background = Rgb8::WHITE;
        let mut new = old.clone();
        new.layers[0].strokes.remove(1); // y = 20 removed
        new.layers[0].strokes.push(line(80.0, Rgb8::BLACK)); // y = 80 added
        let diff = diff_drawings(&old, &new);
        let p = render_compare(&old, &new, &diff, 100).unwrap();
        let at = |x, y| raster::pixel_rgba(&p, x, y).unwrap();
        // Added: drawn at full strength (black).
        assert!(at(50, 80)[0] < 40, "{:?}", at(50, 80));
        // Its halo is green just outside the line.
        let halo = at(50, 85);
        assert!(halo[1] > halo[0], "{halo:?}");
        // Removed: a red ghost.
        let ghost = at(50, 20);
        assert!(ghost[0] > ghost[1] + 40, "{ghost:?}");
        // Unchanged: dimmed toward the paper.
        let dim = at(50, 10);
        assert!(dim[0] > 60 && dim[0] < 200, "{dim:?}");
    }
}
