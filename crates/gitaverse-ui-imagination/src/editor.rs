//! The canvas editor's state: the notebook and its current page, tools, brush settings,
//! colour, layers, undo history, view transform, layer cache and the stroke being drawn. No
//! GPUI: the view feeds it canvas-space pointer samples and renders what it holds.
//!
//! The editor works on one page at a time ([`Editor::drawing`]); the layer cache holds that
//! page. Every change is an [`Edit`] of the notebook, so there is one undo history for all the
//! pages, and undoing an edit of another page shows that page.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::cache::LayerCache;
use crate::color::{Hsv, RecentColors};
use crate::feel::{PressureCurve, Smoother};
use crate::history::{Applied, Edit, History, PageEdit, Touched};
use crate::keys;
use crate::model::{
    BrushKind, Drawing, Dynamics, Engine, GroupId, Layer, MAX_BRUSH_SIZE, MAX_PAGE_NAME_CHARS,
    MAX_PAGES, MIN_BRUSH_SIZE, Notebook, Page, PageId, PressureDrives, Rgb8, Stroke, StrokePoint,
};
use crate::outline::{self, SpineWalker, StrokeCtx};
use crate::pressure::PenSample;
use crate::raster::{self, BRUSH_DEFAULTS};
use crate::stack::{self, GroupRefused, MergeRefused, StackItem, StackRow};
use crate::steady::{Averaging, Steadier};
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
    /// Smoothing (the stabilizer), 0..=1: 0 is raw, higher steadies more.
    pub smoothing: f32,
    /// What pressure drives, and whether tilt shades.
    pub dynamics: Dynamics,
    /// Tapered start and end (the ink pen's default).
    pub taper: bool,
    /// Classic smoothing (off by default): the stabilizer as it was before the averaging one,
    /// at every smoothing. The stroke follows the pen through [`Smoother`] alone (the jitter
    /// filter, and above a smoothing of 20 the pulled string), and neither the positions nor
    /// the pressures are steadied along the stroke behind the pen ([`crate::steady`]).
    pub classic_smoothing: bool,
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
            classic_smoothing: false,
        }
    }

    /// Every brush's defaults, in [`BrushKind::ALL`] order.
    pub fn defaults() -> [Self; 5] {
        BrushKind::ALL.map(Self::default_for)
    }
}

/// Samples closer than this to the previous stored point (view pixels: what the hand moved on
/// the screen, whatever the zoom) are not stored, unless the stroke turns sharply at them.
const MIN_POINT_DISTANCE: f32 = 0.4;
/// The least distance (canvas pixels) between two stored points at any zoom.
const MIN_POINT_FLOOR: f32 = 0.05;
/// A held-back sample is stored after all when the stroke turns more than this there (the
/// cosine of 60°): the tip of a u or the corner of an n.
const SHARP_TURN_COS: f32 = 0.5;
/// A stroke whose pen stayed within this many view pixels of where it touched down is a tap
/// (however long the pen rested): it leaves one round dot at the touch point.
pub const DOT_DISTANCE: f32 = 2.0;

/// The stroke being drawn.
#[derive(Debug, Clone)]
struct LiveStroke {
    stroke: Stroke,
    /// The mirror image (symmetry), its walker and its arc lengths.
    mirror: Option<(Stroke, SpineWalker, Vec<f32>)>,
    walker: SpineWalker,
    drawn: usize,
    smoother: Smoother,
    last: Instant,
    /// Where the pen touched down (canvas pixels, raw).
    origin: (f32, f32),
    /// The farthest the raw pen went from `origin` (canvas pixels).
    reach: f32,
    /// The strongest pressure seen (after the curve).
    peak: f32,
    /// The last pen state (after the curve).
    pen: PenSample,
    /// The length of the stored path so far (canvas pixels): the last of `arc`.
    length: f32,
    /// Each stored point's pressure (after the curve), as the pen gave it.
    raw: Vec<f32>,
    /// Each stored point's arc length ([`outline::arc_prefix`] of the stored points, kept as
    /// they come and as they are steadied).
    arc: Vec<f32>,
    /// The averaging stabilizer's side of the stroke; `None` at a smoothing of 0 and with
    /// classic smoothing, where the stored points are the pen's own.
    averaged: Option<Averaged>,
    /// The last sample too close to the previous point to be stored: it is stored after all
    /// when the stroke turns sharply there.
    pending: Option<((f32, f32), PenSample)>,
    /// When the stroke started (its press), for [`FIRST_SEGMENT_HOLD`].
    started: Instant,
    /// Samples added after the press.
    extends: u32,
    /// The last pen state (after the curve) whose pressure before the curve was above 0.
    held: Option<PenSample>,
    /// Whether the last sample had no pressure (before the curve): the pen is lifting.
    lifted: bool,
}

/// The averaging stabilizer's side of the stroke being drawn (see [`crate::steady`]).
#[derive(Debug, Clone)]
struct Averaged {
    /// The stroke's points as the pen gave them, at the stored precision: after the pressure
    /// curve, [`Smoother`] (the jitter filter, and above a smoothing of 20 the pulled string)
    /// and the minimum point distance (what classic smoothing stores). `LiveStroke::stroke`
    /// holds their steadied values, point for point.
    pen: Vec<StrokePoint>,
    steadier: Steadier,
    /// The end the stored points were last steadied for, while the pen's points have not
    /// changed since: steadying them for that end again would change nothing.
    fresh: Option<End>,
}

/// What the rounding of the stored points and of the arc lengths may take off a length the
/// stroke is known to have (canvas pixels, and a share of the length; see [`least_lengths`]).
const LENGTH_SLACK: (f32, f32) = (0.05, 2e-5);

/// How long after the press the first segment stays provisional (in the live tail), so that a
/// late first-contact pressure (`PenInput::take_first_pressure`, within
/// [`crate::pressure::FIRST_CONTACT_TIME`] of the press, or
/// [`crate::pressure::FIRST_CONTACT_EVENTS`] events) can still change the first points. A
/// little longer than the pen's window, which runs on the same clock (the events' own times,
/// else when they were handled).
const FIRST_SEGMENT_HOLD: Duration = Duration::from_millis(60);

/// Why a stroke could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeRefused {
    /// The active layer is hidden (or a group it is in).
    LayerHidden,
    /// The active layer is locked.
    LayerLocked,
    /// The tool is not a brush (the eyedropper or the paint bucket).
    NotABrush,
}

/// How a click on a layer or group row changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    /// The item alone (a plain click).
    Replace,
    /// Adds or removes the item (Ctrl or Cmd click).
    Toggle,
    /// The siblings from the last item clicked to this one (Shift click).
    Range,
}

/// Trims a page or group name and cuts it to [`MAX_PAGE_NAME_CHARS`]; `None` when blank.
fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.chars().take(MAX_PAGE_NAME_CHARS).collect())
}

/// Shown if the notebook ever had no page (it is normalized, so it never does).
static NO_PAGE: Drawing = Drawing {
    width: 1,
    height: 1,
    background: Rgb8::WHITE,
    layers: Vec::new(),
    groups: Vec::new(),
};

/// The drawing of page `page` of `nb`.
fn page_of(nb: &Notebook, page: usize) -> &Drawing {
    nb.pages.get(page).map_or(&NO_PAGE, |p| &p.drawing)
}

/// The editor of one drawing (a notebook of pages).
#[derive(Debug)]
pub struct Editor {
    notebook: Notebook,
    page: usize,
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
    /// The selected rows of the layers panel (layers and groups of the current page).
    selection: BTreeSet<StackItem>,
    /// The item a Shift click selects a range from.
    anchor: Option<StackItem>,
    /// The collapsed groups of the layers panel (session only, never saved).
    collapsed: HashSet<(PageId, GroupId)>,
    /// A counter per page, bumped by every edit of that page (the page overview's thumbnails).
    page_revisions: HashMap<PageId, u64>,
    /// The active layer each page had when it was left.
    page_active: HashMap<PageId, usize>,
}

impl Editor {
    /// An editor for `notebook` (normalized first) on its first page, fitted in a view of
    /// `view` logical pixels.
    pub fn new(mut notebook: Notebook, view: (f32, f32)) -> Self {
        notebook.normalize();
        let active = page_of(&notebook, 0).layers.len().saturating_sub(1);
        let mut cache = LayerCache::new(notebook.width(), notebook.height());
        cache.set_active(active);
        let canvas = (dim(notebook.width()), dim(notebook.height()));
        let mut recent = RecentColors::default();
        recent.push(Rgb8::new(0x1d, 0x1d, 0x1f));
        Self {
            notebook,
            page: 0,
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
            selection: BTreeSet::from([StackItem::Layer(active)]),
            anchor: Some(StackItem::Layer(active)),
            collapsed: HashSet::new(),
            page_revisions: HashMap::new(),
            page_active: HashMap::new(),
        }
    }

    /// The current page's canvas.
    pub fn drawing(&self) -> &Drawing {
        page_of(&self.notebook, self.page)
    }

    /// The notebook: every page.
    pub fn notebook(&self) -> &Notebook {
        &self.notebook
    }

    /// The index of the current page.
    pub fn page(&self) -> usize {
        self.page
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

    /// Turns classic smoothing on or off for the current brush: the stabilizer as it was before
    /// the averaging one ([`BrushSettings::classic_smoothing`]), or, off, the averaging one.
    pub fn set_classic_smoothing(&mut self, on: bool) {
        let b = self.current_brush();
        self.brushes[b.index()].classic_smoothing = on;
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

    /// Sets the pen pressure curve (each of its values clamped to its range).
    pub fn set_pressure_curve(&mut self, curve: PressureCurve) {
        self.curve = PressureCurve::new(curve.firmness, curve.min).with_top(curve.top);
    }

    /// The diameter in canvas pixels the current brush draws at `pressure` (before the curve:
    /// the curve is applied here), for the hover outline.
    pub fn brush_diameter(&self, pressure: f32) -> f32 {
        let b = self.current_brush();
        let s = self.brushes[b.index()];
        raster::BrushParams::new(b, s.size)
            .with_dynamics(Dynamics {
                engine: Engine::CURRENT,
                ..s.dynamics
            })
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
        self.cache.ensure(page_of(&self.notebook, self.page));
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
        let before = self.page_id();
        let applied = edit.apply(&mut self.notebook);
        self.history.push(edit);
        self.after(applied, before);
    }

    /// Applies `edit` to the current page and records it.
    fn edit_page(&mut self, edit: PageEdit) {
        self.edit(Edit::Page {
            page: self.page,
            edit,
        });
    }

    /// The current page's id.
    fn page_id(&self) -> Option<PageId> {
        self.notebook.pages.get(self.page).map(|p| p.id)
    }

    /// The active layer to show on page `index` (the one it had when it was left, else its
    /// top layer).
    fn remembered_active(&self, index: usize) -> usize {
        let Some(page) = self.notebook.pages.get(index) else {
            return 0;
        };
        let top = page.drawing.layers.len().saturating_sub(1);
        self.page_active.get(&page.id).map_or(top, |&a| a.min(top))
    }

    /// After an edit that was made while page `before` was current.
    fn after(&mut self, applied: Applied, before: Option<PageId>) {
        let last_page = self.notebook.pages.len().saturating_sub(1);
        if let Some(p) = applied.page
            && p != self.page
        {
            // The edit was on another page: show it.
            self.page = p.min(last_page);
            self.cache.invalidate_all();
        }
        if applied.touched == Touched::Pages {
            self.page = self.page.min(last_page);
        }
        // Count the edit against the page it touched (every page for a whole notebook).
        match applied.page.and_then(|p| self.notebook.pages.get(p)) {
            Some(page) => *self.page_revisions.entry(page.id).or_default() += 1,
            None => {
                for page in &self.notebook.pages {
                    *self.page_revisions.entry(page.id).or_default() += 1;
                }
            }
        }
        if self.page_id() != before {
            // Another page is shown: it gets back its own active layer and selection.
            if let Some(old) = before {
                self.page_active.insert(old, self.active);
            }
            self.active = self.remembered_active(self.page);
            self.reset_selection();
        }
        let d = page_of(&self.notebook, self.page);
        self.active = self.active.min(d.layers.len().saturating_sub(1));
        if self.cache.size() != (d.width, d.height) {
            // A restored version of another canvas size: new buffers of its size.
            self.cache = LayerCache::new(d.width, d.height);
            self.view.canvas = (dim(d.width), dim(d.height));
        }
        self.cache.set_active(self.active);
        self.cache.invalidate(applied.touched);
        self.drop_stale_selection();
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
        self.can_paint()?;
        self.cancel_stroke();
        self.ensure_cache();
        let settings = self.brush_settings(brush);
        let mut stroke = Stroke {
            brush,
            color: self.color.to_rgb(),
            size: settings.size,
            opacity: settings.opacity,
            points: Vec::with_capacity(256),
            fill: None,
            // New strokes always get the current engine, whatever a preset carried.
            dynamics: Some(Dynamics {
                engine: Engine::CURRENT,
                taper: settings.taper,
                ..settings.dynamics
            }),
        };
        // The size and opacity as they will be stored, so the live stroke is the committed one.
        stroke.quantize();
        let mirror = self
            .symmetry
            .then(|| (stroke.clone(), SpineWalker::new(), Vec::with_capacity(256)));
        self.cache.begin_live(raster::LiveStyle {
            opacity: stroke.opacity,
            eraser: brush == BrushKind::Eraser,
            color: stroke.color,
            mode: raster::BrushParams::of(&stroke).mode(),
        });
        // Both stabilizers follow the pen with the same `Smoother` (the jitter filter, and
        // above a smoothing of 20 the pulled string); the averaging one then steadies what it
        // gives along the stroke, classic smoothing stores it as it is. At a smoothing of 0
        // (or too little for any point to move) the pen's points are stored as they come.
        let averaging = if settings.classic_smoothing {
            None
        } else {
            Averaging::for_smoothing(settings.smoothing)
        };
        let mut smoother = Smoother::new(settings.smoothing, self.view.zoom);
        smoother.push(p, 0.0);
        let raw_pressure = pen.pressure;
        let pen = self.curved(pen);
        self.live = Some(LiveStroke {
            stroke,
            mirror,
            walker: SpineWalker::new(),
            drawn: 0,
            smoother,
            last: now,
            origin: p,
            reach: 0.0,
            peak: pen.pressure,
            pen,
            length: 0.0,
            raw: Vec::with_capacity(256),
            arc: Vec::with_capacity(256),
            averaged: averaging.map(|rule| Averaged {
                pen: Vec::with_capacity(256),
                steadier: Steadier::new(rule, self.view.zoom),
                fresh: None,
            }),
            pending: None,
            started: now,
            extends: 0,
            held: (raw_pressure > 0.0).then_some(pen),
            lifted: raw_pressure <= 0.0,
        });
        self.push_point(p, pen);
        self.refresh_live();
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
    ///
    /// A sample closer than [`MIN_POINT_DISTANCE`] view pixels to the last stored point is held
    /// back, and stored after all if the stroke turns more than 60° at it (so the tips of
    /// small letters are not cut off); otherwise the next sample replaces it. While the stroke
    /// has only its first point, a held-back sample gives that point its pressure (pressing
    /// harder in place shows, as in Xournal++, and the stroke leaves with the pressure the pen
    /// has when it moves off).
    pub fn extend_stroke(&mut self, p: (f32, f32), pen: PenSample, now: Instant) {
        self.store_sample(p, pen, now);
        self.refresh_live();
    }

    /// Stores what `extend_stroke` keeps of a sample.
    fn store_sample(&mut self, p: (f32, f32), pen: PenSample, now: Instant) {
        let min_step = (MIN_POINT_DISTANCE / self.view.zoom.max(1e-3)).max(MIN_POINT_FLOOR);
        let curve = self.curve;
        let axis = self.drawing().symmetry_axis();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let dt = now.saturating_duration_since(live.last).as_secs_f32();
        live.last = now;
        live.extends = live.extends.saturating_add(1);
        live.reach = live
            .reach
            .max((p.0 - live.origin.0).hypot(p.1 - live.origin.1));
        let smoothed = live.smoother.push(p, dt);
        let raw_pressure = pen.pressure;
        let mut pen = PenSample {
            pressure: curve.apply(pen.pressure),
            tilt: pen.tilt,
        };
        live.lifted = raw_pressure <= 0.0;
        match live.held {
            // A pen-up sample at 0 is stored (or held back) with the last pressure the pen
            // had, wherever it lands: the stroke does not dip before its end.
            Some(held) if live.lifted => pen = held,
            _ if !live.lifted => live.held = Some(pen),
            _ => {}
        }
        live.peak = live.peak.max(pen.pressure);
        live.pen = pen;
        // Which samples are kept is decided on the pen's own points, so it does not depend
        // on what the stabilizer makes of them.
        let points = pen_points(live);
        let at = |i: usize| points.get(i).map(|q| (q.x, q.y));
        let last = points.len().checked_sub(1).and_then(at);
        let before = points.len().checked_sub(2).and_then(at);
        let near = last.is_some_and(|l| dist(l, smoothed) < min_step);
        // While the pen rests on its first point, the point follows the press: it leaves with
        // the pressure the pen has when it moves off, not the strongest it had (a slow start
        // does not begin with a blob). A tap's dot keeps the strongest (`tap_dot`).
        if near && !live.lifted && live.stroke.points.len() == 1 && live.drawn == 0 {
            set_point_pressure(live, 0, pen.pressure, pen.tilt, axis);
        }
        // The turn is judged once the stroke has moved on from the held-back sample by a
        // quarter of the step (shorter moves have no reliable direction).
        let arm = min_step * 0.25;
        let mut turn = None;
        if let Some((q, qpen)) = live.pending.take() {
            if near && dist(q, smoothed) < arm {
                live.pending = Some((q, qpen));
                return;
            }
            if let Some(l) = last
                && dist(l, q) >= MIN_POINT_FLOOR
            {
                let into = if dist(l, q) >= arm {
                    Some((q.0 - l.0, q.1 - l.1))
                } else {
                    before.map(|b| (l.0 - b.0, l.1 - b.1))
                };
                let out = (smoothed.0 - q.0, smoothed.1 - q.1);
                if into.is_some_and(|d| cos_between(d, out) < SHARP_TURN_COS) {
                    turn = Some((q, qpen));
                }
            }
        }
        if near {
            live.pending = Some((smoothed, pen));
        }
        if let Some((q, qpen)) = turn {
            self.push_point(q, qpen);
        }
        if !near {
            self.push_point(smoothed, pen);
        }
    }

    /// The pen's last raw position in the stroke being drawn (canvas pixels).
    pub fn last_raw_point(&self) -> Option<(f32, f32)> {
        self.live.as_ref().and_then(|l| l.smoother.last_raw())
    }

    /// Gives the stroke's first point the pen state `pen` (before the curve): the first
    /// hardware sample with pressure, when the press itself had none (see
    /// `PenInput::take_first_pressure`). The points right after it that the pen gave less
    /// pressure (they matched hovering samples too) are raised to it; the first point with as
    /// much or more ends the run. Those are the pen's own points: with the averaging
    /// stabilizer the stored points are then steadied from them again, so the first point
    /// gets the pressure itself (an end of the stroke is never moved) and the ones after it
    /// the steadied pressures around them, settled or not.
    ///
    /// Nothing changes once the first segment is drawn for good. That waits at least
    /// [`FIRST_SEGMENT_HOLD`] after the press, longer than the pen's window for a late first
    /// contact. With the averaging stabilizer it also waits until the points the segment
    /// reads are settled (30.5 view pixels behind the pen from a smoothing of 20 on), so
    /// there a correction is taken later in a stroke than with classic smoothing. The pen
    /// gives one only within [`crate::pressure::FIRST_CONTACT_EVENTS`] events or
    /// [`crate::pressure::FIRST_CONTACT_TIME`] of the press, so in practice both take the
    /// same corrections.
    pub fn correct_first_pressure(&mut self, pen: PenSample) {
        self.correct_first_point(pen);
        self.refresh_live();
    }

    fn correct_first_point(&mut self, pen: PenSample) {
        let pressure = self.curve.apply(pen.pressure);
        let axis = self.drawing().symmetry_axis();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        // The first segment is not final while it is held, so it is not drawn yet.
        if live.drawn > 0 || live.stroke.points.is_empty() {
            return;
        }
        set_point_pressure(live, 0, pressure, pen.tilt, axis);
        let mut k = 1;
        while live.raw.get(k).is_some_and(|r| *r < pressure) {
            set_point_pressure(live, k, pressure, pen.tilt, axis);
            k += 1;
        }
        live.peak = live
            .raw
            .iter()
            .copied()
            .fold(pressure.max(live.pen.pressure), f32::max);
        if live.held.is_none() {
            live.held = Some(PenSample {
                pressure,
                tilt: pen.tilt,
            });
        }
    }

    fn push_point(&mut self, p: (f32, f32), pen: PenSample) {
        let axis = self.drawing().symmetry_axis();
        if let Some(live) = self.live.as_mut() {
            push_point_to(live, p, pen, axis);
        }
    }

    /// Brings the display of the stroke being drawn up to date after new input.
    ///
    /// With the averaging stabilizer the points that are not settled first get the values
    /// they have for a stroke that ends where the pen is now ([`resteady`]).
    ///
    /// Segment `i` (points `i` to `i + 1`) is final, and drawn into the live state for good,
    /// once none of the points its curve reads ([`crate::smoothing::REACH`]) is the last stored
    /// one (whose pressure lifting the pen may still change) or one the stabilizer may still
    /// move (all of them are settled), the brush's law says its pixels can no longer change
    /// as the stroke grows ([`raster::BrushParams::settled`]: out of reach of the tapers and
    /// the airbrush's dwell), the stroke is no longer a tap and the press's pressure can no
    /// longer be corrected. Everything after the last final segment is drawn each time into a
    /// provisional tail, as the stroke would be committed if the pen lifted now (finished to
    /// the pen's raw position, with its end taper, or as the tap's dot), so the stroke shows
    /// up to the pen and lifting it changes nothing.
    fn refresh_live(&mut self) {
        let zoom = self.view.zoom.max(1e-3);
        let axis = self.drawing().symmetry_axis();
        let (width, height) = self.cache.size();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let n = live.stroke.points.len();
        if n == 0 {
            return;
        }
        let tap = live.reach * zoom < DOT_DISTANCE;
        // While the press's pressure can still be corrected, the first segment waits, and no
        // point is settled.
        let held = n < 4
            || live.extends <= crate::pressure::FIRST_CONTACT_EVENTS
            || live.last.saturating_duration_since(live.started) <= FIRST_SEGMENT_HOLD;
        let end = live_end(live);
        resteady(live, end, axis, !(live.drawn == 0 && held));
        let law = raster::BrushParams::of(&live.stroke);
        let (fixed, total, mirror_total) = least_lengths(live);
        loop {
            let i = live.drawn;
            let first_open = i == 0 && held;
            // The points the segment's curve reads end before this one.
            let reads = i + crate::smoothing::REACH.1 + 1;
            if tap || first_open || reads >= n || reads > fixed {
                break;
            }
            let settled = law.settled(live.arc[i], live.arc[i + 1], total)
                && live
                    .mirror
                    .as_ref()
                    .is_none_or(|(_, _, arc)| law.settled(arc[i], arc[i + 1], mirror_total));
            if !settled {
                break;
            }
            Self::draw_live_segment(&mut self.cache, live, i);
            live.drawn += 1;
        }
        let tail = Self::live_tail(
            live,
            self.cache.live_scratch(),
            tap,
            end,
            axis,
            width,
            height,
        );
        // What lifting the pen now would commit, for the screen-resolution view: the same
        // finishing as `end_stroke`, on a copy (only while a frame draws from it: the copy
        // costs time that grows with the stroke).
        let committed = if self.cache.wants_live_strokes() {
            finish(&mut live.clone(), zoom, axis)
        } else {
            Vec::new()
        };
        // With the averaging stabilizer the points that are not settled still move.
        let fixed = if live.averaged.is_some() {
            fixed
        } else {
            usize::MAX
        };
        self.cache.set_live_tail(tail);
        self.cache.set_live_strokes(committed, fixed);
    }

    /// The provisional tail of the stroke being drawn (see [`Editor::refresh_live`]).
    fn live_tail(
        live: &LiveStroke,
        scratch: Option<&tiny_skia::Pixmap>,
        tap: bool,
        end: End,
        axis: f32,
        width: u32,
        height: u32,
    ) -> Option<raster::LiveTail> {
        let law = raster::BrushParams::of(&live.stroke);
        let size = live.stroke.size;
        if tap {
            let dot = [tap_dot(live)];
            let mirror = live.mirror.as_ref().map(|_| [mirrored(dot[0], axis)]);
            let arc = [0.0];
            let mut parts = vec![tail_part(
                law,
                live_ctx(&dot, &arc, false),
                SpineWalker::new(),
                0..1,
            )];
            if let Some(m) = &mirror {
                parts.push(tail_part(
                    law,
                    live_ctx(m, &arc, false),
                    SpineWalker::new(),
                    0..1,
                ));
            }
            return raster::draw_tail(&parts, scratch, width, height);
        }
        // Finished to the pen's raw position, as `end_stroke` does (`end`).
        let (points, arc) = finished(&live.stroke.points, &live.arc, end);
        let mirror = live.mirror.as_ref().map(|(m, w, marc)| {
            let mend = match end {
                End::Append(p) => End::Append(mirrored(p, axis)),
                other => other,
            };
            let (p, a) = finished(&m.points, marc, mend);
            (p, a, *w)
        });
        let segments = live.drawn..(points.len() - 1).max(live.drawn + 1);
        let mut parts = vec![tail_part(
            law,
            live_ctx(&points, &arc, outline::closes(&points, size)),
            live.walker,
            segments.clone(),
        )];
        if let Some((m, a, w)) = &mirror {
            parts.push(tail_part(
                law,
                live_ctx(m, a, outline::closes(m, size)),
                *w,
                segments,
            ));
        }
        raster::draw_tail(&parts, scratch, width, height)
    }

    fn draw_live_segment(cache: &mut LayerCache, live: &mut LiveStroke, i: usize) {
        let Some(scratch) = cache.live_mut() else {
            return;
        };
        // A settled segment is out of reach of the end taper, so whether the stroke will
        // close does not change its pixels.
        let main = &live.stroke;
        let mut touched = raster::draw_segment(
            scratch,
            &mut live.walker,
            raster::BrushParams::of(main),
            &live_ctx(&main.points, &live.arc, false),
            i,
        );
        if let Some((mirror, walker, arc)) = live.mirror.as_mut() {
            let more = raster::draw_segment(
                scratch,
                walker,
                raster::BrushParams::of(mirror),
                &live_ctx(&mirror.points, arc, false),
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
    /// round dot ([`DOT_DISTANCE`]).
    pub fn end_stroke(&mut self) {
        let zoom = self.view.zoom.max(1e-3);
        let axis = self.drawing().symmetry_axis();
        let Some(mut live) = self.live.take() else {
            return;
        };
        let strokes = finish(&mut live, zoom, axis);
        let Some(first) = strokes.first() else {
            self.cache.end_live();
            return;
        };
        if first.brush != BrushKind::Eraser {
            self.recent.push(first.color);
        }
        self.commit_strokes(&strokes);
        self.cache.end_live();
    }

    /// Records `strokes` on the active layer and draws them onto its buffer (no
    /// re-rasterization).
    fn commit_strokes(&mut self, strokes: &[Stroke]) {
        let edit = Edit::Page {
            page: self.page,
            edit: PageEdit::AddStrokes {
                layer: self.active,
                strokes: strokes.to_vec(),
            },
        };
        edit.apply(&mut self.notebook);
        self.history.push(edit);
        self.cache.add_strokes(strokes);
        if let Some(id) = self.page_id() {
            *self.page_revisions.entry(id).or_default() += 1;
        }
        self.revision += 1;
    }

    /// Whether strokes and fills can go to the active layer.
    fn can_paint(&self) -> Result<(), StrokeRefused> {
        let d = self.drawing();
        if !d.layer_effect(self.active).visible {
            return Err(StrokeRefused::LayerHidden);
        }
        if d.layers.get(self.active).is_some_and(|l| l.locked) {
            return Err(StrokeRefused::LayerLocked);
        }
        Ok(())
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
    /// [`StrokeRefused::LayerHidden`] when the active layer is hidden,
    /// [`StrokeRefused::LayerLocked`] when it is locked.
    pub fn fill_at(&mut self, p: (f32, f32)) -> Result<bool, StrokeRefused> {
        self.can_paint()?;
        let (w, h) = (dim(self.drawing().width), dim(self.drawing().height));
        if p.0 < 0.0 || p.1 < 0.0 || p.0 >= w || p.1 >= h {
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
            self.cache.flatten_full(self.drawing()).and_then(|all| {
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
        self.commit_strokes(&[stroke]);
        Ok(true)
    }

    /// Replaces the whole notebook with `notebook` (a version restored from the history): one
    /// undoable edit, saved like any other.
    pub fn replace_notebook(&mut self, notebook: Notebook) {
        let mut notebook = notebook;
        notebook.normalize();
        if notebook == self.notebook {
            return;
        }
        self.cancel_stroke();
        let before = Box::new(self.notebook.clone());
        self.edit(Edit::Replace {
            before,
            after: Box::new(notebook),
        });
    }

    // ---------------------------------------------------------------- history

    /// Undoes the last edit.
    pub fn undo(&mut self) -> bool {
        self.cancel_stroke();
        let before = self.page_id();
        match self.history.undo(&mut self.notebook) {
            Some(t) => {
                self.after(t, before);
                self.reset_selection();
                true
            }
            None => false,
        }
    }

    /// Redoes the last undone edit.
    pub fn redo(&mut self) -> bool {
        self.cancel_stroke();
        let before = self.page_id();
        match self.history.redo(&mut self.notebook) {
            Some(t) => {
                self.after(t, before);
                self.reset_selection();
                true
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- layers

    /// Makes layer `index` the one strokes go to.
    pub fn set_active(&mut self, index: usize) {
        if index >= self.drawing().layers.len() {
            return;
        }
        if index != self.active {
            self.cancel_stroke();
            self.active = index;
            self.cache.set_active(index);
        }
        self.reset_selection();
    }

    /// Adds a layer above the active one, in the active layer's group, and makes it active.
    pub fn add_layer(&mut self) {
        self.cancel_stroke();
        let d = self.drawing();
        let index = (self.active + 1).min(d.layers.len());
        let mut layer = Layer::new(d.next_layer_name());
        layer.group = d.layers.get(self.active).and_then(|l| l.group);
        self.active = index;
        self.edit_page(PageEdit::AddLayer { index, layer });
        self.reset_selection();
    }

    /// Deletes layer `index` and the groups that leaves empty (the last remaining layer cannot
    /// be deleted).
    pub fn delete_layer(&mut self, index: usize) -> bool {
        let Some(edit) = stack::delete_layer(self.drawing(), index) else {
            return false;
        };
        self.cancel_stroke();
        if index < self.active || (index == self.active && self.active > 0) {
            self.active -= 1;
        }
        self.edit_page(edit);
        self.reset_selection();
        true
    }

    /// Shows or hides layer `index`.
    pub fn set_visible(&mut self, index: usize, visible: bool) {
        if self
            .drawing()
            .layers
            .get(index)
            .is_some_and(|l| l.visible != visible)
        {
            if index == self.active {
                self.cancel_stroke();
            }
            self.edit_page(PageEdit::LayerVisible { index, visible });
        }
    }

    /// Moves layer `from` to position `to` (0 is the bottom).
    pub fn move_layer(&mut self, from: usize, to: usize) {
        let n = self.drawing().layers.len();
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
        self.edit_page(PageEdit::MoveLayer { from, to });
        self.reset_selection();
    }

    /// Renames layer `index` (blank names are ignored).
    pub fn rename_layer(&mut self, index: usize, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(before) = self.drawing().layers.get(index).map(|l| l.name.clone())
            && before != name
        {
            self.edit_page(PageEdit::RenameLayer {
                index,
                before,
                after: name.to_owned(),
            });
        }
    }

    /// Sets layer `index`'s opacity (consecutive changes are one undo step).
    pub fn set_layer_opacity(&mut self, index: usize, opacity: f32) {
        let opacity = crate::model::quantize(opacity.clamp(0.0, 1.0), crate::model::UNIT_DECIMALS);
        if let Some(before) = self.drawing().layers.get(index).map(|l| l.opacity)
            && (before - opacity).abs() > f32::EPSILON
        {
            self.edit_page(PageEdit::LayerOpacity {
                index,
                before,
                after: opacity,
            });
        }
    }

    /// Locks or unlocks layer `index` (a locked layer takes no strokes or fills).
    pub fn set_locked(&mut self, index: usize, locked: bool) {
        if self
            .drawing()
            .layers
            .get(index)
            .is_some_and(|l| l.locked != locked)
        {
            if index == self.active {
                self.cancel_stroke();
            }
            self.edit_page(PageEdit::LayerLocked { index, locked });
        }
    }

    // ---------------------------------------------------------------- pages

    /// The number of pages.
    pub fn page_count(&self) -> usize {
        self.notebook.pages.len()
    }

    /// A counter of the edits of page `index` (0 for a page never edited).
    pub fn page_revision(&self, index: usize) -> u64 {
        self.notebook
            .pages
            .get(index)
            .and_then(|p| self.page_revisions.get(&p.id))
            .copied()
            .unwrap_or(0)
    }

    /// Shows page `index` (it keeps the active layer each page had); `false` when it is the
    /// current page or does not exist.
    pub fn set_page(&mut self, index: usize) -> bool {
        if index >= self.notebook.pages.len() || index == self.page {
            return false;
        }
        self.cancel_stroke();
        if let Some(id) = self.page_id() {
            self.page_active.insert(id, self.active);
        }
        self.page = index;
        self.active = self.remembered_active(index);
        self.cache.invalidate_all();
        self.cache.set_active(self.active);
        self.reset_selection();
        true
    }

    /// Shows the next page.
    pub fn next_page(&mut self) -> bool {
        self.set_page(self.page + 1)
    }

    /// Shows the previous page.
    pub fn previous_page(&mut self) -> bool {
        match self.page.checked_sub(1) {
            Some(p) => self.set_page(p),
            None => false,
        }
    }

    /// Adds a blank page after the current one and shows it; returns the current page (the
    /// same one when the notebook already has [`MAX_PAGES`] pages).
    pub fn add_page(&mut self) -> usize {
        if self.notebook.pages.len() >= MAX_PAGES {
            return self.page;
        }
        self.cancel_stroke();
        let page = self.notebook.blank_page();
        self.edit(Edit::AddPage {
            index: self.page + 1,
            page: Box::new(page),
        });
        self.page
    }

    /// Duplicates page `index` (named `<name> copy`) just after it and shows the copy.
    pub fn duplicate_page(&mut self, index: usize) -> Option<usize> {
        if self.notebook.pages.len() >= MAX_PAGES {
            return None;
        }
        let page = self.notebook.duplicate_page(index)?;
        self.cancel_stroke();
        self.edit(Edit::AddPage {
            index: index + 1,
            page: Box::new(page),
        });
        Some(self.page)
    }

    /// Renames page `index` (trimmed, cut to [`MAX_PAGE_NAME_CHARS`]; blank names are
    /// ignored).
    pub fn rename_page(&mut self, index: usize, name: &str) -> bool {
        let Some(after) = clean_name(name) else {
            return false;
        };
        let Some(before) = self.notebook.pages.get(index).map(|p| p.name.clone()) else {
            return false;
        };
        if before == after {
            return false;
        }
        self.edit(Edit::RenamePage {
            index,
            before,
            after,
        });
        true
    }

    /// Moves page `from` to position `to`; the moved page is shown.
    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        let n = self.notebook.pages.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        self.cancel_stroke();
        self.edit(Edit::MovePage { from, to });
        true
    }

    /// Deletes page `index` with its layers (undoable); `false` for the only page. The page
    /// shown stays the same, or, when it was the deleted one, the page that takes its place.
    pub fn delete_page(&mut self, index: usize) -> bool {
        let n = self.notebook.pages.len();
        let Some(page) = self.notebook.pages.get(index).cloned().filter(|_| n > 1) else {
            return false;
        };
        self.cancel_stroke();
        let target = match index.cmp(&self.page) {
            std::cmp::Ordering::Less => self.page - 1,
            std::cmp::Ordering::Equal => index.min(n - 2),
            std::cmp::Ordering::Greater => self.page,
        };
        self.edit(Edit::DeletePage {
            index,
            page: Box::new(page),
        });
        self.set_page(target);
        true
    }

    /// Replaces page `index` with `page` ("Restore this page"); `false` when its canvas size
    /// differs from the notebook's or nothing changes.
    pub fn replace_page(&mut self, index: usize, page: Page) -> bool {
        let mut page = page;
        if page.drawing.width != self.notebook.width()
            || page.drawing.height != self.notebook.height()
        {
            return false;
        }
        let Some(before) = self.notebook.pages.get(index).cloned() else {
            return false;
        };
        page.drawing.background = self.notebook.background();
        if page.drawing.layers.is_empty() {
            page.drawing.layers.push(Layer::new("Layer 1"));
        }
        page.drawing.normalize_groups();
        if page == before {
            return false;
        }
        self.cancel_stroke();
        self.edit(Edit::ReplacePage {
            index,
            before: Box::new(before),
            after: Box::new(page),
        });
        true
    }

    // ---------------------------------------------------------------- selection and groups

    /// The selected rows of the layers panel.
    pub fn selection(&self) -> &BTreeSet<StackItem> {
        &self.selection
    }

    /// The selection back to the active layer alone.
    fn reset_selection(&mut self) {
        self.selection = BTreeSet::from([StackItem::Layer(self.active)]);
        self.anchor = Some(StackItem::Layer(self.active));
    }

    /// Drops selected items that are gone (after an edit).
    fn drop_stale_selection(&mut self) {
        let d = page_of(&self.notebook, self.page);
        let exists = |it: &StackItem| match *it {
            StackItem::Layer(i) => i < d.layers.len(),
            StackItem::Group(id) => d.group(id).is_some(),
        };
        self.selection.retain(exists);
        if self.anchor.is_some_and(|a| !exists(&a)) {
            self.anchor = None;
        }
        if self.selection.is_empty() {
            self.reset_selection();
        }
    }

    /// The direct parent of `item` on the current page.
    fn parent_of(&self, item: StackItem) -> Option<GroupId> {
        let d = self.drawing();
        match item {
            StackItem::Layer(i) => d.layers.get(i).and_then(|l| l.group),
            StackItem::Group(id) => d.group(id).and_then(|g| g.parent),
        }
    }

    /// Selects `item`: alone, toggled, or the siblings from the last item clicked to it.
    /// Selecting a layer makes it active (strokes always go to a layer); selecting a group
    /// leaves the active layer as it is.
    pub fn select(&mut self, item: StackItem, mode: SelectMode) {
        let d = self.drawing();
        let exists = match item {
            StackItem::Layer(i) => i < d.layers.len(),
            StackItem::Group(id) => d.group(id).is_some(),
        };
        if !exists {
            return;
        }
        match mode {
            SelectMode::Replace => {
                self.selection = BTreeSet::from([item]);
                self.anchor = Some(item);
            }
            SelectMode::Toggle => {
                if self.selection.contains(&item) {
                    if self.selection.len() > 1 {
                        self.selection.remove(&item);
                    }
                    return;
                }
                self.selection.insert(item);
                self.anchor = Some(item);
            }
            SelectMode::Range => {
                let anchor = self.anchor.unwrap_or(item);
                let parent = self.parent_of(item);
                if self.parent_of(anchor) == parent {
                    let siblings = self.drawing().children(parent);
                    let at = |x: StackItem| siblings.iter().position(|&s| s == x);
                    if let (Some(a), Some(b)) = (at(anchor), at(item)) {
                        let (lo, hi) = (a.min(b), a.max(b));
                        self.selection = siblings[lo..=hi].iter().copied().collect();
                    } else {
                        self.selection = BTreeSet::from([item]);
                    }
                } else {
                    self.selection = BTreeSet::from([item]);
                    self.anchor = Some(item);
                }
            }
        }
        if let StackItem::Layer(i) = item
            && i != self.active
        {
            self.cancel_stroke();
            self.active = i;
            self.cache.set_active(i);
        }
    }

    /// The selected group when exactly one group is selected.
    pub fn selected_group(&self) -> Option<GroupId> {
        match self.selection.iter().collect::<Vec<_>>().as_slice() {
            [StackItem::Group(id)] => Some(*id),
            _ => None,
        }
    }

    /// Applies a planner's edit of the current page: the active layer becomes `active`, or
    /// follows its layer through the edit; the selection goes back to the active layer.
    fn apply_plan(&mut self, edit: PageEdit, active: Option<usize>) {
        self.cancel_stroke();
        let len = self.drawing().layers.len();
        let followed = stack::track_index(&edit, self.active);
        self.active = active.or(followed).unwrap_or_else(|| self.active.min(len));
        self.edit_page(edit);
        self.reset_selection();
    }

    /// Duplicates layer `index` just above it; the copy becomes active.
    pub fn duplicate_layer(&mut self, index: usize) -> bool {
        let Some((edit, copy)) = stack::duplicate_layer(self.drawing(), index) else {
            return false;
        };
        self.apply_plan(edit, Some(copy));
        true
    }

    /// Moves layer `index` one step up the group tree (see [`stack::move_layer_up`]).
    pub fn move_layer_up(&mut self, index: usize) -> bool {
        let Some((edit, to)) = stack::move_layer_up(self.drawing(), index) else {
            return false;
        };
        let active = (index == self.active).then_some(to);
        self.apply_plan(edit, active);
        true
    }

    /// Moves layer `index` one step down the group tree.
    pub fn move_layer_down(&mut self, index: usize) -> bool {
        let Some((edit, to)) = stack::move_layer_down(self.drawing(), index) else {
            return false;
        };
        let active = (index == self.active).then_some(to);
        self.apply_plan(edit, active);
        true
    }

    /// Merges layer `index` into the layer below it, which becomes active.
    ///
    /// # Errors
    ///
    /// The [`MergeRefused`] reason.
    pub fn merge_down(&mut self, index: usize) -> Result<(), MergeRefused> {
        let edit = stack::merge_down(self.drawing(), index)?;
        self.apply_plan(edit, Some(index - 1));
        Ok(())
    }

    /// Groups the selected layers and groups; the new group is left selected.
    ///
    /// # Errors
    ///
    /// The [`GroupRefused`] reason.
    pub fn group_selection(&mut self) -> Result<GroupId, GroupRefused> {
        let items: Vec<StackItem> = self.selection.iter().copied().collect();
        let (edit, id) = stack::group_items(self.drawing(), &items)?;
        self.apply_plan(edit, None);
        self.selection = BTreeSet::from([StackItem::Group(id)]);
        self.anchor = Some(StackItem::Group(id));
        Ok(id)
    }

    /// Separates group `id`: its contents move to its parent, in place.
    pub fn ungroup(&mut self, id: GroupId) -> bool {
        let Some(edit) = stack::ungroup(self.drawing(), id) else {
            return false;
        };
        self.apply_plan(edit, None);
        true
    }

    /// Deletes group `id` with its layers; `false` when that would leave no layer.
    pub fn delete_group(&mut self, id: GroupId) -> bool {
        let Some(edit) = stack::delete_group(self.drawing(), id) else {
            return false;
        };
        let start = self.drawing().group_range(id).map_or(0, |r| r.start);
        let fallback = start.saturating_sub(1);
        let followed = stack::track_index(&edit, self.active).unwrap_or(fallback);
        self.apply_plan(edit, Some(followed));
        true
    }

    /// Duplicates group `id` with its contents just above it.
    pub fn duplicate_group(&mut self, id: GroupId) -> bool {
        let Some((edit, _)) = stack::duplicate_group(self.drawing(), id) else {
            return false;
        };
        self.apply_plan(edit, None);
        true
    }

    /// Renames group `id` (trimmed, cut to [`MAX_PAGE_NAME_CHARS`]; blank names are ignored).
    pub fn rename_group(&mut self, id: GroupId, name: &str) {
        let Some(after) = clean_name(name) else {
            return;
        };
        if let Some(before) = self.drawing().group(id).map(|g| g.name.clone())
            && before != after
        {
            self.edit_page(PageEdit::RenameGroup { id, before, after });
        }
    }

    /// Shows or hides group `id` (and so its contents).
    pub fn set_group_visible(&mut self, id: GroupId, visible: bool) {
        if self
            .drawing()
            .group(id)
            .is_some_and(|g| g.visible != visible)
        {
            self.cancel_stroke();
            self.edit_page(PageEdit::GroupVisible { id, visible });
        }
    }

    /// Sets group `id`'s opacity (consecutive changes are one undo step).
    pub fn set_group_opacity(&mut self, id: GroupId, opacity: f32) {
        let opacity = crate::model::quantize(opacity.clamp(0.0, 1.0), crate::model::UNIT_DECIMALS);
        if let Some(before) = self.drawing().group(id).map(|g| g.opacity)
            && (before - opacity).abs() > f32::EPSILON
        {
            self.edit_page(PageEdit::GroupOpacity {
                id,
                before,
                after: opacity,
            });
        }
    }

    /// Moves group `id` one step up (past its sibling above, or out of its parent).
    pub fn move_group_up(&mut self, id: GroupId) -> bool {
        let Some(edit) = stack::move_group_up(self.drawing(), id) else {
            return false;
        };
        self.apply_plan(edit, None);
        self.selection = BTreeSet::from([StackItem::Group(id)]);
        true
    }

    /// Moves group `id` one step down.
    pub fn move_group_down(&mut self, id: GroupId) -> bool {
        let Some(edit) = stack::move_group_down(self.drawing(), id) else {
            return false;
        };
        self.apply_plan(edit, None);
        self.selection = BTreeSet::from([StackItem::Group(id)]);
        true
    }

    /// Moves `item` out of its group, just above it.
    pub fn move_out_of_group(&mut self, item: StackItem) -> bool {
        let Some((edit, to)) = stack::move_out_of_group(self.drawing(), item) else {
            return false;
        };
        let active = match item {
            StackItem::Layer(i) if i == self.active => to,
            _ => None,
        };
        self.apply_plan(edit, active);
        true
    }

    /// Moves layer `index` into group `id`, at its top.
    pub fn move_into_group(&mut self, index: usize, id: GroupId) -> bool {
        let Some((edit, to)) = stack::move_into_group(self.drawing(), index, id) else {
            return false;
        };
        let active = (index == self.active).then_some(to);
        self.apply_plan(edit, active);
        true
    }

    /// Flattens group `id` into one layer, which becomes active.
    ///
    /// # Errors
    ///
    /// The [`MergeRefused`] reason.
    pub fn flatten_group(&mut self, id: GroupId) -> Result<(), MergeRefused> {
        let (edit, at) = stack::flatten_group(self.drawing(), id)?;
        self.apply_plan(edit, Some(at));
        Ok(())
    }

    /// Collapses or expands group `id` in the layers panel (not saved).
    pub fn toggle_collapsed(&mut self, id: GroupId) {
        let Some(page) = self.page_id() else {
            return;
        };
        if !self.collapsed.remove(&(page, id)) {
            self.collapsed.insert((page, id));
        }
    }

    /// Whether group `id` of the current page is collapsed in the layers panel.
    pub fn is_collapsed(&self, id: GroupId) -> bool {
        self.page_id()
            .is_some_and(|page| self.collapsed.contains(&(page, id)))
    }

    /// The layers panel's rows of the current page, top first, collapsed groups applied.
    pub fn rows(&self) -> Vec<StackRow> {
        let page = self.page_id();
        let collapsed: BTreeSet<GroupId> = self
            .collapsed
            .iter()
            .filter(|(p, _)| Some(*p) == page)
            .map(|&(_, g)| g)
            .collect();
        self.drawing().rows(&collapsed)
    }

    // ---------------------------------------------------------------- colour

    /// Picks the colour seen at canvas point `p` (the eyedropper); `None` outside the canvas.
    pub fn pick_color(&mut self, p: (f32, f32)) -> Option<Rgb8> {
        let (w, h) = (dim(self.drawing().width), dim(self.drawing().height));
        if p.0 < 0.0 || p.1 < 0.0 || p.0 >= w || p.1 >= h {
            return None;
        }
        self.ensure_cache();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to be inside the canvas above"
        )]
        let c = self
            .cache
            .sample(p.0 as u32, p.1 as u32, page_of(&self.notebook, self.page))?;
        self.set_rgb(c);
        self.recent.push(c);
        Some(c)
    }
}

/// Finishes the stroke being drawn as [`Editor::end_stroke`] records it (with its mirror image):
/// finished to the pen's last point (the stabilizer trails behind it), a tap as a round dot
/// ([`DOT_DISTANCE`]), every value quantized (a taper is drawn from the stored stroke, it is
/// not in its pressures). Empty when the stroke has no point.
fn finish(live: &mut LiveStroke, zoom: f32, axis: f32) -> Vec<Stroke> {
    // The pen's last raw point, where the stabilizer was heading. A pen that lifted (its last
    // sample had no pressure) ends at the last pressure it had.
    if let Some(raw) = live.smoother.last_raw() {
        let pen = end_pen(live);
        let n = live.stroke.points.len();
        push_point_to(live, raw, pen, axis);
        if live.stroke.points.len() == n
            && let Some(held) = n.checked_sub(1).and_then(|k| lift_fix(live, k))
        {
            set_point_pressure(live, n - 1, held, None, axis);
        }
    }
    // The pen's last point is the stroke's end now: the averaging stabilizer's last word.
    resteady(live, End::None, axis, false);
    let tap = live.reach * zoom < DOT_DISTANCE;
    if tap && !live.stroke.points.is_empty() {
        // A dot at the touch point, at the strongest pressure of the tap (no taper).
        let dot = tap_dot(live);
        live.stroke.points = vec![dot];
        if let Some((m, _, _)) = live.mirror.as_mut() {
            m.points = vec![mirrored(dot, axis)];
        }
    }
    if live.stroke.points.is_empty() {
        return Vec::new();
    }
    let mut strokes = vec![live.stroke.clone()];
    if let Some((m, _, _)) = &live.mirror {
        strokes.push(m.clone());
    }
    for s in &mut strokes {
        s.quantize();
    }
    strokes
}

/// Stores a point on the stroke being drawn (and its mirror image): see [`Editor::push_point`].
fn push_point_to(live: &mut LiveStroke, p: (f32, f32), pen: PenSample, axis: f32) {
    let step = pen_points(live)
        .last()
        .map(|last| (last.x - p.0).hypot(last.y - p.1));
    // `extend_stroke` chooses which samples to keep; this only refuses repeats.
    if step.is_some_and(|d| d < MIN_POINT_FLOOR) {
        return;
    }
    let point = StrokePoint {
        x: p.0,
        y: p.1,
        pressure: pen.pressure,
        tilt: pen.tilt,
    }
    .quantized();
    if let Some(averaged) = live.averaged.as_mut() {
        // Steadied as if the stroke ended at this very point, the stored points are still
        // what the stroke gives now that it does (the pen lifting where it was).
        averaged.fresh = match averaged.fresh {
            Some(End::Append(end)) if end == point => Some(End::None),
            _ => None,
        };
        averaged.pen.push(point);
    }
    // With the averaging stabilizer the point comes in as the pen gave it: the next
    // `resteady` gives it, and the points before it that are not settled, their values.
    // The arcs as the renderer adds them up (`outline::arc_prefix` of the stored points).
    push_arc(&mut live.arc, live.stroke.points.last(), &point);
    live.length = live.arc.last().copied().unwrap_or(0.0);
    live.stroke.points.push(point);
    live.raw.push(pen.pressure);
    if let Some((m, _, arc)) = live.mirror.as_mut() {
        let mp = mirrored(point, axis);
        push_arc(arc, m.points.last(), &mp);
        m.points.push(mp);
    }
    debug_assert!(
        live.arc.last().copied() == Some(outline::length(&live.stroke.points)),
        "the live arcs are the renderer's"
    );
}

/// The distance between two points.
fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

/// The cosine of the angle between two directions (1 when either has no length).
fn cos_between(a: (f32, f32), b: (f32, f32)) -> f32 {
    let l = a.0.hypot(a.1) * b.0.hypot(b.1);
    if l > 0.0 {
        (a.0 * b.0 + a.1 * b.1) / l
    } else {
        1.0
    }
}

/// The live stroke's walk context at canvas resolution: `points`, their `arc`s, its length so
/// far, and whether it closes.
fn live_ctx<'a>(points: &'a [StrokePoint], arc: &'a [f32], closes: bool) -> StrokeCtx<'a> {
    StrokeCtx {
        points,
        arc,
        total: arc.last().copied().unwrap_or(0.0),
        scale: 1.0,
        closes,
    }
}

/// One stroke's part of the live tail: `segments` walked on from `walker`, then the closing
/// spans when the stroke closes.
fn tail_part(
    law: raster::BrushParams,
    ctx: StrokeCtx<'_>,
    walker: SpineWalker,
    segments: std::ops::Range<usize>,
) -> raster::TailPart<'_> {
    raster::TailPart {
        law,
        close: ctx.closes,
        ctx,
        walker,
        segments,
    }
}

/// Appends the arc of `point` after `last` (the previous stored point) to `arc`.
fn push_arc(arc: &mut Vec<f32>, last: Option<&StrokePoint>, point: &StrokePoint) {
    let s = match (arc.last(), last) {
        (Some(s), Some(l)) => s + outline::step(l, point),
        _ => 0.0,
    };
    arc.push(s);
}

/// How the live tail finishes the stored points: as they are, with the pen's raw end point
/// appended, or with the last point's pressure raised to the held one (the pen lifted there).
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    None,
    Append(StrokePoint),
    Pressure(f32),
}

/// `point` with the pressure `held` (after the curve), at the stored precision.
fn at_pressure(point: StrokePoint, held: f32) -> StrokePoint {
    StrokePoint {
        pressure: held,
        ..point
    }
    .quantized()
}

/// How the stroke being drawn would end if the pen lifted now, as [`finish`] ends it: with
/// the pen's raw position as a point of its own (the stabilizer holds the last stored point
/// a little behind it), or, the pen having lifted at the last point, with that point at the
/// pressure held.
fn live_end(live: &LiveStroke) -> End {
    let points = pen_points(live);
    let (Some(raw), Some(last)) = (live.smoother.last_raw(), points.last()) else {
        return End::None;
    };
    let step = (last.x - raw.0).hypot(last.y - raw.1);
    if step >= MIN_POINT_FLOOR {
        let pen = end_pen(live);
        End::Append(
            StrokePoint {
                x: raw.0,
                y: raw.1,
                pressure: pen.pressure,
                tilt: pen.tilt,
            }
            .quantized(),
        )
    } else if let Some(held) = lift_fix(live, points.len() - 1) {
        // The pen lifted at the last point: it keeps the held pressure.
        End::Pressure(held)
    } else {
        End::None
    }
}

/// The points of the stroke being drawn as the pen gave them (after the pressure curve,
/// [`Smoother`] and the minimum point distance): the stored points, or, with the averaging
/// stabilizer, the points those are the steadied values of.
fn pen_points(live: &LiveStroke) -> &[StrokePoint] {
    live.averaged
        .as_ref()
        .map_or(live.stroke.points.as_slice(), |averaged| {
            averaged.pen.as_slice()
        })
}

/// With the averaging stabilizer: gives the stored points that are not settled the values
/// they have for a stroke that ends as `end` says ([`crate::steady`]), with the arc lengths
/// and the mirror image that follow. With `settle`, the points the stroke has grown far
/// enough past are settled afterwards: they have their final values. Nothing to do when the
/// points were last steadied for the same end and no point of the pen changed since, or
/// without the averaging stabilizer.
fn resteady(live: &mut LiveStroke, end: End, axis: f32, settle: bool) {
    let Some(averaged) = live.averaged.as_mut() else {
        return;
    };
    if averaged.fresh == Some(end) {
        return;
    }
    let steadied = match end {
        End::None => averaged.steadier.steady(&averaged.pen, false, settle),
        End::Append(point) => {
            // The pen's position is the stroke's end for now, not one of its points yet.
            averaged.pen.push(point);
            let steadied = averaged.steadier.steady(&averaged.pen, true, settle);
            averaged.pen.pop();
            steadied
        }
        End::Pressure(held) => {
            let Some(last) = averaged.pen.last_mut() else {
                return;
            };
            let was = std::mem::replace(last, at_pressure(*last, held));
            let steadied = averaged.steadier.steady(&averaged.pen, false, settle);
            if let Some(last) = averaged.pen.last_mut() {
                *last = was;
            }
            steadied
        }
    };
    averaged.fresh = Some(end);
    // The first stored point that changed: the arc lengths change from there on.
    let mut changed = None;
    for (k, point) in (steadied.from..).zip(steadied.points) {
        if let Some(stored) = live.stroke.points.get_mut(k)
            && *stored != point
        {
            *stored = point;
            changed.get_or_insert(k);
        }
    }
    let Some(first) = changed else {
        return;
    };
    rearc(&mut live.arc, &live.stroke.points, first);
    live.length = live.arc.last().copied().unwrap_or(0.0);
    if let Some((mirror, _, arc)) = live.mirror.as_mut() {
        for (image, point) in mirror
            .points
            .iter_mut()
            .zip(&live.stroke.points)
            .skip(first)
        {
            *image = mirrored(*point, axis);
        }
        rearc(arc, &mirror.points, first);
    }
}

/// Works the arc lengths of `points` out again from point `first` on, as [`push_arc`] adds
/// them up.
fn rearc(arc: &mut [f32], points: &[StrokePoint], first: usize) {
    for k in first..arc.len().min(points.len()) {
        arc[k] = match k.checked_sub(1) {
            Some(before) => arc[before] + outline::step(&points[before], &points[k]),
            None => 0.0,
        };
    }
}

/// How many of the live stroke's points the stabilizer will not move any more, and a length
/// the stroke and its mirror image will never fall short of however the stroke goes on
/// (canvas pixels): what [`raster::BrushParams::settled`] is asked with, so that a segment
/// drawn for good keeps its pixels.
///
/// With classic smoothing, and without a stabilizer, no stored point moves: every point
/// counts, and the lengths are the lengths so far. With the averaging stabilizer the points
/// that are not settled still move, and the stroke's length with them, a little either way.
/// What is certain is the arc length at the last settled point, and that the stroke goes on
/// from there to within the stabilizer's limit of every point the pen gave since: the
/// farthest of those, less the limit and the rounding, is how much longer it is at least.
fn least_lengths(live: &LiveStroke) -> (usize, f32, f32) {
    let total = |arc: &[f32]| arc.last().copied().unwrap_or(0.0);
    let mirror_arc = live.mirror.as_ref().map(|(_, _, arc)| arc.as_slice());
    let Some(averaged) = &live.averaged else {
        return (
            live.stroke.points.len(),
            total(&live.arc),
            mirror_arc.map_or(0.0, total),
        );
    };
    let settled = averaged
        .steadier
        .settled()
        .min(live.stroke.points.len())
        .min(live.arc.len());
    let Some(last) = settled.checked_sub(1) else {
        return (0, 0.0, 0.0);
    };
    let at = live.stroke.points[last];
    let farthest = averaged
        .pen
        .iter()
        .skip(settled)
        .map(|p| dist((at.x, at.y), (p.x, p.y)))
        .fold(0.0, f32::max);
    let certain = live.arc[last];
    let more =
        (farthest - averaged.steadier.limit() - LENGTH_SLACK.0 - LENGTH_SLACK.1 * certain).max(0.0);
    (
        settled,
        certain + more,
        mirror_arc.map_or(0.0, |arc| arc.get(last).copied().unwrap_or(0.0) + more),
    )
}

/// The stored `points` and their `arc`s, finished by `end` (as [`finish`] finishes them).
fn finished(points: &[StrokePoint], arc: &[f32], end: End) -> (Vec<StrokePoint>, Vec<f32>) {
    let mut p = points.to_vec();
    let mut a = arc.to_vec();
    match end {
        End::None => {}
        End::Append(q) => {
            push_arc(&mut a, p.last(), &q);
            p.push(q);
        }
        End::Pressure(held) => {
            if let Some(last) = p.last_mut() {
                *last = at_pressure(*last, held);
            }
        }
    }
    (p, a)
}

/// Sets point `k` of the live stroke to `pressure` (after the curve), giving it `tilt` when it
/// has none: the stored point (and its mirror image), or, with the averaging stabilizer, the
/// pen's own point, whose steadied value and its neighbours' the next [`resteady`] works out
/// (every one of them again when one was settled). Every caller steadies afterwards: the
/// stored points are never the pen's own there, so they are not touched here.
fn set_point_pressure(
    live: &mut LiveStroke,
    k: usize,
    pressure: f32,
    tilt: Option<(f32, f32)>,
    axis: f32,
) {
    if let Some(r) = live.raw.get_mut(k) {
        *r = pressure;
    }
    if let Some(averaged) = live.averaged.as_mut() {
        let Some(point) = averaged.pen.get_mut(k) else {
            return;
        };
        let was = *point;
        point.pressure = pressure;
        if point.tilt.is_none() {
            point.tilt = tilt;
        }
        *point = point.quantized();
        if *point != was {
            let (now, last) = (*point, k + 1 == averaged.pen.len());
            averaged.fresh = match averaged.fresh {
                // Steadied as if the stroke ended at this pressure, as it now does.
                Some(End::Pressure(held)) if last && now == at_pressure(was, held) => {
                    Some(End::None)
                }
                _ => None,
            };
            if k < averaged.steadier.settled() {
                averaged.steadier.unsettle();
            }
        }
        return;
    }
    let Some(point) = live.stroke.points.get_mut(k) else {
        return;
    };
    point.pressure = pressure;
    if point.tilt.is_none() {
        point.tilt = tilt;
    }
    *point = point.quantized();
    let point = *point;
    if let Some((m, _, _)) = live.mirror.as_mut()
        && let Some(mp) = m.points.get_mut(k)
    {
        *mp = mirrored(point, axis);
    }
}

/// The pen state the stroke ends with: the last one, or the last with pressure when the pen
/// lifted (its last sample had none), so a pen-up at 0 does not thin the end.
fn end_pen(live: &LiveStroke) -> PenSample {
    match live.held {
        Some(held) if live.lifted => held,
        _ => live.pen,
    }
}

/// The pressure stored point `k` (the last) gets because the pen lifted there, when it had
/// less than the held pressure.
fn lift_fix(live: &LiveStroke, k: usize) -> Option<f32> {
    let held = live.held.filter(|_| live.lifted)?.pressure;
    live.raw.get(k).is_some_and(|r| *r < held).then_some(held)
}

/// The dot a tap leaves: at the touch point, at the strongest pressure of the tap (no taper).
fn tap_dot(live: &LiveStroke) -> StrokePoint {
    StrokePoint {
        x: live.origin.0,
        y: live.origin.1,
        pressure: live.peak,
        tilt: live.pen.tilt,
    }
    .quantized()
}

/// `point` mirrored across the vertical line `x = axis` (symmetry), tilt included.
fn mirrored(point: StrokePoint, axis: f32) -> StrokePoint {
    StrokePoint {
        x: 2.0 * axis - point.x,
        tilt: point.tilt.map(|(tx, ty)| (-tx, ty)),
        ..point
    }
    .quantized()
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
        Editor::new(Notebook::new(200, 100), (400.0, 300.0))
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
        let json = crate::format::to_json(e.notebook());
        assert_eq!(
            crate::format::from_json(json.as_bytes()).unwrap(),
            *e.notebook()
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

    /// Applies `edit` to the current page as the editor's own operations do (step B adds
    /// methods for these).
    fn edit_page(e: &mut Editor, edit: PageEdit) {
        e.edit_page(edit);
    }

    #[test]
    fn locked_layers_and_hidden_groups_refuse_strokes_and_fills() {
        let mut e = editor();
        edit_page(
            &mut e,
            PageEdit::LayerLocked {
                index: 0,
                locked: true,
            },
        );
        let t0 = Instant::now();
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, t0),
            Err(StrokeRefused::LayerLocked)
        );
        assert_eq!(e.fill_at((10.0, 10.0)), Err(StrokeRefused::LayerLocked));
        let rebuilds = e.cache().rebuilds();
        e.ensure_cache();
        assert!(e.undo());
        e.ensure_cache();
        assert_eq!(
            e.cache().rebuilds(),
            rebuilds + 3,
            "only the first ensure built the buffers: the lock is not a pixel change"
        );
        // A layer in a hidden group is hidden.
        edit_page(
            &mut e,
            PageEdit::AddGroup {
                group: crate::model::Group::new(GroupId(1), "G", None),
            },
        );
        edit_page(
            &mut e,
            PageEdit::SetLayerGroup {
                index: 0,
                before: None,
                after: Some(GroupId(1)),
            },
        );
        edit_page(
            &mut e,
            PageEdit::GroupVisible {
                id: GroupId(1),
                visible: false,
            },
        );
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, t0),
            Err(StrokeRefused::LayerHidden)
        );
    }

    #[test]
    fn undoing_an_edit_of_another_page_shows_that_page() {
        let mut nb = Notebook::new(200, 100);
        let p2 = nb.blank_page();
        nb.pages.push(p2);
        let mut e = Editor::new(nb, (400.0, 300.0));
        assert_eq!(e.page(), 0);
        // Page 2 gets a stroke through the history, then the editor goes back to page 1.
        e.edit(Edit::Page {
            page: 1,
            edit: PageEdit::AddStrokes {
                layer: 0,
                strokes: vec![Stroke::fill(
                    crate::model::FillRegion::from_mask((0, 0), (1, 1), [true]),
                    Rgb8::BLACK,
                    1.0,
                )],
            },
        });
        assert_eq!(e.page(), 1, "the edit's page is shown");
        e.edit(Edit::RenamePage {
            index: 0,
            before: "Page 1".into(),
            after: "Cover".into(),
        });
        assert_eq!(e.page(), 0);
        assert!(e.undo());
        assert_eq!(e.page(), 0);
        assert!(e.undo());
        assert_eq!(e.page(), 1, "undoing the stroke on page 2 shows page 2");
        assert_eq!(e.drawing().stroke_count(), 0);
        // Undoing a deleted page brings it back with its layers.
        e.edit(Edit::DeletePage {
            index: 1,
            page: Box::new(e.notebook().pages[1].clone()),
        });
        assert_eq!(e.notebook().pages.len(), 1);
        assert_eq!(e.page(), 0);
        assert!(e.undo());
        assert_eq!(e.notebook().pages.len(), 2);
        assert_eq!(e.page(), 1);
    }

    #[test]
    fn restoring_a_version_replaces_the_drawing_in_one_undo_step() {
        let mut e = editor();
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        let mut old = Drawing::new(300, 120);
        old.layers.push(Layer::new("Notes"));
        let current = e.drawing().clone();
        e.replace_notebook(Notebook::from_drawing(old.clone()));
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
        e.replace_notebook(Notebook::from_drawing(old));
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
    fn new_strokes_get_the_current_engine() {
        let mut e = editor();
        for brush in BrushKind::ALL {
            e.set_tool(Tool::Brush(brush));
            // Even a preset that somehow carries the classic engine draws with the current one.
            let mut presets = e.brush_presets();
            presets[brush.index()].dynamics.engine = Engine::Classic;
            e.set_brush_presets(presets);
            draw(&mut e, (20.0, 20.0), (80.0, 40.0));
            let s = e.drawing().layers[0].strokes.last().unwrap();
            assert_eq!(s.dynamics().engine, Engine::CURRENT, "{brush:?}");
        }
    }

    #[test]
    fn old_presets_migrate_to_the_defaults() {
        use crate::prefs::{MIGRATED_AIRBRUSH_DRIVES, MIGRATED_MARKER_OPACITY};
        // The defaults (table T1 of the plan) and what the settings migration moves old
        // presets to agree.
        let want = [
            (BrushKind::Pencil, 3.0, 1.0, PressureDrives::Both, false),
            (BrushKind::Ink, 6.0, 1.0, PressureDrives::Size, true),
            (BrushKind::Marker, 24.0, 0.8, PressureDrives::Size, false),
            (BrushKind::Airbrush, 80.0, 0.6, PressureDrives::Both, false),
            (BrushKind::Eraser, 30.0, 1.0, PressureDrives::Size, false),
        ];
        for (brush, size, opacity, drives, taper) in want {
            let s = BrushSettings::default_for(brush);
            assert_eq!(
                (
                    s.size,
                    s.opacity,
                    s.dynamics.pressure,
                    s.dynamics.tilt,
                    s.taper
                ),
                (size, opacity, drives, false, taper),
                "{brush:?}"
            );
            assert_eq!(s.dynamics.engine, Engine::CURRENT);
        }
        let marker = BrushSettings::default_for(BrushKind::Marker);
        assert_eq!(marker.dynamics.pressure, PressureDrives::Size);
        assert_eq!(marker.opacity, MIGRATED_MARKER_OPACITY);
        assert_eq!(
            BrushSettings::default_for(BrushKind::Airbrush)
                .dynamics
                .pressure,
            MIGRATED_AIRBRUSH_DRIVES
        );
    }

    /// Draws the first `k` samples of `path` (canvas pixels, 6 ms apart, pressure rising and
    /// falling) and returns the cache's live strokes just before the pen lifts and the strokes
    /// lifting it committed.
    fn live_then_committed(
        e: &mut Editor,
        path: &[(f32, f32)],
        k: usize,
    ) -> (Vec<Stroke>, Vec<Stroke>) {
        let t0 = Instant::now();
        let pen = |i: usize| PenSample {
            pressure: 0.2 + 0.6 * (i as f32 * 0.3).sin().abs(),
            tilt: Some((0.2, -0.1)),
        };
        e.begin_stroke(path[0], pen(0), t0).unwrap();
        for (i, p) in path.iter().enumerate().take(k).skip(1) {
            e.extend_stroke(*p, pen(i), t0 + Duration::from_millis(6 * i as u64));
        }
        let live = e.cache().live_strokes().to_vec();
        let before = e.drawing().layers[e.active()].strokes.len();
        e.end_stroke();
        assert!(e.cache().live_strokes().is_empty());
        let committed = e.drawing().layers[e.active()].strokes[before..].to_vec();
        (live, committed)
    }

    #[test]
    fn the_live_strokes_are_what_end_stroke_commits() {
        let path: Vec<(f32, f32)> = (0..50)
            .map(|i| (10.0 + i as f32 * 1.4, 40.0 + (i as f32 * 0.25).sin() * 15.0))
            .collect();
        for brush in BrushKind::ALL {
            for symmetry in [false, true] {
                let mut e = editor();
                e.set_tool(Tool::Brush(brush));
                // The ink pen tapers by default; the others are tried with the taper too.
                if brush != BrushKind::Ink {
                    e.set_taper(brush == BrushKind::Marker);
                }
                if symmetry {
                    e.toggle_symmetry();
                }
                for k in [1, 2, 3, 7, 20, 50] {
                    let (live, committed) = live_then_committed(&mut e, &path, k);
                    assert_eq!(
                        live, committed,
                        "{brush:?} symmetry {symmetry}, {k} samples"
                    );
                    assert_eq!(committed.len(), if symmetry { 2 } else { 1 });
                }
                // A tap: a dot, shown as it will be committed.
                let tap = [(150.0, 30.0), (150.3, 30.2), (150.1, 30.4)];
                let (live, committed) = live_then_committed(&mut e, &tap, 3);
                assert_eq!(live, committed, "{brush:?} tap");
                assert_eq!(committed[0].points.len(), 1);
            }
        }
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
        // The pencil's default drives (both, no tilt shading) with engine 2, which is stored.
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
        // The taper is drawn: the stroke carries it, and it is not in its pressures.
        assert!(s.dynamics().taper);
        assert!(s.points.iter().all(|p| p.pressure == 1.0));
        // Its ends are points: a column a pixel in holds a sliver of the body's ink.
        e.ensure_cache();
        let ink = |x: u32| -> f32 {
            let p = e.cache().active_pixels().unwrap();
            (30..70)
                .map(|y| f32::from(p.pixel(x, y).unwrap().alpha()) / 255.0)
                .sum()
        };
        let body = ink(100);
        assert!((body - 12.0).abs() < 0.05, "{body}");
        assert!(
            ink(20) < 0.1 * body && ink(179) < 0.1 * body,
            "{} {}",
            ink(20),
            ink(179)
        );
        assert!(ink(21) < 0.3 * body, "{}", ink(21));
        // Without the taper the ends are full.
        e.set_taper(false);
        draw(&mut e, (20.0, 80.0), (180.0, 80.0));
        let s = &e.drawing().layers[0].strokes[1];
        assert!(!s.dynamics().taper);
        assert_eq!(s.points[0].pressure, 1.0);
        // The pencil keeps tilt shading in its stroke when it is turned on.
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        e.set_tilt_shading(true);
        draw(&mut e, (20.0, 20.0), (180.0, 20.0));
        let s = &e.drawing().layers[0].strokes[2];
        assert!(s.dynamics().tilt);
    }

    /// Draws a stroke through `points` (canvas pixels, 5 ms apart, pressure rising and falling)
    /// and returns the largest alpha difference between the display just before the pen lifts
    /// and the committed layer.
    fn live_against_commit(e: &mut Editor, points: &[(f32, f32)]) -> u8 {
        let t0 = Instant::now();
        let n = points.len();
        let pen = |i: usize| PenSample {
            pressure: 0.2 + 0.7 * (i as f32 / n as f32 * std::f32::consts::PI).sin(),
            tilt: None,
        };
        e.begin_stroke(points[0], pen(0), t0).unwrap();
        for (i, p) in points.iter().enumerate().skip(1) {
            e.extend_stroke(*p, pen(i), t0 + Duration::from_millis(5 * i as u64));
        }
        let live = e.cache().active_pixels().unwrap().clone();
        e.end_stroke();
        let committed = e.cache().active_pixels().unwrap();

        live.data()
            .chunks(4)
            .zip(committed.data().chunks(4))
            .map(|(a, b)| a[3].abs_diff(b[3]))
            .max()
            .unwrap()
    }

    #[test]
    fn the_live_stroke_shows_what_lifting_the_pen_commits() {
        let wave: Vec<(f32, f32)> = (0..60)
            .map(|i| (10.0 + i as f32 * 1.2, 50.0 + (i as f32 * 0.2).sin() * 20.0))
            .collect();
        let short: Vec<(f32, f32)> = (0..8).map(|i| (40.0, 30.0 + i as f32 * 1.5)).collect();
        for brush in [
            BrushKind::Ink,
            BrushKind::Pencil,
            BrushKind::Marker,
            BrushKind::Airbrush,
        ] {
            for symmetry in [false, true] {
                let mut e = editor();
                e.set_tool(Tool::Brush(brush));
                if brush == BrushKind::Airbrush {
                    // Narrow enough to stay clear of the mirror image.
                    e.set_size(24.0);
                }
                if symmetry {
                    e.toggle_symmetry();
                }
                // A long tapered stroke, a short one (its tapers limited by its length) and a
                // tap (a dot, shown before the pen lifts). Each stays clear of its mirror image
                // (the live stroke and its image share one scratch, so where they overlapped
                // they would combine by the strongest coverage, not one over the other).
                for (what, points) in [
                    ("wave", wave.clone()),
                    ("short", short.clone()),
                    ("tap", vec![(150.0, 30.0), (150.3, 30.2), (150.1, 30.4)]),
                ] {
                    let worst = live_against_commit(&mut e, &points);
                    assert_eq!(worst, 0, "{brush:?} {what} symmetry {symmetry}");
                }
            }
        }
    }

    #[test]
    fn a_stroke_coming_back_to_its_start_shows_what_it_commits() {
        // A circle drawn back to where it started: while the pen approaches the start, and once
        // it is there (the stroke closes), the live stroke is the committed one.
        let circle: Vec<(f32, f32)> = (0..=60)
            .map(|i| {
                let a = (i as f32 * 6.0).to_radians();
                (100.0 + 30.0 * a.cos(), 50.0 + 30.0 * a.sin())
            })
            .collect();
        for brush in [
            BrushKind::Ink,
            BrushKind::Pencil,
            BrushKind::Marker,
            BrushKind::Airbrush,
        ] {
            for k in [52, 58, 61] {
                let mut e = editor();
                e.set_tool(Tool::Brush(brush));
                if brush == BrushKind::Airbrush {
                    e.set_size(24.0);
                }
                let worst = live_against_commit(&mut e, &circle[..k]);
                assert_eq!(worst, 0, "{brush:?}, {k} samples");
                let s = &e.drawing().layers[0].strokes[0];
                if k == 61 {
                    assert!(crate::smoothing::closes(&s.points, s.size), "{brush:?}");
                }
            }
        }
    }

    /// Handwriting-like input: a zig-zag "w" with sharp corners followed by two small loops,
    /// sampled at 200 Hz, as (canvas point, sample index).
    fn handwriting() -> Vec<(f32, f32)> {
        let mut pts = Vec::new();
        // A zig-zag 24 px tall, 12 px per stroke, drawn at about 240 canvas px/s.
        let corners = [
            (20.0, 30.0),
            (32.0, 54.0),
            (44.0, 30.0),
            (56.0, 54.0),
            (68.0, 30.0),
        ];
        for w in corners.windows(2) {
            let (a, b) = (w[0], w[1]);
            let n = 22;
            for i in 0..n {
                let t = i as f32 / n as f32;
                pts.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
        pts.push(corners[4]);
        // Two loops of radius 8 px, 40 samples each.
        for k in 0..2 {
            let c = (76.0 + 16.0 * k as f32, 38.0);
            for i in 1..=40 {
                let a = std::f32::consts::PI + i as f32 / 40.0 * std::f32::consts::TAU;
                pts.push((c.0 + 8.0 * a.cos(), c.1 + 8.0 * a.sin()));
            }
        }
        pts
    }

    fn distance_to_polyline(p: (f32, f32), line: &[StrokePoint]) -> f32 {
        let mut best = f32::MAX;
        for w in line.windows(2) {
            let (a, b) = ((w[0].x, w[0].y), (w[1].x, w[1].y));
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 {
                (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            best = best.min((p.0 - a.0 - dx * t).hypot(p.1 - a.1 - dy * t));
        }
        if line.len() == 1 {
            best = (p.0 - line[0].x).hypot(p.1 - line[0].y);
        }
        best
    }

    /// Draws `input` with the timing `at(i)` (ms after touch-down) and returns the worst
    /// distance from a pen sample to the committed stroke, and from a stored point to the pen's
    /// path, and the committed stroke's bounding box over the input's.
    fn trace(e: &mut Editor, input: &[(f32, f32)], at: impl Fn(usize) -> u64) -> (f32, f32, f32) {
        let t0 = Instant::now();
        e.begin_stroke(input[0], PEN, t0).unwrap();
        for (i, p) in input.iter().enumerate().skip(1) {
            e.extend_stroke(*p, PEN, t0 + Duration::from_millis(at(i)));
        }
        e.end_stroke();
        let layer = &e.drawing().layers[e.active()];
        let s = layer.strokes.last().unwrap();
        let missed = input
            .iter()
            .map(|p| distance_to_polyline(*p, &s.points))
            .fold(0.0, f32::max);
        let pen: Vec<StrokePoint> = input
            .iter()
            .map(|p| StrokePoint {
                x: p.0,
                y: p.1,
                pressure: 1.0,
                tilt: None,
            })
            .collect();
        let strayed = s
            .points
            .iter()
            .map(|q| distance_to_polyline((q.x, q.y), &pen))
            .fold(0.0, f32::max);
        let extent = |xs: &mut dyn Iterator<Item = (f32, f32)>| {
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in xs {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            (x1 - x0) * (y1 - y0)
        };
        let area_in = extent(&mut input.iter().copied());
        let area_out = extent(&mut s.points.iter().map(|q| (q.x, q.y)));
        let last = s.points.last().unwrap();
        let end = input[input.len() - 1];
        assert!(
            (last.x - end.0).abs() < 0.05 && (last.y - end.1).abs() < 0.05,
            "the stroke ends at the pen: {last:?} vs {end:?}"
        );
        (missed, strayed, area_out / area_in)
    }

    #[test]
    fn default_smoothing_follows_handwriting_exactly() {
        let input = handwriting();
        for brush in BrushKind::ALL {
            // Steady 200 Hz samples.
            let mut e = editor();
            e.set_tool(Tool::Brush(brush));
            let (missed, strayed, area) = trace(&mut e, &input, |i| 5 * i as u64);
            assert!(missed < 1.0, "{brush:?} misses the pen by {missed} px");
            assert!(
                strayed < 1.0,
                "{brush:?} strays from the pen by {strayed} px"
            );
            assert!(area > 0.95, "{brush:?} shrinks the writing to {area}");
            // Samples handled in bursts (several per frame, read with the same clock time):
            // the time between them is 0 and must not freeze the stroke.
            let mut e = editor();
            e.set_tool(Tool::Brush(brush));
            let (missed, strayed, area) = trace(&mut e, &input, |i| 16 * (i / 4) as u64);
            assert!(
                missed < 1.0,
                "{brush:?} in bursts misses the pen by {missed} px"
            );
            assert!(strayed < 1.0, "{brush:?} in bursts strays by {strayed} px");
            assert!(
                area > 0.95,
                "{brush:?} in bursts shrinks the writing to {area}"
            );
        }
    }

    #[test]
    fn a_strong_stabilizer_keeps_the_shape_and_catches_up_at_the_end() {
        let input = handwriting();
        let zoom = editor().view.zoom;
        for amount in [0.35, 0.5, 0.65, 1.0] {
            // The most the stroke can be off the pen, canvas pixels: the jitter filter's leash
            // and the pulled string's length, and with the averaging stabilizer the farthest
            // it moves a point on top.
            let bound = Smoother::new(amount, zoom);
            let limit = Averaging::for_smoothing(amount).unwrap().limit();
            for burst in [false, true] {
                let mut areas = [0.0; 2];
                for classic in [false, true] {
                    let reach =
                        (bound.leash() + bound.string() + if classic { 0.0 } else { limit }) / zoom;
                    let mut e = editor();
                    e.set_smoothing(amount);
                    e.set_classic_smoothing(classic);
                    let (_, strayed, area) = trace(&mut e, &input, |i| {
                        if burst {
                            16 * (i / 4) as u64
                        } else {
                            5 * i as u64
                        }
                    });
                    let what =
                        format!("smoothing {amount} (classic smoothing {classic}, burst {burst})");
                    // A stabilizer rounds corners by at most its reach and ends at the pen
                    // (checked in `trace`); light settings keep the writing's size.
                    assert!(strayed <= reach + 0.05, "{what} strays {strayed} > {reach}");
                    if amount <= 0.5 {
                        assert!(area > 0.9, "{what} shrinks to {area}");
                    }
                    areas[usize::from(classic)] = area;
                }
                // The averaging stabilizer steadies what the string gives: it keeps the size of
                // the writing the string leaves.
                let [averaged, classic] = areas;
                assert!(
                    (averaged / classic - 1.0).abs() < 0.03,
                    "smoothing {amount} (burst {burst}): {averaged} against {classic}"
                );
            }
        }
    }

    /// The stored points of one stroke drawn through `path` at 200 Hz.
    fn stored(e: &mut Editor, path: &[(f32, f32)]) -> Vec<(f32, f32)> {
        let t0 = Instant::now();
        e.begin_stroke(path[0], PEN, t0).unwrap();
        for (i, p) in path.iter().enumerate().skip(1) {
            e.extend_stroke(*p, PEN, t0 + Duration::from_millis(5 * i as u64));
        }
        e.end_stroke();
        let layer = &e.drawing().layers[e.active()];
        let s = layer.strokes.last().unwrap();
        s.points.iter().map(|q| (q.x, q.y)).collect()
    }

    #[test]
    fn the_point_spacing_follows_the_zoom() {
        // Samples 0.15 canvas pixels apart: 0.6 view pixels at 400 %, 0.15 at 100 %.
        let path: Vec<(f32, f32)> = (0..40).map(|i| (20.0 + 0.15 * i as f32, 50.0)).collect();
        let mut near = editor();
        near.set_smoothing(0.0);
        near.view.zoom = 4.0;
        let mut far = editor();
        far.set_smoothing(0.0);
        far.view.zoom = 1.0;
        let (near, far) = (stored(&mut near, &path), stored(&mut far, &path));
        assert_eq!(near.len(), path.len(), "zoomed in, every sample counts");
        assert!(far.len() < path.len() / 2, "{}", far.len());
    }

    #[test]
    fn a_sharp_turn_is_kept_however_close_its_samples() {
        // Up 0.9 px in 0.3 px steps and back down: the tip comes 0.3 px after a stored point,
        // closer than the spacing, but the stroke turns back there.
        let mut path = Vec::new();
        for i in 0..=3 {
            path.push((30.0, 50.0 - 0.3 * i as f32));
        }
        // (Far enough down not to be a tap.)
        for i in 1..=16 {
            path.push((30.0 + 0.05 * i as f32, 49.1 + 0.3 * i as f32));
        }
        for amount in [0.0, crate::feel::ONE_EURO_SHARE] {
            let mut e = editor();
            e.set_smoothing(amount);
            e.view.zoom = 1.0;
            let pts = stored(&mut e, &path);
            assert!(pts.len() < path.len(), "some samples are dropped");
            let tip = pts
                .iter()
                .map(|p| (p.0 - 30.0).hypot(p.1 - 49.1))
                .fold(f32::MAX, f32::min);
            assert!(tip < 0.05, "smoothing {amount}: the tip is missed by {tip}");
        }
    }

    #[test]
    fn the_first_point_takes_the_first_contact_pressure() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Marker));
        let t0 = Instant::now();
        let hover = PenSample {
            pressure: 0.0,
            tilt: None,
        };
        e.begin_stroke((20.0, 20.0), hover, t0).unwrap();
        e.extend_stroke((25.0, 20.0), PEN, t0 + Duration::from_millis(5));
        e.correct_first_pressure(PenSample {
            pressure: 0.4,
            tilt: Some((0.1, 0.2)),
        });
        assert_eq!(e.last_raw_point(), Some((25.0, 20.0)));
        e.end_stroke();
        let first = e.drawing().layers[0].strokes[0].points[0];
        assert!((first.pressure - 0.4).abs() < 0.01, "{}", first.pressure);
        assert!(first.tilt.is_some());
        assert_eq!(e.last_raw_point(), None);
    }

    fn pen(pressure: f32) -> PenSample {
        PenSample {
            pressure,
            tilt: None,
        }
    }

    /// The strongest alpha of the live display (the active layer with the live stroke).
    fn live_alpha(e: &Editor) -> u8 {
        e.cache()
            .active_pixels()
            .unwrap()
            .data()
            .chunks(4)
            .map(|p| p[3])
            .max()
            .unwrap()
    }

    #[test]
    fn pressing_in_place_shows_and_sets_the_first_point() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        e.set_opacity(1.0);
        let t0 = Instant::now();
        e.begin_stroke((20.0, 20.0), pen(0.15), t0).unwrap();
        let light = live_alpha(&e);
        // The pen presses harder without moving (GPUI replays the drag at the same spot).
        e.extend_stroke((20.0, 20.0), pen(0.5), t0 + Duration::from_millis(16));
        e.extend_stroke((20.05, 20.0), pen(0.8), t0 + Duration::from_millis(32));
        let firm = live_alpha(&e);
        assert!(
            firm > light,
            "the live dab shows the harder press: {light} -> {firm}"
        );
        // Then it moves off at a lighter touch.
        for i in 1..=10u64 {
            let x = 20.0 + 2.0 * i as f32;
            e.extend_stroke((x, 20.0), pen(0.4), t0 + Duration::from_millis(32 + 8 * i));
        }
        e.end_stroke();
        let points = &e.drawing().layers[0].strokes[0].points;
        assert!((points[0].pressure - 0.8).abs() < 0.01, "{points:?}");
        assert!((points[1].pressure - 0.4).abs() < 0.01, "{points:?}");
    }

    #[test]
    fn a_slow_start_leaves_with_the_pressure_the_pen_moves_off_with() {
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Ink));
        e.set_taper(false);
        e.set_smoothing(0.0);
        let t0 = Instant::now();
        let mut t = 0u64;
        let mut at = |e: &mut Editor, p: (f32, f32), pressure: f32| {
            t += 8;
            e.extend_stroke(p, pen(pressure), t0 + Duration::from_millis(t));
        };
        e.begin_stroke((20.0, 50.0), pen(0.2), t0).unwrap();
        // The pen presses in place up to 0.9, then eases to 0.5 before it moves off.
        for p in [0.4, 0.7, 0.9, 0.8, 0.6, 0.5] {
            at(&mut e, (20.0, 50.0), p);
        }
        for i in 1..=40u16 {
            at(&mut e, (20.0 + 3.0 * f32::from(i), 50.0), 0.5);
        }
        e.end_stroke();
        let s = e.drawing().layers[0].strokes[0].clone();
        assert!(
            (s.points[0].pressure - 0.5).abs() <= 0.01,
            "{:?}",
            s.points[0]
        );
        // The rendered start is no wider than the body.
        let img = crate::probe::render(&s, 200, 100, 1.0);
        let start = (14..30)
            .map(|x| crate::probe::column_ink(&img, x, 0, 100))
            .fold(0.0, f32::max);
        let body = crate::probe::mean_column_ink(&img, 60, 120);
        assert!(start <= body + 0.02, "start {start}, body {body}");
        // A tap still leaves a dot at the strongest pressure.
        e.begin_stroke((150.0, 50.0), pen(0.2), t0).unwrap();
        at(&mut e, (150.0, 50.0), 0.9);
        at(&mut e, (150.0, 50.0), 0.5);
        e.end_stroke();
        let dot = &e.drawing().layers[0].strokes[1].points;
        assert_eq!(dot.len(), 1);
        assert!((dot[0].pressure - 0.9).abs() <= 0.01, "{dot:?}");
    }

    #[test]
    fn a_pen_up_at_zero_keeps_the_held_pressure() {
        // `None`: the brush's default smoothing.
        for (brush, smoothing, last) in [
            (BrushKind::Marker, Some(0.0), (60.0, 20.0)),
            (BrushKind::Marker, Some(0.0), (59.0, 20.0)),
            (BrushKind::Marker, Some(0.6), (60.0, 20.0)),
            (BrushKind::Pencil, None, (60.0, 20.0)),
            (BrushKind::Pencil, Some(0.6), (60.0, 20.0)),
        ] {
            let mut e = editor();
            e.set_tool(Tool::Brush(brush));
            if let Some(smoothing) = smoothing {
                e.set_smoothing(smoothing);
            }
            let t0 = Instant::now();
            e.begin_stroke((20.0, 20.0), pen(0.5), t0).unwrap();
            for i in 1..=19u64 {
                let x = 20.0 + 2.0 * i as f32;
                e.extend_stroke((x, 20.0), pen(0.5), t0 + Duration::from_millis(8 * i));
            }
            // The pen-up sample has no pressure.
            e.extend_stroke(last, pen(0.0), t0 + Duration::from_millis(160));
            let live = e.cache().active_pixels().unwrap().clone();
            e.end_stroke();
            let points = &e.drawing().layers[0].strokes[0].points;
            // Not only the end: a pen-up stored as a point of its own (it moved far enough)
            // does not dip either.
            assert!(
                points.iter().all(|p| (p.pressure - 0.5).abs() < 0.01),
                "{brush:?}, smoothing {smoothing:?}, end {last:?}: {points:?}"
            );
            // The live stroke showed the same end.
            let committed = e.cache().active_pixels().unwrap();
            let diff = live
                .data()
                .chunks(4)
                .zip(committed.data().chunks(4))
                .map(|(a, b)| a[3].abs_diff(b[3]))
                .max()
                .unwrap();
            assert!(
                diff <= 2,
                "{brush:?}, smoothing {smoothing:?}: live and committed differ by {diff}"
            );
        }
    }

    #[test]
    fn the_late_first_contact_raises_only_the_leading_points_below_it() {
        let drawn = |classic: bool| {
            let mut e = editor();
            e.set_tool(Tool::Brush(BrushKind::Marker));
            e.set_classic_smoothing(classic);
            let t0 = Instant::now();
            e.begin_stroke((20.0, 20.0), pen(0.0), t0).unwrap();
            let script = [0.1, 0.6, 0.2, 0.2, 0.2, 0.2];
            for (i, p) in script.iter().enumerate() {
                let x = 20.0 + 3.0 * (i + 1) as f32;
                e.extend_stroke(
                    (x, 20.0),
                    pen(*p),
                    t0 + Duration::from_millis(5 * (i as u64 + 1)),
                );
            }
            e.correct_first_pressure(pen(0.4));
            let live = e.cache().active_pixels().unwrap().clone();
            e.end_stroke();
            let committed = e.cache().active_pixels().unwrap();
            let diff = live
                .data()
                .chunks(4)
                .zip(committed.data().chunks(4))
                .map(|(a, b)| a[3].abs_diff(b[3]))
                .max()
                .unwrap();
            assert!(
                diff <= 2,
                "classic smoothing {classic}: live and committed differ by {diff}"
            );
            (e.drawing().layers[0].strokes[0].points.clone(), e.view.zoom)
        };
        // The pen's own points, which classic smoothing stores as they are: the press and the
        // 0.1 point are raised; the 0.6 point ends the run, and the later 0.2 points (and the
        // end at the pen) keep theirs.
        let (pens, zoom) = drawn(true);
        let pressures: Vec<f32> = pens.iter().map(|p| p.pressure).collect();
        assert!(pressures.len() >= 7, "{pressures:?}");
        let want = |k: usize| match k {
            0 | 1 => 0.4,
            2 => 0.6,
            _ => 0.2,
        };
        for (k, got) in pressures.iter().enumerate() {
            assert!((got - want(k)).abs() < 0.01, "{pressures:?}");
        }
        // The averaging stabilizer (the marker's default) steadies those corrected pressures:
        // it stores its rule's values for the same points, and the first point, an end of
        // the stroke, has the corrected pressure itself.
        let (steadied, _) = drawn(false);
        let rule = Averaging::for_smoothing(crate::feel::ONE_EURO_SHARE).unwrap();
        assert_eq!(steadied, crate::steady::steady(&pens, zoom, rule));
        assert_eq!(steadied[0].pressure, 0.4);
        assert_ne!(steadied, pens);
    }

    #[test]
    fn smoothing_finishes_the_stroke_at_the_pen() {
        for amount in [crate::feel::ONE_EURO_SHARE, 1.0] {
            for classic in [true, false] {
                let mut e = editor();
                e.set_smoothing(amount);
                e.set_classic_smoothing(classic);
                let t0 = Instant::now();
                e.begin_stroke((20.0, 50.0), PEN, t0).unwrap();
                for i in 1..=10u64 {
                    e.extend_stroke(
                        (20.0 + i as f32 * 10.0, 50.0),
                        PEN,
                        t0 + Duration::from_millis(8 * i),
                    );
                }
                let last = e.live.as_ref().unwrap().stroke.points.last().unwrap().x;
                let what = format!("smoothing {amount}, classic smoothing {classic}");
                if amount > crate::feel::ONE_EURO_SHARE {
                    // The string holds the stroke behind the pen, with either stabilizer: the
                    // averaging one steadies what the string gives.
                    assert!(last < 115.0, "{what}: the stroke trails: {last}");
                } else {
                    // Without the string the stroke keeps up: the last point is the jitter
                    // filter's, on its leash (the averaging leaves it there: the pen, the
                    // stroke's end for now, is closer to it than the narrowest window).
                    let leash = Smoother::new(amount, e.view.zoom).leash() / e.view.zoom;
                    assert!(
                        120.0 - last <= leash + 0.01,
                        "{what}: the stroke keeps up: {last}"
                    );
                }
                e.end_stroke();
                let s = &e.drawing().layers[0].strokes[0];
                assert_eq!(s.points.last().unwrap().x, 120.0, "{what}");
            }
        }
    }

    // ------------------------------------------------------------ the averaging stabilizer

    /// A slow, shaky stroke on the left half of the canvas: three bends down the page, a
    /// sample every 0.9 canvas pixels or so, with a tremor a few pixels long and a pressure
    /// that swells and shivers.
    fn shaky(count: usize) -> Vec<((f32, f32), PenSample)> {
        let wave =
            |at: f32, length: f32, phase: f32| (std::f32::consts::TAU * at / length + phase).sin();
        (0..count)
            .map(|i| {
                let t = i as f32 / (count - 1) as f32;
                // About how far along the stroke the sample is, canvas pixels.
                let along = 215.0 * t;
                let tremor = 0.35 * wave(along, 5.3, 0.0) + 0.25 * wave(along, 8.1, 1.0);
                let x = 48.0 + 34.0 * wave(t, 1.0 / 1.5, 0.0) + tremor;
                let y = 12.0 + 76.0 * t + 0.3 * wave(along, 6.7, 2.0);
                let shiver = if i % 2 == 0 { 0.03 } else { -0.03 };
                let pen = PenSample {
                    pressure: 0.55 + 0.25 * wave(t, 0.9, 0.5) + shiver,
                    tilt: Some((0.3, -0.2)),
                };
                ((x, y), pen)
            })
            .collect()
    }

    /// Begins a stroke with the first of `samples` and extends it with the rest, 5 ms apart.
    fn feed(e: &mut Editor, samples: &[((f32, f32), PenSample)]) {
        let t0 = Instant::now();
        e.begin_stroke(samples[0].0, samples[0].1, t0).unwrap();
        for (i, (p, pen)) in samples.iter().enumerate().skip(1) {
            e.extend_stroke(*p, *pen, t0 + Duration::from_millis(5 * i as u64));
        }
    }

    /// What lifting the pen now would commit, and the pen's own points it is made of (with
    /// the averaging stabilizer).
    fn lifted(e: &Editor) -> (Vec<Stroke>, Vec<StrokePoint>) {
        let mut live = e.live.clone().unwrap();
        let strokes = finish(&mut live, e.view.zoom, e.drawing().symmetry_axis());
        (strokes, live.averaged.map(|a| a.pen).unwrap_or_default())
    }

    #[test]
    fn the_averaging_stabilizer_is_each_brushs_default_and_classic_smoothing_its_option() {
        let mut e = editor();
        for brush in BrushKind::ALL {
            assert!(
                !BrushSettings::default_for(brush).classic_smoothing,
                "{brush:?}"
            );
            assert!(!e.brush_settings(brush).classic_smoothing);
        }
        // The switch is the current brush's alone, and comes back with its presets.
        e.set_tool(Tool::Brush(BrushKind::Pencil));
        e.set_classic_smoothing(true);
        assert!(e.brush_settings(BrushKind::Pencil).classic_smoothing);
        assert!(!e.brush_settings(BrushKind::Ink).classic_smoothing);
        let presets = e.brush_presets();
        let mut other = editor();
        other.set_brush_presets(presets);
        assert!(other.brush_settings(BrushKind::Pencil).classic_smoothing);
        e.set_classic_smoothing(false);
        assert_eq!(e.brush_presets(), BrushSettings::defaults());
        // A stroke takes the averaging side only where it has something to do.
        let side = |e: &mut Editor| {
            e.begin_stroke((20.0, 20.0), PEN, Instant::now()).unwrap();
            let averaged = e.live.as_ref().unwrap().averaged.is_some();
            e.cancel_stroke();
            averaged
        };
        assert!(side(&mut e));
        e.set_smoothing(0.0);
        assert!(!side(&mut e), "smoothing 0 stores the pen's points raw");
        e.set_smoothing(0.6);
        assert!(side(&mut e));
        e.set_classic_smoothing(true);
        assert!(
            !side(&mut e),
            "classic smoothing steadies nothing along the stroke"
        );
    }

    #[test]
    fn the_averaging_stabilizer_stores_its_rule_of_the_pens_points() {
        // Fed sample by sample, with points settling behind the pen and segments drawn for
        // good on the way, the stroke committed is the rule over the whole stroke of the
        // pen's points, to the bit, and so is what lifting the pen would commit at any time.
        let samples = shaky(240);
        for (zoom, amount) in [
            (None, 0.2),
            (Some(0.6), 0.2),
            (None, 0.05),
            (None, 0.6),
            (Some(1.0), 1.0),
        ] {
            for symmetry in [false, true] {
                let mut e = editor();
                e.set_tool(Tool::Brush(BrushKind::Marker));
                e.set_smoothing(amount);
                if let Some(zoom) = zoom {
                    e.view.zoom = zoom;
                }
                if symmetry {
                    e.toggle_symmetry();
                }
                let what = format!(
                    "zoom {}, smoothing {amount}, symmetry {symmetry}",
                    e.view.zoom
                );
                let rule = Averaging::for_smoothing(amount).unwrap();
                let (zoom, axis) = (e.view.zoom, e.drawing().symmetry_axis());
                feed(&mut e, &samples[..60]);
                let (strokes, pen) = lifted(&e);
                assert_eq!(
                    strokes[0].points,
                    crate::steady::steady(&pen, zoom, rule),
                    "{what}"
                );
                feed_more(&mut e, &samples, 60);
                let live = e.live.as_ref().unwrap();
                let settled = live.averaged.as_ref().unwrap().steadier.settled();
                assert!(
                    settled > 30 && live.drawn > 20,
                    "{what}: {settled}, {}",
                    live.drawn
                );
                // A segment drawn for good reads settled points only (up to three ahead).
                assert!(live.drawn + crate::smoothing::REACH.1 <= settled, "{what}");
                let (strokes, pen) = lifted(&e);
                let whole = crate::steady::steady(&pen, zoom, rule);
                assert_eq!(strokes[0].points, whole, "{what}");
                // The pen's points are not what is stored: they are steadied.
                assert_eq!(pen.len(), whole.len());
                let moved = pen.iter().zip(&whole).filter(|(a, b)| a != b).count();
                assert!(moved > pen.len() / 4, "{what}: {moved} of {}", pen.len());
                e.end_stroke();
                assert_eq!(e.drawing().layers[0].strokes, strokes, "{what}");
                // The mirror image is the exact mirror of the steadied stroke.
                assert_eq!(strokes.len(), if symmetry { 2 } else { 1 });
                if let [main, image] = strokes.as_slice() {
                    assert_eq!(main.points.len(), image.points.len());
                    for (a, b) in main.points.iter().zip(&image.points) {
                        assert_eq!(*b, mirrored(*a, axis), "{what}");
                    }
                }
            }
        }
    }

    /// Extends the stroke being drawn with `samples[from..]`, as [`feed`] would have.
    fn feed_more(e: &mut Editor, samples: &[((f32, f32), PenSample)], from: usize) {
        let t0 = e.live.as_ref().unwrap().started;
        for (i, (p, pen)) in samples.iter().enumerate().skip(from) {
            e.extend_stroke(*p, *pen, t0 + Duration::from_millis(5 * i as u64));
        }
    }

    #[test]
    fn the_averaging_stabilizer_steadies_what_classic_smoothing_stores() {
        // The two stabilizers follow the pen alike (the jitter filter, and above a smoothing
        // of 20 the pulled string) and keep the same points: at every smoothing the averaging
        // one steadies exactly the points classic smoothing stores, with the lengths of the
        // default from 20 on.
        let samples = shaky(200);
        let mut classic_at = Vec::new();
        for amount in [0.1, crate::feel::ONE_EURO_SHARE, 0.6, 1.0] {
            let stored = |classic: bool| {
                let mut e = editor();
                e.set_smoothing(amount);
                e.set_classic_smoothing(classic);
                feed(&mut e, &samples);
                e.end_stroke();
                (e.drawing().layers[0].strokes[0].clone(), e.view.zoom)
            };
            let (string, zoom) = stored(true);
            let (averaged, _) = stored(false);
            let rule = Averaging::for_smoothing(amount).unwrap();
            if amount >= crate::feel::ONE_EURO_SHARE {
                assert_eq!(Some(rule), Averaging::for_smoothing(1.0), "{amount}");
            }
            assert_eq!(
                averaged.points,
                crate::steady::steady(&string.points, zoom, rule),
                "smoothing {amount}"
            );
            assert_ne!(averaged.points, string.points);
            // The line is steadier: the shiver of its pressure is evened out.
            let rough = |points: &[StrokePoint]| {
                points
                    .windows(3)
                    .map(|w| (w[1].pressure - f32::midpoint(w[0].pressure, w[2].pressure)).abs())
                    .sum::<f32>()
            };
            assert!(
                rough(&averaged.points) < 0.5 * rough(&string.points),
                "smoothing {amount}: {} from {}",
                rough(&averaged.points),
                rough(&string.points)
            );
            classic_at.push(string.points);
        }
        // Above 20 the string is there in both: the points steadied at 60 and 100 are not
        // the ones of 20 (the string trails the pen and leaves fewer of them).
        assert!(classic_at[2].len() < classic_at[1].len());
        assert!(classic_at[3].len() < classic_at[2].len());
        // At a smoothing of 0 both store the pen's samples as they came.
        let raw = |classic: bool| {
            let mut e = editor();
            e.set_smoothing(0.0);
            e.set_classic_smoothing(classic);
            feed(&mut e, &samples);
            e.end_stroke();
            e.drawing().layers[0].strokes[0].clone()
        };
        assert_eq!(raw(false), raw(true));
        let first = StrokePoint {
            x: samples[0].0.0,
            y: samples[0].0.1,
            pressure: samples[0].1.pressure,
            tilt: samples[0].1.tilt,
        }
        .quantized();
        assert_eq!(raw(false).points[0], first);
    }

    #[test]
    fn the_tiles_are_told_how_many_points_no_longer_move() {
        // `LayerCache::live_fixed` is what the screen-resolution tiles keep the spans of
        // (`Detail::update_live`): with the averaging stabilizer, the points it has settled,
        // fewer than the stroke has and more as it grows. Where no stored point moves, every
        // point counts.
        let samples = shaky(240);
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Marker));
        feed(&mut e, &samples[..1]);
        let (mut last, mut grew) = (0, 0);
        for i in 1..samples.len() {
            feed_more(&mut e, &samples[..=i], i);
            let live = e.live.as_ref().unwrap();
            let settled = live.averaged.as_ref().unwrap().steadier.settled();
            assert_eq!(e.cache().live_fixed(), settled, "sample {i}");
            assert!(settled < live.stroke.points.len(), "sample {i}");
            assert!(settled >= last, "sample {i}: {settled} after {last}");
            grew += usize::from(settled > last);
            last = settled;
        }
        assert!(last > 100 && grew > 50, "{last} settled, grew {grew} times");
        e.end_stroke();
        assert_eq!(e.cache().live_fixed(), usize::MAX, "after the lift");
        for (amount, classic) in [
            (crate::feel::ONE_EURO_SHARE, true),
            (1.0, true),
            (0.0, false),
        ] {
            let mut e = editor();
            e.set_smoothing(amount);
            e.set_classic_smoothing(classic);
            feed(&mut e, &samples[..1]);
            for i in 1..samples.len() {
                feed_more(&mut e, &samples[..=i], i);
                assert!(e.live.as_ref().unwrap().averaged.is_none());
                assert_eq!(
                    e.cache().live_fixed(),
                    usize::MAX,
                    "smoothing {amount}, classic smoothing {classic}, sample {i}"
                );
            }
            e.end_stroke();
        }
    }

    /// The largest difference of any byte of two pixmaps of one size.
    fn worst_byte(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> u8 {
        a.data()
            .iter()
            .zip(b.data())
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn what_is_drawn_for_good_is_the_committed_stroke_whatever_the_pen_does_next() {
        // While the stroke is drawn, the live state holds the segments drawn for good. Each
        // of them must already be the committed stroke's, though the points behind the pen
        // were still moving when it was drawn: the state at any moment is the committed
        // stroke's first segments, to the byte, and the last frame is the committed stroke.
        let samples = shaky(240);
        for brush in [
            BrushKind::Ink,
            BrushKind::Pencil,
            BrushKind::Marker,
            BrushKind::Airbrush,
        ] {
            // (At 70 % and a smoothing of 100 the string, 23 canvas pixels long there, cuts
            // the stroke to 89 px. The tapered marker's start (25 px) is whole from 83 px on,
            // which classic smoothing reaches at the 200th of the 240 samples and the
            // averaging one, whose length behind the pen is known only to within its limit,
            // not before the pen lifts: nothing would be drawn for good to check. 100 % and
            // 60 % take its place.)
            for (zoom, amount, symmetry) in [
                (None, 0.2, false),
                (None, 0.2, true),
                (Some(1.0), 1.0, false),
                (Some(0.7), 0.6, false),
                (Some(3.0), 0.5, true),
            ] {
                let mut e = editor();
                e.set_tool(Tool::Brush(brush));
                e.set_smoothing(amount);
                if brush == BrushKind::Airbrush {
                    // Narrow enough to stay clear of the mirror image.
                    e.set_size(16.0);
                }
                if brush == BrushKind::Marker {
                    e.set_size(10.0);
                    e.set_taper(true);
                }
                if let Some(zoom) = zoom {
                    e.view.zoom = zoom;
                }
                if symmetry {
                    e.toggle_symmetry();
                }
                let what = format!(
                    "{brush:?}, zoom {}, smoothing {amount}, symmetry {symmetry}",
                    e.view.zoom
                );
                feed(&mut e, &samples[..1]);
                let mut moments = Vec::new();
                for at in (20..samples.len()).step_by(20) {
                    feed_more(&mut e, &samples[..at], at - 20);
                    let drawn = e.live.as_ref().unwrap().drawn;
                    moments.push((drawn, e.cache().live_scratch().unwrap().clone()));
                }
                feed_more(&mut e, &samples, samples.len() - 20);
                let frame = e.cache().active_pixels().unwrap().clone();
                e.end_stroke();
                assert_eq!(
                    worst_byte(&frame, e.cache().active_pixels().unwrap()),
                    0,
                    "{what}: lifting the pen changes the picture"
                );
                let strokes = &e.drawing().layers[0].strokes;
                let most = moments.iter().map(|(drawn, _)| *drawn).max().unwrap();
                assert!(most > 40, "{what}: {most} segments drawn for good");
                for (drawn, state) in &moments {
                    let mut want = tiny_skia::Pixmap::new(200, 100).unwrap();
                    for stroke in strokes {
                        let arc = outline::arc_prefix(&stroke.points);
                        let mut walker = SpineWalker::new();
                        for i in 0..*drawn {
                            raster::draw_segment(
                                &mut want,
                                &mut walker,
                                raster::BrushParams::of(stroke),
                                &live_ctx(&stroke.points, &arc, false),
                                i,
                            );
                        }
                    }
                    assert_eq!(
                        worst_byte(&want, state),
                        0,
                        "{what}: the first {drawn} segments changed after they were drawn"
                    );
                }
            }
        }
    }

    #[test]
    fn lifting_the_pen_at_any_moment_changes_no_pixel() {
        // The same shaky stroke, lifted after more and more of it: what shows before the pen
        // lifts is what it commits, with either stabilizer.
        let path: Vec<(f32, f32)> = shaky(240).iter().map(|(p, _)| *p).collect();
        for (brush, amount, classic) in [
            (BrushKind::Ink, 0.2, false),
            (BrushKind::Pencil, 0.2, false),
            (BrushKind::Ink, 0.7, false),
            (BrushKind::Ink, 0.7, true),
            (BrushKind::Marker, 1.0, false),
        ] {
            for k in [5, 9, 23, 40, 77, 131, 180, 240] {
                let mut e = editor();
                e.set_tool(Tool::Brush(brush));
                e.set_smoothing(amount);
                e.set_classic_smoothing(classic);
                let worst = live_against_commit(&mut e, &path[..k]);
                assert_eq!(
                    worst, 0,
                    "{brush:?}, smoothing {amount}, classic smoothing {classic}, {k} samples"
                );
            }
        }
    }

    #[test]
    fn a_taper_settles_on_a_length_the_stroke_cannot_lose() {
        // A tapered stroke's segments are drawn for good once the tapers can no longer reach
        // them, which is a matter of the stroke's length. With the averaging stabilizer the
        // length of the part behind the pen still changes a little either way while its
        // points settle, and the pen may step back before it lifts. Strokes of every length
        // around those thresholds (a 6 px pen's start taper is whole from 50 px on, a 12 px
        // pen's end taper is 30 px long), each lifted after a step forward and most of a
        // step back: the last frame is always the committed stroke.
        let shaky_line = |length: f32| -> Vec<(f32, f32)> {
            let n = (length / 0.8) as usize;
            let mut path: Vec<(f32, f32)> = (0..=n)
                .map(|i| {
                    let x = 0.8 * i as f32;
                    let tremor = 0.4 * (x * 1.3).sin() + 0.3 * (x * 0.83 + 1.0).sin();
                    (12.0 + x, 50.0 + tremor)
                })
                .collect();
            let last = path[path.len() - 1];
            path.push((last.0 + 1.1, last.1 + 0.2));
            path.push((last.0 + 0.2, last.1 - 0.1));
            path
        };
        for (size, lengths) in [(6.0, 440..560), (12.0, 420..520)] {
            for tenths in lengths.step_by(3) {
                let mut e = editor();
                e.set_size(size);
                assert!(e.brush_settings(BrushKind::Ink).taper);
                let length = tenths as f32 / 10.0;
                let worst = live_against_commit(&mut e, &shaky_line(length));
                assert_eq!(worst, 0, "a {size} px pen, {length} px");
            }
        }
    }

    #[test]
    fn a_late_first_contact_is_followed_by_points_that_had_settled() {
        // A tapered pen's first segment waits until the stroke is long enough for its start
        // taper, so the press's pressure can still be corrected when the stabilizer has
        // settled the first points: they are worked out again with the corrected pressure.
        let samples = shaky(240);
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Ink));
        assert!(e.brush_settings(BrushKind::Ink).taper);
        let mut hovering = samples[..48].to_vec();
        hovering[0].1.pressure = 0.0;
        feed(&mut e, &hovering);
        let live = e.live.as_ref().unwrap();
        let settled = live.averaged.as_ref().unwrap().steadier.settled();
        assert!(
            settled > 4 && live.drawn == 0,
            "{settled} settled, {} drawn",
            live.drawn
        );
        let before = live.stroke.points[1].pressure;
        e.correct_first_pressure(pen(0.95));
        let live = e.live.as_ref().unwrap();
        // The press and the points after it that were lighter are raised, and the steadied
        // pressures follow: the stored stroke is the rule of the corrected points.
        assert_eq!(live.stroke.points[0].pressure, 0.95);
        assert!(live.stroke.points[1].pressure > before + 0.05);
        let (strokes, pen_points) = lifted(&e);
        assert!(
            pen_points[..3].iter().all(|p| p.pressure == 0.95),
            "{:?}",
            &pen_points[..3]
        );
        let rule = Averaging::for_smoothing(crate::feel::ONE_EURO_SHARE).unwrap();
        assert_eq!(
            strokes[0].points,
            crate::steady::steady(&pen_points, e.view.zoom, rule)
        );
        let frame = e.cache().active_pixels().unwrap().clone();
        e.end_stroke();
        assert_eq!(worst_byte(&frame, e.cache().active_pixels().unwrap()), 0);
        assert_eq!(e.drawing().layers[0].strokes, strokes);
    }

    #[test]
    fn a_correction_that_leaves_the_pens_points_as_they_were_leaves_the_stored_ones_too() {
        // With the averaging stabilizer a late first contact sets the pen's own points, and
        // the stored ones are steadied from them. A correction to the pressure the press
        // already had, over points whose pressure was a hair lighter (stored as the same
        // value), changes no point of the pen's: no stored point may change either, settled
        // or not, and lifting the pen stores the rule of the pen's points.
        let mut samples = shaky(240);
        samples[0].1.pressure = 0.6;
        for sample in &mut samples[1..8] {
            sample.1.pressure = 0.5999;
        }
        samples[8].1.pressure = 0.7;
        let mut e = editor();
        e.set_tool(Tool::Brush(BrushKind::Ink));
        assert!(e.brush_settings(BrushKind::Ink).taper);
        feed(&mut e, &samples[..48]);
        let live = e.live.as_ref().unwrap();
        let settled = live.averaged.as_ref().unwrap().steadier.settled();
        assert!(
            settled > 8 && live.drawn == 0,
            "{settled} settled, {} drawn",
            live.drawn
        );
        let (before, pens) = (live.stroke.points.clone(), lifted(&e).1);
        assert!(pens[1..8].iter().all(|p| p.pressure == 0.6), "{pens:?}");
        assert!(
            before[1..8].iter().any(|p| p.pressure != 0.6),
            "the steadied pressures are not the pen's: {before:?}"
        );
        e.correct_first_pressure(pen(0.6));
        let live = e.live.as_ref().unwrap();
        assert_eq!(live.stroke.points, before);
        let (strokes, pen_points) = lifted(&e);
        assert_eq!(pen_points, pens);
        let rule = Averaging::for_smoothing(crate::feel::ONE_EURO_SHARE).unwrap();
        assert_eq!(
            strokes[0].points,
            crate::steady::steady(&pen_points, e.view.zoom, rule)
        );
        let frame = e.cache().active_pixels().unwrap().clone();
        e.end_stroke();
        assert_eq!(worst_byte(&frame, e.cache().active_pixels().unwrap()), 0);
        assert_eq!(e.drawing().layers[0].strokes, strokes);
    }

    #[test]
    fn strokes_of_every_kind_store_the_rule_and_show_what_they_commit() {
        // Thirty strokes drawn as no script would: any brush, smoothing, zoom and stabilizer,
        // with or without symmetry and tapers, wandering with tremor, sharp turns, pauses,
        // samples that share a time, a press known late and corrected at any moment, a pen-up
        // without pressure. Each time, what lifting the pen would commit is what it commits,
        // the averaging stabilizer's stroke is its rule over the pen's points, and the last
        // frame is the committed stroke.
        let mut state = 0x243f_6a88_85a3_08d3_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        let (mut settled, mut drawn, mut corrected, mut averaged) = (0, 0, 0, 0);
        for round in 0..30 {
            let brush = BrushKind::ALL[(next() * 5.0) as usize % 5];
            let amount = [0.2, 0.2, 0.05, 0.1, 0.35, 0.6, 1.0][(next() * 7.0) as usize % 7];
            let zoom = [1.84, 1.0, 0.5, 3.0, 0.25][(next() * 5.0) as usize % 5];
            let (symmetry, classic) = (next() < 0.3, next() < 0.25);
            let mut e = editor();
            e.view.zoom = zoom;
            if brush == BrushKind::Eraser {
                // Something to erase.
                e.set_tool(Tool::Brush(BrushKind::Marker));
                draw(&mut e, (5.0, 50.0), (95.0, 50.0));
            }
            e.set_tool(Tool::Brush(brush));
            e.set_smoothing(amount);
            e.set_classic_smoothing(classic);
            if brush != BrushKind::Ink && brush != BrushKind::Pencil {
                e.set_size(4.0 + 14.0 * next());
            }
            if next() < 0.5 {
                e.set_taper(next() < 0.5);
            }
            if symmetry {
                e.toggle_symmetry();
            }
            let samples = 20 + (next() * 260.0) as usize;
            let stride = 0.15 + 1.6 * next() * next();
            let tremor = 0.5 * next();
            let what = format!(
                "stroke {round}: {brush:?}, smoothing {amount}, zoom {zoom}, symmetry \
                 {symmetry}, classic smoothing {classic}, {samples} samples"
            );
            let (mut x, mut y) = (20.0 + 50.0 * next(), 20.0 + 60.0 * next());
            let (mut heading, mut pressure) = (next() * std::f32::consts::TAU, 0.2 + 0.6 * next());
            let (t0, mut ms) = (Instant::now(), 0);
            // A third of the presses arrive without pressure, and two in five are corrected
            // somewhere in the first samples; three in ten strokes end with a pen-up at 0.
            let pressed = if next() < 0.3 { 0.0 } else { pressure };
            e.begin_stroke((x, y), pen(pressed), t0).unwrap();
            let correct_at = (next() < 0.4).then(|| 1 + (next() * 40.0) as usize);
            let lifts_at_zero = next() < 0.3;
            for i in 1..samples {
                heading += 0.3 * (next() - 0.5);
                if next() < 0.04 {
                    heading += 2.0 + 2.0 * next();
                }
                let step = if next() < 0.1 {
                    0.0
                } else {
                    stride * (0.3 + 1.4 * next())
                };
                x = (x + heading.cos() * step + tremor * (next() - 0.5)).clamp(4.0, 96.0);
                y = (y + heading.sin() * step + tremor * (next() - 0.5)).clamp(4.0, 96.0);
                pressure = (pressure + 0.08 * (next() - 0.5)).clamp(0.03, 1.0);
                ms += if next() < 0.2 { 0 } else { 5 };
                let sample = PenSample {
                    pressure: if lifts_at_zero && i + 1 == samples {
                        0.0
                    } else {
                        pressure
                    },
                    tilt: (next() < 0.5).then_some((0.25, -0.5)),
                };
                e.extend_stroke((x, y), sample, t0 + Duration::from_millis(ms));
                if correct_at == Some(i) {
                    e.correct_first_pressure(pen(0.2 + 0.7 * next()));
                    corrected += 1;
                }
            }
            let live = e.live.as_ref().unwrap();
            settled += live.averaged.as_ref().map_or(0, |a| a.steadier.settled());
            drawn += live.drawn;
            let (strokes, pen_points) = lifted(&e);
            if live.averaged.is_some() && strokes[0].points.len() > 1 {
                let rule = Averaging::for_smoothing(amount).unwrap();
                assert_eq!(
                    strokes[0].points,
                    crate::steady::steady(&pen_points, zoom, rule),
                    "{what}"
                );
                averaged += 1;
            }
            let frame = e.cache().active_pixels().unwrap().clone();
            let before = e.drawing().layers[0].strokes.len();
            e.end_stroke();
            assert_eq!(
                &e.drawing().layers[0].strokes[before..],
                strokes.as_slice(),
                "{what}"
            );
            // (Where a stroke and its mirror image overlap, the live state keeps the stronger
            // of the two and the commit draws one over the other.)
            if !symmetry {
                assert_eq!(
                    worst_byte(&frame, e.cache().active_pixels().unwrap()),
                    0,
                    "{what}"
                );
            }
        }
        // The strokes were of the kinds meant: steadied, settling, drawn for good, corrected.
        assert!(
            averaged >= 15 && settled > 300 && drawn > 500 && corrected >= 5,
            "{averaged} averaged, {settled} settled, {drawn} drawn, {corrected} corrected"
        );
    }

    // ------------------------------------------------------------ pages, groups (step B)

    fn names(e: &Editor) -> Vec<String> {
        e.notebook().pages.iter().map(|p| p.name.clone()).collect()
    }

    #[test]
    fn page_crud_moves_the_current_page_and_keeps_one_page() {
        let mut e = editor();
        assert_eq!((e.page_count(), e.page()), (1, 0));
        assert!(!e.delete_page(0), "the only page stays");
        assert_eq!(e.add_page(), 1);
        assert_eq!(names(&e), ["Page 1", "Page 2"]);
        assert_eq!(e.duplicate_page(0), Some(1));
        assert_eq!(names(&e), ["Page 1", "Page 1 copy", "Page 2"]);
        assert!(e.rename_page(1, "  Cover  "));
        assert!(!e.rename_page(1, "   "), "blank names are ignored");
        assert_eq!(e.notebook().pages[1].name, "Cover");
        assert!(e.rename_page(2, &"x".repeat(200)));
        assert_eq!(
            e.notebook().pages[2].name.chars().count(),
            MAX_PAGE_NAME_CHARS
        );
        // Moving a page shows it at its new place.
        assert!(e.move_page(1, 0));
        assert_eq!(e.page(), 0);
        assert_eq!(e.notebook().pages[0].name, "Cover");
        assert!(!e.move_page(0, 9));
        // Deleting the current page shows the page that takes its place.
        assert!(e.set_page(1));
        assert!(e.delete_page(1));
        assert_eq!(e.page_count(), 2);
        assert_eq!(e.page(), 1);
        // Deleting a page before the current one keeps showing the same page.
        let shown = e.notebook().pages[1].id;
        assert!(e.delete_page(0));
        assert_eq!(e.notebook().pages[e.page()].id, shown);
        assert!(e.next_page() || e.page_count() == 1);
        assert!(!e.previous_page() || e.page() == 0);
    }

    #[test]
    fn undoing_a_stroke_of_another_page_shows_that_page() {
        let mut e = editor();
        e.add_page();
        assert_eq!(e.page(), 1);
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        assert!(e.set_page(0));
        let before = e.page_revision(1);
        assert!(e.undo());
        assert_eq!(e.page(), 1, "the undone stroke's page is shown");
        assert_eq!(e.drawing().stroke_count(), 0);
        assert!(e.page_revision(1) > before);
    }

    #[test]
    fn undoing_a_page_delete_brings_it_back_with_its_layers() {
        let mut e = editor();
        e.add_page();
        e.add_layer();
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        let page = e.notebook().pages[1].clone();
        assert!(e.delete_page(1));
        assert_eq!(e.page_count(), 1);
        assert!(e.undo());
        assert_eq!(e.page_count(), 2);
        assert_eq!(e.page(), 1);
        assert_eq!(e.notebook().pages[1], page);
        assert_eq!(e.drawing().layers.len(), 2);
    }

    #[test]
    fn each_page_remembers_its_active_layer() {
        let mut e = editor();
        e.add_layer();
        e.add_layer();
        e.set_active(1);
        e.add_page();
        assert_eq!(e.active(), 0);
        e.add_layer();
        assert_eq!(e.active(), 1);
        assert!(e.set_page(0));
        assert_eq!(e.active(), 1);
        assert!(e.set_page(1));
        assert_eq!(e.active(), 1);
    }

    #[test]
    fn grouping_and_ungrouping_round_trip_with_the_selection_rules() {
        let mut e = editor();
        e.add_layer();
        e.add_layer();
        e.select(StackItem::Layer(0), SelectMode::Replace);
        assert_eq!(e.active(), 0);
        e.select(StackItem::Layer(1), SelectMode::Toggle);
        assert_eq!(e.selection().len(), 2);
        let g = e.group_selection().unwrap();
        assert_eq!(
            e.selection().iter().copied().collect::<Vec<_>>(),
            [StackItem::Group(g)]
        );
        assert_eq!(e.selected_group(), Some(g));
        assert_eq!(e.drawing().group_range(g), Some(0..2));
        assert!(matches!(e.rows()[1], StackRow::Group { id, .. } if id == g));
        // Collapsing hides the group's layers in the panel only.
        e.toggle_collapsed(g);
        assert!(e.is_collapsed(g));
        assert_eq!(e.rows().len(), 2);
        e.toggle_collapsed(g);
        // Selecting a group leaves the active layer as it is.
        let active = e.active();
        e.select(StackItem::Group(g), SelectMode::Replace);
        assert_eq!(e.active(), active);
        // Ungroup: the layers stay in place, the selection goes back to the active layer.
        let order: Vec<String> = e.drawing().layers.iter().map(|l| l.name.clone()).collect();
        assert!(e.ungroup(g));
        assert!(e.drawing().groups.is_empty());
        let after: Vec<String> = e.drawing().layers.iter().map(|l| l.name.clone()).collect();
        assert_eq!(order, after);
        assert_eq!(
            e.selection().iter().copied().collect::<Vec<_>>(),
            [StackItem::Layer(e.active())]
        );
        assert!(e.undo());
        assert!(e.drawing().group(g).is_some());
        assert_eq!(e.selection().len(), 1, "undo resets the selection");
        // Grouping layers of different groups is refused.
        e.select(StackItem::Layer(0), SelectMode::Replace);
        e.select(StackItem::Layer(2), SelectMode::Toggle);
        assert_eq!(e.group_selection(), Err(GroupRefused::NotSiblings));
        // A range click selects the siblings in between.
        e.select(StackItem::Layer(0), SelectMode::Replace);
        e.select(StackItem::Group(g), SelectMode::Range);
        assert_eq!(e.selection().len(), 1, "not siblings: a plain selection");
    }

    #[test]
    fn deleting_the_last_layer_of_a_group_deletes_the_group() {
        let mut e = editor();
        e.add_layer();
        e.select(StackItem::Layer(1), SelectMode::Replace);
        let g = e.group_selection().unwrap();
        assert!(e.delete_layer(1));
        assert!(e.drawing().group(g).is_none());
        assert!(e.undo());
        assert_eq!(e.drawing().layers[1].group, Some(g));
        // A new layer goes into the active layer's group.
        e.set_active(1);
        e.add_layer();
        assert_eq!(e.drawing().layers[2].group, Some(g));
        assert_eq!(e.drawing().group_range(g), Some(1..3));
    }

    #[test]
    fn a_locked_layer_refuses_strokes_and_fills() {
        let mut e = editor();
        e.set_locked(0, true);
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, Instant::now()),
            Err(StrokeRefused::LayerLocked)
        );
        e.set_tool(Tool::Fill);
        assert_eq!(e.fill_at((50.0, 50.0)), Err(StrokeRefused::LayerLocked));
        assert!(e.undo());
        assert!(!e.drawing().layers[0].locked);
    }

    #[test]
    fn the_group_opacity_slider_is_one_undo_step() {
        let mut e = editor();
        e.add_layer();
        e.select(StackItem::Layer(0), SelectMode::Replace);
        e.select(StackItem::Layer(1), SelectMode::Toggle);
        let g = e.group_selection().unwrap();
        let steps = e.history().undo_len();
        for o in [0.9, 0.7, 0.5, 0.3] {
            e.set_group_opacity(g, o);
        }
        assert_eq!(e.history().undo_len(), steps + 1);
        assert_eq!(e.drawing().group(g).unwrap().opacity, 0.3);
        assert!(e.undo());
        assert_eq!(e.drawing().group(g).unwrap().opacity, 1.0);
        e.set_group_visible(g, false);
        assert_eq!(
            e.begin_stroke((10.0, 10.0), PEN, Instant::now()),
            Err(StrokeRefused::LayerHidden)
        );
    }

    #[test]
    fn merge_down_and_flatten_keep_the_active_layer_on_the_result() {
        let mut e = editor();
        draw(&mut e, (20.0, 50.0), (120.0, 50.0));
        e.add_layer();
        draw(&mut e, (20.0, 70.0), (120.0, 70.0));
        assert_eq!(e.merge_down(0), Err(MergeRefused::NoLayerBelow));
        e.merge_down(1).unwrap();
        assert_eq!(e.drawing().layers.len(), 1);
        assert_eq!(e.active(), 0);
        assert_eq!(e.drawing().stroke_count(), 2);
        e.add_layer();
        e.select(StackItem::Layer(0), SelectMode::Replace);
        e.select(StackItem::Layer(1), SelectMode::Toggle);
        let g = e.group_selection().unwrap();
        e.flatten_group(g).unwrap();
        assert_eq!(e.drawing().layers.len(), 1);
        assert!(e.drawing().groups.is_empty());
        assert_eq!(e.drawing().layers[0].name, "Group 1");
        assert!(e.duplicate_layer(0));
        assert_eq!(e.active(), 1);
        assert_eq!(e.drawing().layers[1].name, "Group 1 copy");
    }

    #[test]
    fn restoring_a_page_needs_the_same_canvas_size() {
        let mut e = editor();
        let mut page = e.notebook().pages[0].clone();
        page.drawing.layers[0].name = "Restored".to_owned();
        let mut wrong = page.clone();
        wrong.drawing.width = 50;
        assert!(!e.replace_page(0, wrong));
        assert!(e.replace_page(0, page));
        assert_eq!(e.drawing().layers[0].name, "Restored");
        assert!(e.undo());
        assert_eq!(e.drawing().layers[0].name, "Layer 1");
    }
}
