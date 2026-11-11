//! The canvas editor's state: the drawing, tools, brush settings, colour, layers, undo
//! history, view transform, layer cache and the stroke being drawn. No GPUI: the view feeds it
//! canvas-space pointer samples and renders what it holds.

use std::time::Instant;

use crate::cache::LayerCache;
use crate::color::{Hsv, RecentColors};
use crate::feel::{PressureCurve, Smoother};
use crate::history::{Edit, History, Touched};
use crate::keys;
use crate::model::{
    BrushKind, Drawing, Dynamics, Layer, MAX_BRUSH_SIZE, MIN_BRUSH_SIZE, PressureDrives, Rgb8,
    Stroke, StrokePoint,
};
use crate::pressure::PenSample;
use crate::raster::{self, BRUSH_DEFAULTS, Walker};
use crate::transform::ViewTransform;

/// The tool in the hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// A brush (including the eraser).
    Brush(BrushKind),
    /// Picks a colour from the canvas.
    Eyedropper,
    /// The paint bucket: fills the clicked area of the active layer.
    Fill,
    /// The hand: dragging pans the canvas.
    Hand,
    /// The zoom tool: a tap zooms in (out with Alt), a drag up or right zooms in continuously.
    Zoom,
    /// The rotate tool: dragging around the view centre rotates, a tap resets the rotation.
    Rotate,
}

impl Tool {
    /// Whether the tool moves the view instead of changing the drawing (it never draws).
    pub const fn is_navigation(self) -> bool {
        matches!(self, Self::Hand | Self::Zoom | Self::Rotate)
    }
}

/// The paint bucket's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FillSettings {
    /// How far a colour may be from the clicked one and still be filled, 0 to 1.
    pub tolerance: f32,
    /// Sample the visible layers composited (`false`: the active layer alone).
    pub sample_all: bool,
    /// The fill's opacity, 0 to 1.
    pub opacity: f32,
}

impl Default for FillSettings {
    fn default() -> Self {
        Self {
            tolerance: crate::fill::DEFAULT_TOLERANCE,
            sample_all: false,
            opacity: 1.0,
        }
    }
}

/// The settings of one brush (each brush remembers its own; they are the brush presets the
/// app settings keep).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrushSettings {
    /// Diameter at full pressure, canvas pixels.
    pub size: f32,
    /// Opacity, 0..=1.
    pub opacity: f32,
    /// Smoothing (the stabilizer), 0..=1: 0 is raw, higher trails behind the pen.
    pub smoothing: f32,
    /// What pressure drives, and whether tilt shades.
    pub dynamics: Dynamics,
    /// Tapered start and end (the ink pen's default).
    pub taper: bool,
}

impl BrushSettings {
    /// The defaults of `brush`.
    pub fn default_for(brush: BrushKind) -> Self {
        let (size, opacity) = BRUSH_DEFAULTS[brush.index()];
        Self {
            size,
            opacity,
            smoothing: crate::feel::ONE_EURO_SHARE,
            dynamics: Dynamics::default_for(brush),
            taper: brush == BrushKind::Ink,
        }
    }

    /// Every brush's defaults, in [`BrushKind::ALL`] order.
    pub fn defaults() -> [Self; 5] {
        BrushKind::ALL.map(Self::default_for)
    }
}

/// Points closer than this to the previous one (canvas pixels) are not stored.
const MIN_POINT_DISTANCE: f32 = 0.4;
/// A stroke whose pen stayed within this many view pixels of where it touched down is a tap
/// (however long the pen rested): it leaves one round dot at the touch point.
pub const DOT_DISTANCE: f32 = 2.0;

/// The stroke being drawn.
#[derive(Debug, Clone)]
struct LiveStroke {
    stroke: Stroke,
    mirror: Option<(Stroke, Walker)>,
    walker: Walker,
    drawn: usize,
    smoother: Smoother,
    last: Instant,
    /// Where the pen touched down (canvas pixels, raw).
    origin: (f32, f32),
    /// The farthest the raw pen went from `origin` (canvas pixels).
    reach: f32,
    /// The strongest pressure seen (after the curve, before the taper).
    peak: f32,
    /// The last pen state (after the curve).
    pen: PenSample,
    /// The length of the stored path so far (canvas pixels), for the start taper.
    length: f32,
    /// Whether the stroke tapers.
    taper: bool,
}

/// Why a stroke could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeRefused {
    /// The active layer is hidden.
    LayerHidden,
    /// The tool is not a brush (the eyedropper or the paint bucket).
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
    curve: PressureCurve,
    previous: Tool,
    fill: FillSettings,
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
            brushes: BrushSettings::defaults(),
            curve: PressureCurve::default(),
            previous: Tool::Brush(BrushKind::Ink),
            fill: FillSettings::default(),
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

    /// Chooses a tool. Choosing a navigation tool remembers the tool before it
    /// ([`Editor::previous_tool`]).
    pub fn set_tool(&mut self, tool: Tool) {
        if let Tool::Brush(b) = tool {
            self.last_brush = b;
        }
        if tool.is_navigation() && !self.tool.is_navigation() {
            self.previous = self.tool;
        }
        self.tool = tool;
    }

    /// The tool in use before the current navigation tool was chosen (the current tool when
    /// it is not a navigation tool).
    pub fn previous_tool(&self) -> Tool {
        if self.tool.is_navigation() {
            self.previous
        } else {
            self.tool
        }
    }

    /// Chooses navigation tool `tool`, or, when it is already in the hand, goes back to the
    /// tool before it (one tap on a navigation tool's button toggles it).
    pub fn toggle_navigation(&mut self, tool: Tool) {
        if self.tool == tool {
            let back = self.previous;
            self.set_tool(back);
        } else {
            self.set_tool(tool);
        }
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
            Tool::Eyedropper | Tool::Fill | Tool::Hand | Tool::Zoom | Tool::Rotate => {
                self.last_brush
            }
        }
    }

    /// The paint bucket's settings.
    pub fn fill_settings(&self) -> FillSettings {
        self.fill
    }

    /// Sets the paint bucket's tolerance (0 to 1).
    pub fn set_fill_tolerance(&mut self, t: f32) {
        self.fill.tolerance =
            crate::model::quantize(t.clamp(0.0, 1.0), crate::model::UNIT_DECIMALS);
    }

    /// Sets the paint bucket's opacity.
    pub fn set_fill_opacity(&mut self, opacity: f32) {
        self.fill.opacity = opacity.clamp(0.01, 1.0);
    }

    /// Samples the visible layers (`true`) or the active layer alone for the paint bucket.
    pub fn set_fill_sample_all(&mut self, all: bool) {
        self.fill.sample_all = all;
    }

    /// The settings of `brush`.
    pub fn brush_settings(&self, brush: BrushKind) -> BrushSettings {
        self.brushes[brush.index()]
    }

    /// Sets the current brush's diameter (with the precision a stroke stores).
    pub fn set_size(&mut self, size: f32) {
        let b = self.current_brush();
        self.brushes[b.index()].size = crate::model::quantize(
            size.clamp(MIN_BRUSH_SIZE, MAX_BRUSH_SIZE),
            crate::model::COORD_DECIMALS,
        );
    }

    /// Sets the current brush's opacity (with the precision a stroke stores).
    pub fn set_opacity(&mut self, opacity: f32) {
        let b = self.current_brush();
        self.brushes[b.index()].opacity =
            crate::model::quantize(opacity.clamp(0.01, 1.0), crate::model::UNIT_DECIMALS);
    }

    /// Sets the current brush's smoothing (0 to 1).
    pub fn set_smoothing(&mut self, smoothing: f32) {
        let b = self.current_brush();
        self.brushes[b.index()].smoothing =
            crate::model::quantize(smoothing.clamp(0.0, 1.0), crate::model::COORD_DECIMALS);
    }

    /// Sets what pressure drives on the current brush.
    pub fn set_pressure_drives(&mut self, drives: PressureDrives) {
        let b = self.current_brush();
        self.brushes[b.index()].dynamics.pressure = drives;
    }

    /// Turns tilt shading on or off for the current brush.
    pub fn set_tilt_shading(&mut self, on: bool) {
        let b = self.current_brush();
        self.brushes[b.index()].dynamics.tilt = on;
    }

    /// Turns the tapered ends on or off for the current brush.
    pub fn set_taper(&mut self, on: bool) {
        let b = self.current_brush();
        self.brushes[b.index()].taper = on;
    }

    /// Every brush's settings, in [`BrushKind::ALL`] order (the brush presets).
    pub fn brush_presets(&self) -> [BrushSettings; 5] {
        self.brushes
    }

    /// Restores the brush presets (from the app settings), each clamped to its range.
    pub fn set_brush_presets(&mut self, presets: [BrushSettings; 5]) {
        for (i, p) in presets.into_iter().enumerate() {
            self.brushes[i] = BrushSettings {
                size: if p.size.is_finite() {
                    p.size.clamp(MIN_BRUSH_SIZE, MAX_BRUSH_SIZE)
                } else {
                    self.brushes[i].size
                },
                opacity: if p.opacity.is_finite() {
                    p.opacity.clamp(0.01, 1.0)
                } else {
                    self.brushes[i].opacity
                },
                smoothing: if p.smoothing.is_finite() {
                    p.smoothing.clamp(0.0, 1.0)
                } else {
                    self.brushes[i].smoothing
                },
                ..p
            };
        }
    }

    /// The pen pressure curve.
    pub fn pressure_curve(&self) -> PressureCurve {
        self.curve
    }

    /// Sets the pen pressure curve.
    pub fn set_pressure_curve(&mut self, curve: PressureCurve) {
        self.curve = PressureCurve::new(curve.firmness, curve.min);
    }

    /// The diameter in canvas pixels the current brush draws at `pressure` (before the curve:
    /// the curve is applied here), for the hover outline.
    pub fn brush_diameter(&self, pressure: f32) -> f32 {
        let b = self.current_brush();
        let s = self.brushes[b.index()];
        raster::BrushParams::new(b, s.size)
            .with_dynamics(s.dynamics)
            .radius(self.curve.apply(pressure))
            * 2.0
    }

    /// The pressure of the stroke being drawn (after the curve), `None` when not drawing.
    pub fn live_pressure(&self) -> Option<f32> {
        self.live.as_ref().map(|l| l.pen.pressure)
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
        if self.cache.size() != (self.drawing.width, self.drawing.height) {
            // A restored version of another canvas size: new buffers of its size.
            self.cache = LayerCache::new(self.drawing.width, self.drawing.height);
            self.view.canvas = (dim(self.drawing.width), dim(self.drawing.height));
        }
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
            fill: None,
            dynamics: Some(settings.dynamics),
        };
        let mirror = self.symmetry.then(|| (stroke.clone(), Walker::new()));
        self.cache
            .begin_live(settings.opacity, brush == BrushKind::Eraser);
        let mut smoother = Smoother::new(settings.smoothing);
        smoother.push(p, 0.0);
        let pen = self.curved(pen);
        self.live = Some(LiveStroke {
            stroke,
            mirror,
            walker: Walker::new(),
            drawn: 0,
            smoother,
            last: now,
            origin: p,
            reach: 0.0,
            peak: pen.pressure,
            pen,
            length: 0.0,
            taper: settings.taper,
        });
        self.push_point(p, pen);
        Ok(())
    }

    /// The pen state after the pressure curve.
    fn curved(&self, pen: PenSample) -> PenSample {
        PenSample {
            pressure: self.curve.apply(pen.pressure),
            tilt: pen.tilt,
        }
    }

    /// Adds a sample to the stroke being drawn.
    pub fn extend_stroke(&mut self, p: (f32, f32), pen: PenSample, now: Instant) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let dt = now.saturating_duration_since(live.last).as_secs_f32();
        live.last = now;
        live.reach = live
            .reach
            .max((p.0 - live.origin.0).hypot(p.1 - live.origin.1));
        let smoothed = live.smoother.push(p, dt);
        let pen = PenSample {
            pressure: self.curve.apply(pen.pressure),
            tilt: pen.tilt,
        };
        live.peak = live.peak.max(pen.pressure);
        live.pen = pen;
        self.push_point(smoothed, pen);
    }

    fn push_point(&mut self, p: (f32, f32), pen: PenSample) {
        let axis = self.drawing.symmetry_axis();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let step = live
            .stroke
            .points
            .last()
            .map(|last| (last.x - p.0).hypot(last.y - p.1));
        if step.is_some_and(|d| d < MIN_POINT_DISTANCE) {
            return;
        }
        live.length += step.unwrap_or(0.0);
        // The tapered start: thin where the pen touched down, full after two diameters.
        let pressure = if live.taper {
            pen.pressure * crate::feel::taper(live.length, live.stroke.size)
        } else {
            pen.pressure
        };
        let point = StrokePoint {
            x: p.0,
            y: p.1,
            pressure,
            tilt: pen.tilt,
        }
        .quantized();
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
            raster::BrushParams::of(main),
            main.color,
            &main.points,
            i,
        );
        if let Some((mirror, walker)) = live.mirror.as_mut() {
            let more = raster::draw_segment(
                scratch,
                walker,
                raster::BrushParams::of(mirror),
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

    /// Finishes the stroke being drawn and records it (with its mirror image): the stroke is
    /// finished to the pen's last point (the stabilizer trails behind it), a tap becomes a
    /// round dot ([`DOT_DISTANCE`]), and a tapering brush thins its end.
    pub fn end_stroke(&mut self) {
        // The pen's last raw point, where the stabilizer was heading.
        if let Some(live) = self.live.as_ref()
            && let Some(raw) = live.smoother.last_raw()
        {
            let pen = live.pen;
            self.push_point(raw, pen);
        }
        let zoom = self.view.zoom.max(1e-3);
        let axis = self.drawing.symmetry_axis();
        let Some(mut live) = self.live.take() else {
            return;
        };
        let tap = live.reach * zoom < DOT_DISTANCE;
        if tap && !live.stroke.points.is_empty() {
            // A dot at the touch point, at the strongest pressure of the tap (no taper).
            let mut dot = StrokePoint {
                x: live.origin.0,
                y: live.origin.1,
                pressure: live.peak,
                tilt: live.pen.tilt,
            }
            .quantized();
            live.stroke.points = vec![dot];
            if let Some((m, _)) = live.mirror.as_mut() {
                dot.x = 2.0 * axis - dot.x;
                dot.tilt = dot.tilt.map(|(tx, ty)| (-tx, ty));
                m.points = vec![dot.quantized()];
            }
        } else if live.taper {
            let size = live.stroke.size;
            taper_end(&mut live.stroke.points, size);
            if let Some((m, _)) = live.mirror.as_mut() {
                taper_end(&mut m.points, size);
            }
        }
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

    // ---------------------------------------------------------------- fill

    /// Fills the area around canvas point `p` on the active layer with the colour (the paint
    /// bucket, see [`crate::fill`]); `Ok(false)` when the click is outside the canvas.
    ///
    /// # Errors
    ///
    /// [`StrokeRefused::LayerHidden`] when the active layer is hidden.
    pub fn fill_at(&mut self, p: (f32, f32)) -> Result<bool, StrokeRefused> {
        if !self
            .drawing
            .layers
            .get(self.active)
            .is_some_and(|l| l.visible)
        {
            return Err(StrokeRefused::LayerHidden);
        }
        if p.0 < 0.0
            || p.1 < 0.0
            || p.0 >= dim(self.drawing.width)
            || p.1 >= dim(self.drawing.height)
        {
            return Ok(false);
        }
        self.cancel_stroke();
        self.ensure_cache();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to be inside the canvas above"
        )]
        let seed = (p.0 as u32, p.1 as u32);
        let settings = self.fill;
        let region = if settings.sample_all {
            self.cache.flatten_full(&self.drawing).and_then(|all| {
                crate::fill::flood(&all, seed, settings.tolerance, crate::fill::EDGE_GROW)
            })
        } else {
            self.cache.active_pixels().and_then(|layer| {
                crate::fill::flood(layer, seed, settings.tolerance, crate::fill::EDGE_GROW)
            })
        };
        let Some(mut region) = region.filter(|r| r.area() > 0) else {
            return Ok(false);
        };
        region.sample_all = settings.sample_all;
        let color = self.color.to_rgb();
        let stroke = Stroke::fill(region, color, settings.opacity);
        self.recent.push(color);
        let strokes = vec![stroke];
        let edit = Edit::AddStrokes {
            layer: self.active,
            strokes: strokes.clone(),
        };
        edit.apply(&mut self.drawing);
        self.history.push(edit);
        self.cache.add_strokes(&strokes);
        self.revision += 1;
        Ok(true)
    }

    /// Replaces the whole drawing with `drawing` (a version restored from the history): one
    /// undoable edit, saved like any other.
    pub fn replace_drawing(&mut self, drawing: Drawing) {
        if drawing == self.drawing {
            return;
        }
        let mut drawing = drawing;
        if drawing.layers.is_empty() {
            drawing.layers.push(Layer::new("Layer 1"));
        }
        self.cancel_stroke();
        let before = Box::new(self.drawing.clone());
        self.edit(Edit::Replace {
            before,
            after: Box::new(drawing),
        });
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

/// Thins the end of a stroke: each point within [`crate::feel::taper_length`] of the last one
/// keeps the share of its pressure [`crate::feel::taper`] gives for its distance along the
/// path to the end.
fn taper_end(points: &mut [StrokePoint], size: f32) {
    let length = crate::feel::taper_length(size);
    let mut to_end = 0.0;
    let mut next: Option<(f32, f32)> = None;
    for p in points.iter_mut().rev() {
        if let Some(n) = next {
            to_end += (n.0 - p.x).hypot(n.1 - p.y);
        }
        if to_end >= length {
            break;
        }
        next = Some((p.x, p.y));
        p.pressure *= crate::feel::taper(to_end, size);
        *p = p.quantized();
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
    fn the_paint_bucket_fills_inside_an_outline_and_undoes() {
        let mut e = editor();
        // A closed box on the layer: the fill stays inside it.
        for (a, b) in [
            ((40.0, 20.0), (160.0, 20.0)),
            ((160.0, 20.0), (160.0, 80.0)),
            ((160.0, 80.0), (40.0, 80.0)),
            ((40.0, 80.0), (40.0, 20.0)),
        ] {
            draw(&mut e, a, b);
        }
        e.set_tool(Tool::Fill);
        assert_eq!(e.current_brush(), BrushKind::Ink);
        e.set_rgb(Rgb8::new(0, 160, 80));
        assert_eq!(e.fill_at((100.0, 50.0)), Ok(true));
        assert_eq!(e.fill_at((500.0, 50.0)), Ok(false), "outside the canvas");
        let fill = e.drawing().layers[0].strokes.last().unwrap();
        assert!(fill.is_fill());
        let region = fill.fill.as_ref().unwrap();
        assert!(
            region.x >= 38 && region.x + region.width <= 162,
            "{region:?}"
        );
        assert!(!region.sample_all);
        e.ensure_cache();
        assert_eq!(
            e.cache().sample(100, 50, e.drawing()),
            Some(Rgb8::new(0, 160, 80))
        );
        assert_eq!(e.cache().sample(10, 50, e.drawing()), Some(Rgb8::WHITE));
        assert_eq!(e.recent().as_slice()[0], Rgb8::new(0, 160, 80));
        // One undo step, and the drawing round-trips through the file with its fill.
        let json = crate::format::to_json(e.drawing());
        assert_eq!(
            crate::format::from_json(json.as_bytes()).unwrap(),
            *e.drawing()
        );
        assert!(e.undo());
        e.ensure_cache();
        assert_eq!(e.cache().sample(100, 50, e.drawing()), Some(Rgb8::WHITE));
        // Sampling every layer: a box on a lower layer bounds a fill on an empty one.
        assert!(e.redo());
        e.undo();
        e.add_layer();
        e.set_fill_sample_all(true);
        e.set_fill_tolerance(0.3);
        assert_eq!(e.fill_settings().tolerance, 0.3);
        assert_eq!(e.fill_at((100.0, 50.0)), Ok(true));
        let on_top = &e.drawing().layers[1].strokes[0];
        let r = on_top.fill.as_ref().unwrap();
        assert!(r.sample_all);
        assert!(r.x >= 38 && r.x + r.width <= 162, "{r:?}");
        // A hidden layer refuses the bucket.
        e.set_visible(1, false);
        assert_eq!(e.fill_at((100.0, 50.0)), Err(StrokeRefused::LayerHidden));
    }

    #[test]
    fn restoring_a_version_replaces_the_drawing_in_one_undo_step() {
        let mut e = editor();
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        let mut old = Drawing::new(300, 120);
        old.layers.push(Layer::new("Notes"));
        let current = e.drawing().clone();
        e.replace_drawing(old.clone());
        assert_eq!(*e.drawing(), old);
        assert_eq!(
            e.cache().size(),
            (300, 120),
            "a new canvas size gets its own buffers"
        );
        e.ensure_cache();
        assert!(e.is_dirty());
        assert!(e.undo());
        assert_eq!(*e.drawing(), current);
        assert_eq!(e.cache().size(), (200, 100));
        assert!(e.redo());
        assert_eq!(*e.drawing(), old);
        // Restoring the same drawing records nothing.
        let undo = e.history().undo_len();
        e.replace_drawing(old);
        assert_eq!(e.history().undo_len(), undo);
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

    #[test]
    fn navigation_tools_remember_and_give_back_the_drawing_tool() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Marker));
        e.toggle_navigation(Tool::Hand);
        assert_eq!(e.tool(), Tool::Hand);
        assert_eq!(e.previous_tool(), Tool::Brush(BrushKind::Marker));
        // From one navigation tool to another, the drawing tool is still remembered.
        e.toggle_navigation(Tool::Zoom);
        assert_eq!(e.previous_tool(), Tool::Brush(BrushKind::Marker));
        assert_eq!(e.current_brush(), BrushKind::Marker);
        e.toggle_navigation(Tool::Zoom);
        assert_eq!(e.tool(), Tool::Brush(BrushKind::Marker));
        // Navigation tools never draw.
        e.set_tool(Tool::Rotate);
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, Instant::now()),
            Err(StrokeRefused::NotABrush)
        );
    }

    #[test]
    fn the_pressure_curve_is_applied_before_the_brush() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        e.set_pressure_curve(PressureCurve::new(1.0, 0.0));
        let half = PenSample {
            pressure: 0.5,
            tilt: None,
        };
        let t0 = Instant::now();
        e.begin_stroke((20.0, 50.0), half, t0).unwrap();
        e.extend_stroke((60.0, 50.0), half, t0 + Duration::from_millis(8));
        e.end_stroke();
        let s = &e.drawing().layers[0].strokes[0];
        assert!(
            s.points.iter().all(|p| (p.pressure - 0.125).abs() < 0.002),
            "{:?}",
            s.points
        );
        // The pencil's default (tilt shading) is not its classic response, so it is stored.
        assert_eq!(s.dynamics, Some(Dynamics::default_for(BrushKind::Pencil)));
        assert_eq!(
            e.brush_diameter(1.0),
            e.brush_settings(BrushKind::Pencil).size
        );
    }

    #[test]
    fn the_ink_pen_tapers_both_ends_and_the_pencil_stores_its_tilt_shading() {
        let mut e = editor();
        e.set_size(12.0);
        draw(&mut e, (20.0, 50.0), (180.0, 50.0));
        let s = &e.drawing().layers[0].strokes[0];
        let first = s.points.first().unwrap().pressure;
        let last = s.points.last().unwrap().pressure;
        let middle = s.points[s.points.len() / 2].pressure;
        assert!(first < 0.3 && last < 0.3, "{first} {last}");
        assert_eq!(middle, 1.0);
        // Without the taper the ends are full.
        e.set_taper(false);
        draw(&mut e, (20.0, 80.0), (180.0, 80.0));
        let s = &e.drawing().layers[0].strokes[1];
        assert_eq!(s.points[0].pressure, 1.0);
        // The pencil keeps tilt shading in its stroke.
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        draw(&mut e, (20.0, 20.0), (180.0, 20.0));
        let s = &e.drawing().layers[0].strokes[2];
        assert_eq!(s.dynamics, Some(Dynamics::default_for(BrushKind::Pencil)));
        assert!(s.dynamics().tilt);
    }

    #[test]
    fn smoothing_finishes_the_stroke_at_the_pen() {
        let mut e = editor();
        e.set_smoothing(1.0);
        let t0 = Instant::now();
        e.begin_stroke((20.0, 50.0), PEN, t0).unwrap();
        for i in 1..=10u64 {
            e.extend_stroke(
                (20.0 + i as f32 * 10.0, 50.0),
                PEN,
                t0 + Duration::from_millis(8 * i),
            );
        }
        let lagging = e.live.as_ref().unwrap().stroke.points.last().unwrap().x;
        assert!(lagging < 110.0, "the stroke trails: {lagging}");
        e.end_stroke();
        let s = &e.drawing().layers[0].strokes[0];
        assert_eq!(s.points.last().unwrap().x, 120.0);
    }
}
