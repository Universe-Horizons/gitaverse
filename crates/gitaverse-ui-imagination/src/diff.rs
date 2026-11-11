//! Comparing two versions of a drawing (the history's visual compare).
//!
//! [`diff_drawings`] is pure. Layers are matched by name first; layers left over on both sides
//! are paired in stacking order and count as renamed, and the rest were added or removed.
//! Within a matched pair of layers, strokes are matched by their canonical line
//! ([`format::stroke_line`]: the writer is deterministic, so an unchanged stroke has the same
//! line), as a multiset: a stroke drawn twice and removed once leaves one unchanged and one
//! removed. Strokes of an added layer are all added; those of a removed layer all removed.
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
use crate::model::{BrushKind, Drawing, Layer, Rgb8, Stroke};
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
    out.added.sort();
    out.removed.sort();
    out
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
