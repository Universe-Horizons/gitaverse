//! The drawing session: one Imagination [`Editor`] driven like the canvas view drives it.
//!
//! Strokes go through `Editor::begin_stroke` / `extend_stroke` / `end_stroke` with each
//! sample's own time, exactly as the view feeds pointer events (the pressure curve, the
//! stabilizer, the minimum point distance, the taper and the brush presets with their pressure
//! dynamics all apply), and pictures come from the app's [`Viewport`] (its screen-resolution
//! detail tiles when zoomed in past one device pixel per canvas pixel). Nothing here draws a
//! brush itself. The pressure curve is the session's ([`Session::set_pressure_curve`]), linear
//! until it is set: firmness, minimum and top, as the app's Pen popover and "Fit to my hand"
//! set them.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "canvas and frame sizes are small positive integers"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_ui_imagination::color::Hsv;
use gitaverse_ui_imagination::editor::{BrushSettings, Editor, FillSettings, StrokeRefused, Tool};
use gitaverse_ui_imagination::feel::PressureCurve;
use gitaverse_ui_imagination::model::{
    BrushKind, Drawing, Notebook, PressureDrives, Rgb8, TaperLength,
};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::storage::{self, DrawingRef, Library};
use gitaverse_ui_imagination::transform::{MAX_ZOOM, MIN_ZOOM, ViewTransform};
use gitaverse_ui_imagination::viewport::{FrameStyle, Viewport};
use gitaverse_ui_imagination::{format, preview};
use tiny_skia::Pixmap;

use crate::fs::StdFs;
use crate::pen::TimedSample;

/// The canvas a drawing call makes when there is none yet.
pub const DEFAULT_CANVAS: (u32, u32) = (1600, 1200);
/// The pause between two strokes on the session's clock.
const STROKE_GAP: Duration = Duration::from_millis(400);
/// The largest frame side `render` makes, device pixels.
pub const MAX_FRAME_SIDE: u32 = 8192;
/// The most pixels of one frame.
pub const MAX_FRAME_PIXELS: u64 = 48_000_000;
/// The name `save` uses when neither the call nor the canvas gives one.
pub const DEFAULT_NAME: &str = "Sketch";

/// The frame colours outside the canvas (the app's dark workspace).
const STYLE: FrameStyle = FrameStyle {
    workspace: Rgb8::new(20, 20, 28),
    outline: [255, 255, 255, 40],
    ruler: [140, 120, 255, 255],
};

/// Brush settings to change; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BrushOptions {
    /// The brush to draw with.
    pub brush: Option<BrushKind>,
    /// Go back to the brush's app defaults before applying the other fields.
    pub reset: bool,
    /// Diameter at full pressure, canvas pixels.
    pub size: Option<f32>,
    /// The colour (every brush but the eraser).
    pub colour: Option<Rgb8>,
    /// Opacity, 0 to 1.
    pub opacity: Option<f32>,
    /// What pen pressure changes.
    pub pressure_drives: Option<PressureDrives>,
    /// The stabilizer, 0 (raw) to 1.
    pub smoothing: Option<f32>,
    /// Classic smoothing: the stabilizer as it was before the averaging one (the jitter
    /// filter, and above a smoothing of 0.2 the pulled string), with nothing steadied along
    /// the stroke behind the pen.
    pub classic_smoothing: Option<bool>,
    /// Tapered start and end.
    pub taper: Option<bool>,
    /// How long the tapered ends are, in brush sizes (a stroke keeps the length it was drawn
    /// with).
    pub taper_length: Option<TaperLength>,
    /// Pen tilt shades the stroke (a tilted pencil draws broader and lighter).
    pub tilt_shading: Option<bool>,
}

/// Changes to one layer; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerChange {
    /// A new name.
    pub name: Option<String>,
    /// Show or hide the layer.
    pub visible: Option<bool>,
    /// The layer's opacity, 0 to 1.
    pub opacity: Option<f32>,
    /// The position to move the layer to (0 is the bottom).
    pub move_to: Option<usize>,
}

/// Parts of the pen pressure curve to change; `None` keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CurveOptions {
    /// Go back to the linear curve over the pen's whole range before applying the other
    /// fields.
    pub reset: bool,
    /// 0 is soft, 0.5 linear, 1 firm.
    pub firmness: Option<f32>,
    /// The pressure a touch never goes below, 0 to 0.9.
    pub minimum: Option<f32>,
    /// The pen pressure that counts as full pressure, 0.3 to 1.
    pub top: Option<f32>,
}

/// The brush state a new canvas inherits.
#[derive(Debug, Clone, Copy)]
struct BrushState {
    brush: BrushKind,
    presets: [BrushSettings; 5],
    color: Hsv,
}

impl BrushState {
    fn of(e: &Editor) -> Self {
        Self {
            brush: e.current_brush(),
            presets: e.brush_presets(),
            color: e.color(),
        }
    }

    fn restore(self, e: &mut Editor) {
        e.set_brush_presets(self.presets);
        e.set_tool(Tool::Brush(self.brush));
        e.set_color(self.color);
    }
}

/// What one stroke left on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeReport {
    /// The samples fed to the editor.
    pub samples: usize,
    /// The points the editor stored (after the stabilizer and the minimum distance).
    pub stored_points: usize,
    /// The pen's time from touch-down to lift, milliseconds.
    pub duration_ms: f64,
    /// The bounds of the stored points `[x, y, width, height]`, canvas pixels.
    pub bounds: Option<[f32; 4]>,
}

/// A rendered picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    /// The full-size PNG.
    pub png: Vec<u8>,
    /// The copy for the client (at most [`crate::png::MAX_RETURNED_SIDE`] on its long side).
    pub returned_png: Vec<u8>,
    /// The full size, device pixels.
    pub size: (u32, u32),
    /// The returned copy's size.
    pub returned_size: (u32, u32),
    /// Whether the layers came from the screen-resolution detail tiles.
    pub detail: bool,
}

/// One drawing session.
#[derive(Debug)]
pub struct Session {
    editor: Option<Editor>,
    name: Option<String>,
    t0: Instant,
    clock: Duration,
    carry: Option<BrushState>,
    /// The pen pressure curve: the session's, given to every canvas it makes or opens (in the
    /// app it is a setting that follows the user, not part of a drawing).
    curve: PressureCurve,
    saved: Vec<SavedAs>,
}

/// A save this session made: what was asked for, and where it went.
#[derive(Debug, Clone)]
struct SavedAs {
    /// The repository folder, canonical when it could be resolved.
    folder: PathBuf,
    /// The name asked for (the drawing may have got a number after it).
    asked: String,
    /// The idea asked for.
    idea: Option<String>,
    /// Where the drawing was written.
    reference: DrawingRef,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

fn refused(r: StrokeRefused) -> String {
    match r {
        StrokeRefused::LayerHidden => "the active layer is hidden".to_owned(),
        StrokeRefused::LayerLocked => "the active layer is locked".to_owned(),
        StrokeRefused::NotABrush => "the tool is not a brush".to_owned(),
    }
}

/// The editor for `notebook` with the view the server draws at: 100 % zoom, unrotated, so a
/// canvas pixel is a view pixel (the stabilizer and the minimum point distance work in view
/// pixels).
pub fn editor_for(notebook: Notebook) -> Editor {
    let (w, h) = (notebook.width() as f32, notebook.height() as f32);
    let mut e = Editor::new(notebook, (w, h));
    e.view = ViewTransform {
        zoom: 1.0,
        rotation: 0.0,
        pan: (0.0, 0.0),
        canvas: (w, h),
        view: (w, h),
    };
    e
}

/// Applies `opts` to the editor's brushes, as the brush popover would.
pub fn apply_brush(e: &mut Editor, opts: &BrushOptions) {
    let brush = opts.brush.unwrap_or_else(|| e.current_brush());
    e.set_tool(Tool::Brush(brush));
    if opts.reset {
        let mut presets = e.brush_presets();
        presets[brush.index()] = BrushSettings::default_for(brush);
        e.set_brush_presets(presets);
    }
    if let Some(s) = opts.size {
        e.set_size(s);
    }
    if let Some(o) = opts.opacity {
        e.set_opacity(o);
    }
    if let Some(s) = opts.smoothing {
        e.set_smoothing(s);
    }
    if let Some(c) = opts.classic_smoothing {
        e.set_classic_smoothing(c);
    }
    if let Some(d) = opts.pressure_drives {
        e.set_pressure_drives(d);
    }
    if let Some(t) = opts.taper {
        e.set_taper(t);
    }
    if let Some(l) = opts.taper_length {
        e.set_taper_length(l);
    }
    if let Some(t) = opts.tilt_shading {
        e.set_tilt_shading(t);
    }
    if let Some(c) = opts.colour {
        e.set_rgb(c);
    }
}

/// Feeds `samples` to `e` as one pen-down to pen-up stroke, the first sample at `start`.
///
/// # Errors
///
/// When the editor refuses the stroke (a hidden or locked layer) or there are no samples.
pub fn draw_samples(e: &mut Editor, samples: &[TimedSample], start: Instant) -> Result<(), String> {
    let (first, rest) = samples
        .split_first()
        .ok_or_else(|| "a stroke needs at least one point".to_owned())?;
    let at = |t_ms: f64| start + Duration::from_secs_f64(t_ms.max(0.0) / 1000.0);
    let pen = |s: &TimedSample| PenSample {
        pressure: s.pressure,
        tilt: s.tilt,
    };
    e.begin_stroke((first.x, first.y), pen(first), at(first.t_ms))
        .map_err(refused)?;
    for s in rest {
        e.extend_stroke((s.x, s.y), pen(s), at(s.t_ms));
    }
    e.end_stroke();
    Ok(())
}

/// A frame of `e`'s drawing as the canvas shows it: `region` (canvas pixels `[x, y, w, h]`) at
/// `zoom`, on a screen of scale factor `scale`, through the app's viewport.
///
/// # Errors
///
/// A message for a frame that is empty or too large.
pub fn frame(
    e: &mut Editor,
    zoom: f32,
    scale: f32,
    region: [f32; 4],
) -> Result<(Pixmap, bool), String> {
    let [x, y, w, h] = region;
    let size = (
        (w * zoom * scale).round() as u32,
        (h * zoom * scale).round() as u32,
    );
    if size.0 == 0 || size.1 == 0 {
        return Err("the region is empty at this zoom".to_owned());
    }
    if size.0 > MAX_FRAME_SIDE
        || size.1 > MAX_FRAME_SIDE
        || u64::from(size.0) * u64::from(size.1) > MAX_FRAME_PIXELS
    {
        return Err(format!(
            "the frame would be {} x {} pixels (at most {MAX_FRAME_SIDE} a side and \
             {MAX_FRAME_PIXELS} in all): render a smaller region or a lower zoom",
            size.0, size.1
        ));
    }
    e.ensure_cache();
    let d = e.drawing();
    let canvas = (d.width as f32, d.height as f32);
    let view = ViewTransform {
        zoom,
        rotation: 0.0,
        pan: (
            (canvas.0 * 0.5 - (x + w * 0.5)) * zoom,
            (canvas.1 * 0.5 - (y + h * 0.5)) * zoom,
        ),
        canvas,
        view: (w * zoom, h * zoom),
    };
    let mut vp = Viewport::default();
    let detail = vp.detail().config().enabled && zoom * scale > 1.0;
    let mut pixmap = vp
        .render(e.cache(), d, e.active(), &view, scale, size, STYLE, false)
        .ok_or_else(|| "the frame could not be allocated".to_owned())?
        .clone();
    // A still view, as the app shows it once the zoom has settled: the tiles at the zoom itself.
    if vp.wants_settle() {
        vp.settle(vp.zoom_bits());
        pixmap = vp
            .render(e.cache(), d, e.active(), &view, scale, size, STYLE, false)
            .ok_or_else(|| "the frame could not be allocated".to_owned())?
            .clone();
    }
    Ok((pixmap, detail && vp.detail().rendered() > 0))
}

impl Session {
    /// A session with no canvas yet.
    pub fn new() -> Self {
        Self {
            editor: None,
            name: None,
            t0: Instant::now(),
            clock: Duration::ZERO,
            carry: None,
            curve: PressureCurve::default(),
            saved: Vec::new(),
        }
    }

    /// The editor, if a canvas exists.
    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    /// The pen pressure curve the strokes that follow are drawn with (the Pen popover's in
    /// the app): linear over the pen's whole range until [`Self::set_pressure_curve`] changes
    /// it.
    pub fn pressure_curve(&self) -> PressureCurve {
        self.curve
    }

    /// Changes the pen pressure curve for the strokes that follow, on this canvas and on every
    /// canvas made or opened after it; strokes already drawn keep their stored pressures. It
    /// needs no canvas and makes none. Returns the curve as it is now.
    pub fn set_pressure_curve(&mut self, opts: &CurveOptions) -> PressureCurve {
        let from = if opts.reset {
            PressureCurve::default()
        } else {
            self.curve
        };
        self.curve = PressureCurve::new(
            opts.firmness.unwrap_or(from.firmness),
            opts.minimum.unwrap_or(from.min),
        )
        .with_top(opts.top.unwrap_or(from.top));
        if let Some(e) = self.editor.as_mut() {
            e.set_pressure_curve(self.curve);
        }
        self.curve
    }

    /// The canvas's name, if `new_canvas` gave one.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn editor_mut(&mut self) -> &mut Editor {
        if self.editor.is_none() {
            self.new_canvas(DEFAULT_CANVAS.0, DEFAULT_CANVAS.1, Rgb8::WHITE, None);
        }
        // Just set above.
        self.editor
            .get_or_insert_with(|| editor_for(Notebook::new(1, 1)))
    }

    /// Starts a new drawing (the brushes, the colour and the pressure curve carry over).
    pub fn new_canvas(&mut self, width: u32, height: u32, background: Rgb8, name: Option<String>) {
        if let Some(e) = &self.editor {
            self.carry = Some(BrushState::of(e));
        }
        let mut d = Drawing::new(width, height);
        d.background = background;
        let mut e = editor_for(Notebook::from_drawing(d));
        if let Some(state) = self.carry {
            state.restore(&mut e);
        }
        e.set_pressure_curve(self.curve);
        self.editor = Some(e);
        self.name = name;
        self.saved.clear();
    }

    /// Changes the brush for the strokes that follow.
    pub fn set_brush(&mut self, opts: &BrushOptions) {
        apply_brush(self.editor_mut(), opts);
    }

    /// Draws one stroke; `brush` changes the brush for this stroke only.
    ///
    /// # Errors
    ///
    /// When the editor refuses the stroke.
    pub fn stroke(
        &mut self,
        samples: &[TimedSample],
        brush: Option<&BrushOptions>,
    ) -> Result<StrokeReport, String> {
        let start = self.t0 + self.clock;
        let e = self.editor_mut();
        let saved = BrushState::of(e);
        if let Some(opts) = brush {
            apply_brush(e, opts);
        }
        let layer = e.active();
        let before = e.drawing().layers.get(layer).map_or(0, |l| l.strokes.len());
        let result = draw_samples(e, samples, start);
        if brush.is_some() {
            saved.restore(e);
        }
        result?;
        let added = e
            .drawing()
            .layers
            .get(layer)
            .map(|l| &l.strokes[before.min(l.strokes.len())..])
            .unwrap_or_default();
        let points: Vec<(f32, f32)> = added
            .iter()
            .flat_map(|s| s.points.iter().map(|p| (p.x, p.y)))
            .collect();
        let bounds = points.first().map(|_| {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in &points {
                x0 = x0.min(*x);
                y0 = y0.min(*y);
                x1 = x1.max(*x);
                y1 = y1.max(*y);
            }
            [x0, y0, x1 - x0, y1 - y0]
        });
        let duration_ms = samples.last().map_or(0.0, |s| s.t_ms);
        self.clock += Duration::from_secs_f64(duration_ms.max(0.0) / 1000.0) + STROKE_GAP;
        Ok(StrokeReport {
            samples: samples.len(),
            stored_points: points.len(),
            duration_ms,
            bounds,
        })
    }

    /// Adds a layer above the active one and makes it active.
    pub fn add_layer(&mut self, name: Option<&str>) -> usize {
        let e = self.editor_mut();
        e.add_layer();
        let index = e.active();
        if let Some(name) = name {
            e.rename_layer(index, name);
        }
        index
    }

    /// Makes layer `index` (0 is the bottom one) the one strokes go to.
    ///
    /// # Errors
    ///
    /// When there is no such layer.
    pub fn select_layer(&mut self, index: usize) -> Result<(), String> {
        let e = self.editor_mut();
        let count = e.drawing().layers.len();
        if index >= count {
            return Err(format!(
                "there is no layer {index}: the layers are 0 (bottom) to {}",
                count - 1
            ));
        }
        e.set_active(index);
        Ok(())
    }

    /// Sets a layer's opacity (the active layer when `index` is `None`).
    ///
    /// # Errors
    ///
    /// When there is no such layer.
    pub fn set_layer_opacity(
        &mut self,
        index: Option<usize>,
        opacity: f32,
    ) -> Result<usize, String> {
        let e = self.editor_mut();
        let index = index.unwrap_or_else(|| e.active());
        let count = e.drawing().layers.len();
        if index >= count {
            return Err(format!(
                "there is no layer {index}: the layers are 0 (bottom) to {}",
                count - 1
            ));
        }
        e.set_layer_opacity(index, opacity);
        Ok(index)
    }

    /// The index of the layer called `name` (the topmost when several share it).
    ///
    /// # Errors
    ///
    /// When no layer has that name.
    pub fn layer_named(&mut self, name: &str) -> Result<usize, String> {
        let e = self.editor_mut();
        let layers = &e.drawing().layers;
        layers
            .iter()
            .rposition(|l| l.name == name.trim())
            .ok_or_else(|| {
                let names: Vec<&str> = layers.iter().map(|l| l.name.as_str()).collect();
                format!("there is no layer named `{name}`: the layers are {names:?} (bottom first)")
            })
    }

    /// Changes layer `index` (the active one when `None`): its name, visibility, opacity and
    /// place in the stack, each one undoable edit. Returns the layer's index afterwards.
    ///
    /// # Errors
    ///
    /// When there is no such layer or `change.move_to` is out of range.
    pub fn set_layer(
        &mut self,
        index: Option<usize>,
        change: &LayerChange,
    ) -> Result<usize, String> {
        let e = self.editor_mut();
        let count = e.drawing().layers.len();
        let index = index.unwrap_or_else(|| e.active());
        let range = |i: usize, what: &str| {
            if i < count {
                Ok(i)
            } else {
                Err(format!(
                    "there is no {what} {i}: the layers are 0 (bottom) to {}",
                    count - 1
                ))
            }
        };
        range(index, "layer")?;
        if let Some(to) = change.move_to {
            range(to, "position")?;
        }
        if let Some(name) = &change.name {
            if name.trim().is_empty() {
                return Err("`name` must not be blank".to_owned());
            }
            e.rename_layer(index, name);
        }
        if let Some(v) = change.visible {
            e.set_visible(index, v);
        }
        if let Some(o) = change.opacity {
            e.set_layer_opacity(index, o);
        }
        let mut index = index;
        if let Some(to) = change.move_to {
            e.move_layer(index, to);
            index = to;
        }
        Ok(index)
    }

    /// Deletes layer `index` (the last remaining layer cannot be deleted).
    ///
    /// # Errors
    ///
    /// When there is no such layer, or it is the only one.
    pub fn delete_layer(&mut self, index: usize) -> Result<(), String> {
        let e = self.editor_mut();
        let count = e.drawing().layers.len();
        if index >= count {
            return Err(format!(
                "there is no layer {index}: the layers are 0 (bottom) to {}",
                count - 1
            ));
        }
        if e.delete_layer(index) {
            Ok(())
        } else {
            Err("the only layer cannot be deleted (use clear)".to_owned())
        }
    }

    /// Fills the area around canvas point `at` on the active layer, like the paint bucket.
    /// `colour` applies to this fill only. Returns whether anything was filled.
    ///
    /// # Errors
    ///
    /// When the active layer is hidden or locked.
    pub fn fill(
        &mut self,
        at: (f32, f32),
        settings: FillSettings,
        colour: Option<Rgb8>,
    ) -> Result<bool, String> {
        let e = self.editor_mut();
        let before = e.color();
        if let Some(c) = colour {
            e.set_rgb(c);
        }
        e.set_fill_tolerance(settings.tolerance);
        e.set_fill_opacity(settings.opacity);
        e.set_fill_sample_all(settings.sample_all);
        let result = e.fill_at(at).map_err(refused);
        if colour.is_some() {
            e.set_color(before);
        }
        result
    }

    /// Opens a saved drawing from `<folder>/.imagination/[<idea>/]<name>/` in place of the
    /// current one (the brushes, the colour and the pressure curve carry over). Saving it
    /// again from this session under the same folder, name and idea replaces it.
    ///
    /// # Errors
    ///
    /// For a missing folder or drawing, a bad name, or a file the app cannot read.
    pub fn open(&mut self, folder: &Path, name: &str, idea: Option<&str>) -> Result<(), String> {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        let name = storage::validate_name(name).map_err(|e| e.to_string())?;
        let idea = idea
            .map(|i| storage::validate_name(i).map_err(|e| e.to_string()))
            .transpose()?;
        let library = Library::new(folder, Arc::new(StdFs));
        let reference = match &idea {
            Some(i) => DrawingRef::in_idea(i.clone(), name.clone()),
            None => DrawingRef::loose(name.clone()),
        };
        let notebook =
            futures_lite::future::block_on(library.load(&reference)).map_err(|e| e.to_string())?;
        if let Some(e) = &self.editor {
            self.carry = Some(BrushState::of(e));
        }
        let mut e = editor_for(notebook);
        if let Some(state) = self.carry {
            state.restore(&mut e);
        }
        e.set_pressure_curve(self.curve);
        self.editor = Some(e);
        self.name = Some(name.clone());
        self.saved.clear();
        self.saved.push(SavedAs {
            folder: std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()),
            asked: name,
            idea,
            reference,
        });
        Ok(())
    }

    /// Undoes up to `steps` edits; returns how many were undone.
    pub fn undo(&mut self, steps: usize) -> usize {
        let e = self.editor_mut();
        (0..steps).take_while(|_| e.undo()).count()
    }

    /// Redoes up to `steps` edits; returns how many were redone.
    pub fn redo(&mut self, steps: usize) -> usize {
        let e = self.editor_mut();
        (0..steps).take_while(|_| e.redo()).count()
    }

    /// Clears the active layer, or the whole page back to one empty layer (one undoable edit).
    pub fn clear(&mut self, layer_only: bool) {
        let e = self.editor_mut();
        let mut nb = e.notebook().clone();
        let (page, active) = (e.page(), e.active());
        if let Some(p) = nb.pages.get_mut(page) {
            if layer_only {
                if let Some(l) = p.drawing.layers.get_mut(active) {
                    l.strokes.clear();
                }
            } else {
                let mut d = Drawing::new(p.drawing.width, p.drawing.height);
                d.background = p.drawing.background;
                p.drawing = d;
            }
        }
        e.replace_notebook(nb);
        if !layer_only {
            e.set_active(0);
        }
    }

    /// Renders the drawing as the canvas shows it.
    ///
    /// # Errors
    ///
    /// For a bad zoom or region, or a frame too large.
    pub fn render(
        &mut self,
        zoom: f32,
        retina: bool,
        region: Option<[f32; 4]>,
        max_side: u32,
    ) -> Result<Rendered, String> {
        if !(MIN_ZOOM..=MAX_ZOOM).contains(&zoom) {
            return Err(format!("zoom must be {MIN_ZOOM} to {MAX_ZOOM}"));
        }
        let e = self.editor_mut();
        let d = e.drawing();
        let region = region.unwrap_or([0.0, 0.0, d.width as f32, d.height as f32]);
        if region.iter().any(|v| !v.is_finite()) || region[2] <= 0.0 || region[3] <= 0.0 {
            return Err("region must be [x, y, width, height] with a positive size".to_owned());
        }
        let scale = if retina { 2.0 } else { 1.0 };
        let (pixmap, detail) = frame(e, zoom, scale, region)?;
        let encoded = crate::png::encode_frame_within(&pixmap, max_side)
            .ok_or_else(|| "the frame could not be encoded".to_owned())?;
        Ok(Rendered {
            png: encoded.full,
            returned_png: encoded.returned,
            size: (pixmap.width(), pixmap.height()),
            returned_size: encoded.returned_size,
            detail,
        })
    }

    /// Writes the drawing into `<folder>/.imagination/` (in `idea` when given) as the app
    /// saves it: `drawing.json` and `preview.png`. Saving again to the same folder and name
    /// replaces the drawing this session saved; another existing drawing of that name is never
    /// replaced (the name gets a number).
    ///
    /// # Errors
    ///
    /// For a missing folder, a bad name or a failed write.
    pub fn save(
        &mut self,
        folder: &Path,
        name: Option<&str>,
        idea: Option<&str>,
    ) -> Result<PathBuf, String> {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        let wanted = name
            .map(str::to_owned)
            .or_else(|| self.name.clone())
            .unwrap_or_else(|| DEFAULT_NAME.to_owned());
        let wanted = storage::validate_name(&wanted).map_err(|e| e.to_string())?;
        let idea = idea
            .map(|i| storage::validate_name(i).map_err(|e| e.to_string()))
            .transpose()?;
        let library = Library::new(folder, Arc::new(StdFs));
        if let Some(idea) = &idea
            && !library.root().join(idea).is_dir()
        {
            futures_lite::future::block_on(library.create_idea(idea)).map_err(|e| e.to_string())?;
        }
        let place = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
        let earlier = self
            .saved
            .iter()
            .find(|s| s.folder == place && s.asked == wanted && s.idea == idea)
            .map(|s| s.reference.clone());
        let reference = if let Some(r) = earlier {
            r
        } else {
            let free = futures_lite::future::block_on(library.free_name(idea.as_deref(), &wanted))
                .map_err(|e| e.to_string())?;
            match &idea {
                Some(i) => DrawingRef::in_idea(i.clone(), free),
                None => DrawingRef::loose(free),
            }
        };
        let e = self.editor_mut();
        e.ensure_cache();
        let json = format::to_json(e.notebook()).into_bytes();
        // The app's thumbnail: the first page, whichever page is open.
        let png = preview::source(e)
            .and_then(preview::Source::render)
            .and_then(|p| preview::encode_png(&p));
        futures_lite::future::block_on(library.save(&reference, json, png))
            .map_err(|e| e.to_string())?;
        let revision = e.revision();
        e.mark_saved(revision);
        let path = library.drawing_dir(&reference).join(storage::DRAWING_FILE);
        if !self
            .saved
            .iter()
            .any(|s| s.reference == reference && s.folder == place)
        {
            self.saved.push(SavedAs {
                folder: place,
                asked: wanted,
                idea,
                reference,
            });
        }
        Ok(path)
    }
}
