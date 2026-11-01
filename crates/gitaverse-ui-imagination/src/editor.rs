//! The canvas editor's state: the drawing, tools, brush settings, colour, layers, undo
//! history, view transform, layer cache and the stroke being drawn. No GPUI: the view feeds it
//! canvas-space pointer samples and renders what it holds.

use std::time::Instant;

use crate::cache::LayerCache;
use crate::color::{Hsv, RecentColors};
use crate::history::{Edit, History, Touched};
use crate::keys;
use crate::model::{
    BrushKind, Drawing, Layer, MAX_BRUSH_SIZE, MIN_BRUSH_SIZE, Rgb8, Stroke, StrokePoint,
};
use crate::pressure::PenSample;
use crate::raster::{self, BRUSH_DEFAULTS, Walker};
use crate::smoothing::PointFilter;
use crate::transform::ViewTransform;

/// The tool in the hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// A brush (including the eraser).
    Brush(BrushKind),
    /// Picks a colour from the canvas.
    Eyedropper,
}

/// The size and opacity of one brush (each brush remembers its own).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushSettings {
    /// Diameter at full pressure, canvas pixels.
    pub size: f32,
    /// Opacity, 0..=1.
    pub opacity: f32,
}

/// Points closer than this to the previous one (canvas pixels) are not stored.
const MIN_POINT_DISTANCE: f32 = 0.4;

/// The stroke being drawn.
#[derive(Debug, Clone)]
struct LiveStroke {
    stroke: Stroke,
    mirror: Option<(Stroke, Walker)>,
    walker: Walker,
    drawn: usize,
    filter: PointFilter,
    last: Instant,
}

/// Why a stroke could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeRefused {
    /// The active layer is hidden.
    LayerHidden,
    /// The eyedropper is the tool.
    NotABrush,
}

/// The editor of one drawing.
#[derive(Debug)]
pub struct Editor {
    drawing: Drawing,
    active: usize,
    tool: Tool,
    last_brush: BrushKind,
    brushes: [BrushSettings; 5],
    color: Hsv,
    recent: RecentColors,
    symmetry: bool,
    /// The view transform (pan, zoom, rotation).
    pub view: ViewTransform,
    history: History,
    cache: LayerCache,
    live: Option<LiveStroke>,
    revision: u64,
    saved_revision: u64,
}

impl Editor {
    /// An editor for `drawing`, fitted in a view of `view` logical pixels.
    pub fn new(mut drawing: Drawing, view: (f32, f32)) -> Self {
        if drawing.layers.is_empty() {
            drawing.layers.push(Layer::new("Layer 1"));
        }
        let active = drawing.layers.len() - 1;
        let mut cache = LayerCache::new(drawing.width, drawing.height);
        cache.set_active(active);
        let canvas = (dim(drawing.width), dim(drawing.height));
        let mut recent = RecentColors::default();
        recent.push(Rgb8::new(0x1d, 0x1d, 0x1f));
        Self {
            drawing,
            active,
            tool: Tool::Brush(BrushKind::Ink),
            last_brush: BrushKind::Ink,
            brushes: BRUSH_DEFAULTS.map(|(size, opacity)| BrushSettings { size, opacity }),
            color: Hsv::from_rgb(Rgb8::new(0x1d, 0x1d, 0x1f)),
            recent,
            symmetry: false,
            view: ViewTransform::fitted(canvas, view),
            history: History::default(),
            cache,
            live: None,
            revision: 0,
            saved_revision: 0,
        }
    }

    /// The drawing.
    pub fn drawing(&self) -> &Drawing {
        &self.drawing
    }

    /// The active layer's index.
    pub fn active(&self) -> usize {
        self.active
    }

    /// The tool.
    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// The last brush chosen (what B returns to).
    pub fn last_brush(&self) -> BrushKind {
        self.last_brush
    }

    /// Chooses a tool.
    pub fn set_tool(&mut self, tool: Tool) {
        if let Tool::Brush(b) = tool {
            self.last_brush = b;
        }
        self.tool = tool;
    }

    /// B: the last brush, or the next one in the cycle when a brush is already in hand.
    pub fn brush_key(&mut self) {
        let next = match self.tool {
            Tool::Brush(b) if b != BrushKind::Eraser => keys::next_brush(b),
            _ if self.last_brush == BrushKind::Eraser => BrushKind::Ink,
            _ => self.last_brush,
        };
        self.set_tool(Tool::Brush(next));
    }

    /// The brush whose settings the sliders show (the tool's, or the last brush for the
    /// eyedropper).
    pub fn current_brush(&self) -> BrushKind {
        match self.tool {
            Tool::Brush(b) => b,
            Tool::Eyedropper => self.last_brush,
        }
    }

    /// The settings of `brush`.
    pub fn brush_settings(&self, brush: BrushKind) -> BrushSettings {
        self.brushes[brush.index()]
    }

    /// Sets the current brush's diameter.
    pub fn set_size(&mut self, size: f32) {
        let b = self.current_brush();
        self.brushes[b.index()].size = size.clamp(MIN_BRUSH_SIZE, MAX_BRUSH_SIZE);
    }

    /// Sets the current brush's opacity.
    pub fn set_opacity(&mut self, opacity: f32) {
        let b = self.current_brush();
        self.brushes[b.index()].opacity = opacity.clamp(0.01, 1.0);
    }

    /// Scales the current brush's size by `factor` ([ and ]).
    pub fn scale_size(&mut self, factor: f32) {
        let s = self.brush_settings(self.current_brush()).size;
        self.set_size(s * factor);
    }

    /// The colour.
    pub fn color(&self) -> Hsv {
        self.color
    }

    /// Sets the colour.
    pub fn set_color(&mut self, c: Hsv) {
        self.color = c;
    }

    /// Sets the colour from a recent swatch.
    pub fn set_rgb(&mut self, c: Rgb8) {
        let mut hsv = Hsv::from_rgb(c);
        // Keep the hue when the swatch is grey, so the wheel does not jump to red.
        if hsv.s <= f32::EPSILON {
            hsv.h = self.color.h;
        }
        self.color = hsv;
    }

    /// The recent colours.
    pub fn recent(&self) -> &RecentColors {
        &self.recent
    }

    /// Whether the Y-axis symmetry ruler is on.
    pub fn symmetry(&self) -> bool {
        self.symmetry
    }

    /// Turns the symmetry ruler on or off.
    pub fn toggle_symmetry(&mut self) {
        self.symmetry = !self.symmetry;
    }

    /// The layer cache (call [`Editor::ensure_cache`] before reading it).
    pub fn cache(&self) -> &LayerCache {
        &self.cache
    }

    /// Rasterizes whatever is out of date.
    pub fn ensure_cache(&mut self) {
        self.cache.ensure(&self.drawing);
    }

    /// Drops the buffers only needed while drawing.
    pub fn trim(&mut self) {
        self.cache.trim();
    }

    /// Whether there are changes since the last save.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// A counter of changes to the drawing.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Records that the drawing as of `revision` was saved.
    pub fn mark_saved(&mut self, revision: u64) {
        self.saved_revision = revision;
    }

    /// Whether there is something to undo / redo.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Whether there is something to redo.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// The undo history.
    pub fn history(&self) -> &History {
        &self.history
    }

    fn edit(&mut self, edit: Edit) {
        let touched = edit.apply(&mut self.drawing);
        self.history.push(edit);
        self.after(touched);
    }

    fn after(&mut self, touched: Touched) {
        self.active = self.active.min(self.drawing.layers.len().saturating_sub(1));
        self.cache.set_active(self.active);
        self.cache.invalidate(touched);
        self.revision += 1;
    }

    // ---------------------------------------------------------------- strokes

    /// Whether a stroke is being drawn.
    pub fn is_drawing(&self) -> bool {
        self.live.is_some()
    }

    /// Starts a stroke at canvas point `p`.
    ///
    /// # Errors
    ///
    /// [`StrokeRefused`] when the tool is not a brush or the active layer is hidden.
    pub fn begin_stroke(
        &mut self,
        p: (f32, f32),
        pen: PenSample,
        now: Instant,
    ) -> Result<(), StrokeRefused> {
        let Tool::Brush(brush) = self.tool else {
            return Err(StrokeRefused::NotABrush);
        };
        if !self
            .drawing
            .layers
            .get(self.active)
            .is_some_and(|l| l.visible)
        {
            return Err(StrokeRefused::LayerHidden);
        }
        self.cancel_stroke();
        self.ensure_cache();
        let settings = self.brush_settings(brush);
        let stroke = Stroke {
            brush,
            color: self.color.to_rgb(),
            size: settings.size,
            opacity: settings.opacity,
            points: Vec::with_capacity(256),
        };
        let mirror = self.symmetry.then(|| (stroke.clone(), Walker::new()));
        self.cache
            .begin_live(settings.opacity, brush == BrushKind::Eraser);
        let mut filter = PointFilter::default();
        filter.filter(p, 0.0);
        self.live = Some(LiveStroke {
            stroke,
            mirror,
            walker: Walker::new(),
            drawn: 0,
            filter,
            last: now,
        });
        self.push_point(p, pen);
        Ok(())
    }

    /// Adds a sample to the stroke being drawn.
    pub fn extend_stroke(&mut self, p: (f32, f32), pen: PenSample, now: Instant) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let dt = now.saturating_duration_since(live.last).as_secs_f32();
        live.last = now;
        let filtered = live.filter.filter(p, dt);
        self.push_point(filtered, pen);
    }

    fn push_point(&mut self, p: (f32, f32), pen: PenSample) {
        let axis = self.drawing.symmetry_axis();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let point = StrokePoint {
            x: p.0,
            y: p.1,
            pressure: pen.pressure,
            tilt: pen.tilt,
        }
        .quantized();
        if let Some(last) = live.stroke.points.last() {
            let d = ((last.x - point.x).powi(2) + (last.y - point.y).powi(2)).sqrt();
            if d < MIN_POINT_DISTANCE {
                return;
            }
        }
        live.stroke.points.push(point);
        if let Some((m, _)) = live.mirror.as_mut() {
            let mut mp = point;
            mp.x = 2.0 * axis - mp.x;
            mp.tilt = mp.tilt.map(|(tx, ty)| (-tx, ty));
            m.points.push(mp.quantized());
        }
        // The first point places the first dab; segment i is final once point i + 2 exists
        // (its far neighbour is known).
        let n = live.stroke.points.len();
        if n == 1 {
            Self::draw_live_segment(&mut self.cache, live, 0);
        }
        while live.drawn + 2 < n {
            let i = live.drawn;
            Self::draw_live_segment(&mut self.cache, live, i);
            live.drawn += 1;
        }
    }

    fn draw_live_segment(cache: &mut LayerCache, live: &mut LiveStroke, i: usize) {
        let Some(scratch) = cache.live_mut() else {
            return;
        };
        let main = &live.stroke;
        let mut touched = raster::draw_segment(
            scratch,
            &mut live.walker,
            main.brush,
            main.size,
            main.color,
            &main.points,
            i,
        );
        if let Some((mirror, walker)) = live.mirror.as_mut() {
            let more = raster::draw_segment(
                scratch,
                walker,
                mirror.brush,
                mirror.size,
                mirror.color,
                &mirror.points,
                i,
            );
            touched = match (touched, more) {
                (Some(first), Some(second)) => Some(first.union(second)),
                (first, second) => first.or(second),
            };
        }
        if let Some(rect) = touched {
            cache.live_touched(rect);
        }
    }

    /// Finishes the stroke being drawn and records it (with its mirror image).
    pub fn end_stroke(&mut self) {
        let Some(live) = self.live.take() else {
            return;
        };
        let mut strokes = vec![live.stroke];
        if let Some((m, _)) = live.mirror {
            strokes.push(m);
        }
        for s in &mut strokes {
            s.quantize();
        }
        if strokes[0].points.is_empty() {
            self.cache.end_live();
            return;
        }
        if strokes[0].brush != BrushKind::Eraser {
            self.recent.push(strokes[0].color);
        }
        let edit = Edit::AddStrokes {
            layer: self.active,
            strokes: strokes.clone(),
        };
        edit.apply(&mut self.drawing);
        self.history.push(edit);
        self.cache.add_strokes(&strokes);
        self.cache.end_live();
        self.revision += 1;
    }

    /// Drops the stroke being drawn.
    pub fn cancel_stroke(&mut self) {
        if self.live.take().is_some() {
            self.cache.end_live();
        }
    }

    // ---------------------------------------------------------------- history

    /// Undoes the last edit.
    pub fn undo(&mut self) -> bool {
        self.cancel_stroke();
        match self.history.undo(&mut self.drawing) {
            Some(t) => {
                self.after(t);
                true
            }
            None => false,
        }
    }

    /// Redoes the last undone edit.
    pub fn redo(&mut self) -> bool {
        self.cancel_stroke();
        match self.history.redo(&mut self.drawing) {
            Some(t) => {
                self.after(t);
                true
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- layers

    /// Makes layer `index` the one strokes go to.
    pub fn set_active(&mut self, index: usize) {
        if index < self.drawing.layers.len() && index != self.active {
            self.cancel_stroke();
            self.active = index;
            self.cache.set_active(index);
        }
    }

    /// Adds a layer above the active one and makes it active.
    pub fn add_layer(&mut self) {
        self.cancel_stroke();
        let index = (self.active + 1).min(self.drawing.layers.len());
        let layer = Layer::new(self.drawing.next_layer_name());
        self.active = index;
        self.edit(Edit::AddLayer { index, layer });
    }

    /// Deletes layer `index` (the last remaining layer cannot be deleted).
    pub fn delete_layer(&mut self, index: usize) -> bool {
        if self.drawing.layers.len() <= 1 || index >= self.drawing.layers.len() {
            return false;
        }
        self.cancel_stroke();
        let layer = self.drawing.layers[index].clone();
        if index < self.active || (index == self.active && self.active > 0) {
            self.active -= 1;
        }
        self.edit(Edit::DeleteLayer { index, layer });
        true
    }

    /// Shows or hides layer `index`.
    pub fn set_visible(&mut self, index: usize, visible: bool) {
        if self
            .drawing
            .layers
            .get(index)
            .is_some_and(|l| l.visible != visible)
        {
            if index == self.active {
                self.cancel_stroke();
            }
            self.edit(Edit::LayerVisible { index, visible });
        }
    }

    /// Moves layer `from` to position `to` (0 is the bottom).
    pub fn move_layer(&mut self, from: usize, to: usize) {
        let n = self.drawing.layers.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.cancel_stroke();
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        self.edit(Edit::MoveLayer { from, to });
    }

    /// Renames layer `index` (blank names are ignored).
    pub fn rename_layer(&mut self, index: usize, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(before) = self.drawing.layers.get(index).map(|l| l.name.clone())
            && before != name
        {
            self.edit(Edit::RenameLayer {
                index,
                before,
                after: name.to_owned(),
            });
        }
    }

    /// Sets layer `index`'s opacity (consecutive changes are one undo step).
    pub fn set_layer_opacity(&mut self, index: usize, opacity: f32) {
        let opacity = crate::model::quantize(opacity.clamp(0.0, 1.0), crate::model::UNIT_DECIMALS);
        if let Some(before) = self.drawing.layers.get(index).map(|l| l.opacity)
            && (before - opacity).abs() > f32::EPSILON
        {
            self.edit(Edit::LayerOpacity {
                index,
                before,
                after: opacity,
            });
        }
    }

    // ---------------------------------------------------------------- colour

    /// Picks the colour seen at canvas point `p` (the eyedropper); `None` outside the canvas.
    pub fn pick_color(&mut self, p: (f32, f32)) -> Option<Rgb8> {
        if p.0 < 0.0
            || p.1 < 0.0
            || p.0 >= dim(self.drawing.width)
            || p.1 >= dim(self.drawing.height)
        {
            return None;
        }
        self.ensure_cache();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to be inside the canvas above"
        )]
        let c = self.cache.sample(p.0 as u32, p.1 as u32, &self.drawing)?;
        self.set_rgb(c);
        self.recent.push(c);
        Some(c)
    }
}

/// A canvas side as `f32` (sides are at most 8192, exact in `f32`).
pub fn dim(side: u32) -> f32 {
    f32::from(u16::try_from(side).unwrap_or(u16::MAX))
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PEN: PenSample = PenSample {
        pressure: 1.0,
        tilt: None,
    };

    fn editor() -> Editor {
        Editor::new(Drawing::new(200, 100), (400.0, 300.0))
    }

    fn draw(e: &mut Editor, from: (f32, f32), to: (f32, f32)) {
        let t0 = Instant::now();
        e.begin_stroke(from, PEN, t0).unwrap();
        for i in 1..=20u64 {
            let t = i as f32 / 20.0;
            let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            e.extend_stroke(p, PEN, t0 + Duration::from_millis(8 * i));
        }
        e.end_stroke();
    }

    #[test]
    fn strokes_commit_render_and_undo() {
        let mut e = editor();
        e.set_rgb(Rgb8::new(200, 30, 30));
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        assert_eq!(e.drawing().stroke_count(), 1);
        assert!(e.is_dirty());
        e.ensure_cache();
        let seen = e.cache().sample(70, 50, e.drawing()).unwrap();
        assert_eq!(seen, Rgb8::new(200, 30, 30));
        assert_eq!(e.recent().as_slice()[0], Rgb8::new(200, 30, 30));
        assert!(e.undo());
        e.ensure_cache();
        assert_eq!(e.cache().sample(70, 50, e.drawing()), Some(Rgb8::WHITE));
        assert!(e.redo());
        e.ensure_cache();
        assert_eq!(
            e.cache().sample(70, 50, e.drawing()),
            Some(Rgb8::new(200, 30, 30))
        );
    }

    #[test]
    fn symmetry_mirrors_strokes_across_the_centre() {
        let mut e = editor();
        e.toggle_symmetry();
        draw(&mut e, (20.0, 30.0), (60.0, 70.0));
        let strokes = &e.drawing().layers[0].strokes;
        assert_eq!(strokes.len(), 2);
        for (a, b) in strokes[0].points.iter().zip(&strokes[1].points) {
            assert!((a.x + b.x - 200.0).abs() < 0.011, "{} + {}", a.x, b.x);
            assert_eq!(a.y, b.y);
        }
        e.ensure_cache();
        let left = e.cache().sample(40, 50, e.drawing()).unwrap();
        let right = e.cache().sample(160, 50, e.drawing()).unwrap();
        assert_eq!(left, right);
        assert_ne!(left, Rgb8::WHITE);
        // One undo removes both halves.
        e.undo();
        assert_eq!(e.drawing().stroke_count(), 0);
    }

    #[test]
    fn hidden_layers_refuse_strokes_and_the_eyedropper_picks() {
        let mut e = editor();
        e.set_visible(0, false);
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, Instant::now()),
            Err(StrokeRefused::LayerHidden)
        );
        e.set_visible(0, true);
        e.set_rgb(Rgb8::new(0, 120, 255));
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        e.set_rgb(Rgb8::BLACK);
        e.set_tool(Tool::Eyedropper);
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, Instant::now()),
            Err(StrokeRefused::NotABrush)
        );
        assert_eq!(e.pick_color((70.0, 50.0)), Some(Rgb8::new(0, 120, 255)));
        assert_eq!(e.color().to_rgb(), Rgb8::new(0, 120, 255));
        assert_eq!(e.pick_color((-1.0, 50.0)), None);
    }

    #[test]
    fn layer_operations_keep_the_active_layer_and_undo() {
        let mut e = editor();
        e.add_layer();
        e.add_layer();
        assert_eq!(e.drawing().layers.len(), 3);
        assert_eq!(e.active(), 2);
        assert_eq!(e.drawing().layers[2].name, "Layer 3");
        e.rename_layer(2, "  Ink  ");
        assert_eq!(e.drawing().layers[2].name, "Ink");
        e.move_layer(2, 0);
        assert_eq!(e.active(), 0);
        assert_eq!(e.drawing().layers[0].name, "Ink");
        e.set_active(2);
        e.move_layer(0, 1);
        assert_eq!(e.active(), 2);
        e.set_layer_opacity(1, 0.4);
        e.set_layer_opacity(1, 0.25);
        assert_eq!(e.drawing().layers[1].opacity, 0.25);
        assert!(e.delete_layer(2));
        assert_eq!(e.active(), 1);
        assert_eq!(e.drawing().layers.len(), 2);
        assert!(!e.delete_layer(7));
        // Undo everything back to one layer.
        while e.undo() {}
        assert_eq!(e.drawing().layers.len(), 1);
        assert_eq!(e.drawing().layers[0].name, "Layer 1");
        assert_eq!(e.active(), 0);
        // The last layer cannot be deleted.
        assert!(!e.delete_layer(0));
    }

    #[test]
    fn b_returns_to_the_last_brush_then_cycles() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Marker));
        e.set_tool(Tool::Eyedropper);
        e.brush_key();
        assert_eq!(e.tool(), Tool::Brush(BrushKind::Marker));
        e.brush_key();
        assert_eq!(e.tool(), Tool::Brush(BrushKind::Airbrush));
        e.set_tool(Tool::Brush(BrushKind::Eraser));
        e.brush_key();
        assert_eq!(e.tool(), Tool::Brush(BrushKind::Ink));
        // Each brush keeps its own size.
        e.set_size(42.0);
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        assert_ne!(e.brush_settings(BrushKind::Pencil).size, 42.0);
        assert_eq!(e.brush_settings(BrushKind::Ink).size, 42.0);
        e.scale_size(1e6);
        assert_eq!(e.brush_settings(BrushKind::Pencil).size, MAX_BRUSH_SIZE);
    }

    #[test]
    fn a_tap_leaves_a_dot_and_cancel_leaves_nothing() {
        let mut e = editor();
        e.begin_stroke((50.0, 50.0), PEN, Instant::now()).unwrap();
        e.end_stroke();
        assert_eq!(e.drawing().stroke_count(), 1);
        e.ensure_cache();
        assert_ne!(e.cache().sample(50, 50, e.drawing()), Some(Rgb8::WHITE));
        e.begin_stroke((150.0, 50.0), PEN, Instant::now()).unwrap();
        e.extend_stroke((160.0, 60.0), PEN, Instant::now());
        e.cancel_stroke();
        assert_eq!(e.drawing().stroke_count(), 1);
        assert_eq!(e.cache().sample(150, 50, e.drawing()), Some(Rgb8::WHITE));
    }
}
