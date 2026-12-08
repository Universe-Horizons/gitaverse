//! The drawing model: a notebook of pages, each a canvas of layers holding vector strokes.
//!
//! Everything here is plain data with no I/O and no GPUI. Values are quantized when a stroke is
//! committed ([`Stroke::quantize`]), with the precision `drawing.json` stores, so a drawing in
//! memory and the same drawing read back from disk render identically.
//!
//! A [`Notebook`] is the content of one `drawing.json`: its [`Page`]s in the user's order,
//! every page with the notebook's canvas size and paper. A page's canvas is a [`Drawing`]:
//! its layers, bottom first, and its layer [`Group`]s. Groups are a flat model: a layer names
//! its innermost group ([`Layer::group`]) and a group its parent ([`Group::parent`]). Every
//! group's leaf layers form one contiguous range of the layer stack and no group is empty
//! ([`Drawing::normalize_groups`] repairs a drawing that breaks this), so the stacking order
//! stays the plain `layers` order. A group's visibility and opacity multiply into its layers'
//! ([`Drawing::layer_effect`]); groups are not composited as isolated buffers.

use std::collections::BTreeSet;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

pub use crate::stack::{StackItem, StackRow};

/// Default canvas width of a new drawing, in canvas pixels.
pub const DEFAULT_WIDTH: u32 = 2560;
/// Default canvas height of a new drawing, in canvas pixels.
pub const DEFAULT_HEIGHT: u32 = 1600;
/// Largest canvas side accepted when reading a drawing (bounds memory: 8192² RGBA is 256 MiB
/// per buffer, the layer cache holds a handful).
pub const MAX_SIDE: u32 = 8192;
/// Smallest canvas side accepted for a new drawing.
pub const MIN_SIDE: u32 = 16;
/// Most pages a notebook holds (a file with more is refused; extra pages are dropped when
/// normalizing).
pub const MAX_PAGES: usize = 500;
/// How deep layer groups nest (a top-level group is depth 1).
pub const MAX_GROUP_DEPTH: usize = 4;
/// Longest page or group name, in characters, when renaming.
pub const MAX_PAGE_NAME_CHARS: usize = 80;

/// Decimal places kept for coordinates and sizes.
pub const COORD_DECIMALS: u32 = 2;
/// Decimal places kept for pressure, tilt and opacity.
pub const UNIT_DECIMALS: u32 = 3;

/// Rounds `v` to `decimals` places (the precision of `drawing.json`); `-0` becomes `0`.
pub fn quantize(v: f32, decimals: u32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the value came from an f32 and is rounded to fewer digits than f32 holds"
    )]
    let rounded = ((f64::from(v) * scale).round() / scale) as f32;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// An opaque sRGB colour (stroke opacity is separate).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb8 {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb8 {
    /// White.
    pub const WHITE: Self = Self::new(255, 255, 255);
    /// Black.
    pub const BLACK: Self = Self::new(0, 0, 0);

    /// A colour from its channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `#rrggbb`, lower case.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Parses `#rrggbb` (either case).
    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Self::new(channel(0)?, channel(2)?, channel(4)?))
    }
}

impl fmt::Display for Rgb8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// The brushes of v1. The eraser is a brush too: its strokes are stored like any other and
/// rasterized with `destination-out`, so erasing stays vector data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BrushKind {
    /// Graphite on paper: pressure darkens it strongly (faint grey to solid black) and widens
    /// it from half to the full size; a light touch marks only the paper's tooth.
    Pencil,
    /// Solid ink: pressure drives width.
    Ink,
    /// Flat, semi-transparent felt tip that does not darken where it overlaps itself.
    Marker,
    /// Soft radial spray: pressure drives flow.
    Airbrush,
    /// Removes paint from the layer.
    Eraser,
}

impl BrushKind {
    /// Every brush, in tool-rail order.
    pub const ALL: [Self; 5] = [
        Self::Pencil,
        Self::Ink,
        Self::Marker,
        Self::Airbrush,
        Self::Eraser,
    ];

    /// The name stored in `drawing.json`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pencil => "pencil",
            Self::Ink => "ink",
            Self::Marker => "marker",
            Self::Airbrush => "airbrush",
            Self::Eraser => "eraser",
        }
    }

    /// The brush stored as `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.as_str() == name)
    }

    /// The label shown in the tool rail.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pencil => "Pencil",
            Self::Ink => "Ink pen",
            Self::Marker => "Marker",
            Self::Airbrush => "Airbrush",
            Self::Eraser => "Eraser",
        }
    }

    /// The index of the brush in [`BrushKind::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::Pencil => 0,
            Self::Ink => 1,
            Self::Marker => 2,
            Self::Airbrush => 3,
            Self::Eraser => 4,
        }
    }
}

/// What the pen's pressure drives on a brush.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PressureDrives {
    /// The width.
    Size,
    /// The opacity (the flow of the airbrush).
    Opacity,
    /// Both.
    Both,
}

impl PressureDrives {
    /// Every choice, in the order the brush panel shows them.
    pub const ALL: [Self; 3] = [Self::Size, Self::Opacity, Self::Both];

    /// The name stored in `drawing.json` and in the settings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Opacity => "opacity",
            Self::Both => "both",
        }
    }

    /// The choice stored as `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_str() == name)
    }

    /// The label of the brush panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Size => "Size",
            Self::Opacity => "Opacity",
            Self::Both => "Both",
        }
    }

    /// Whether pressure changes the width.
    pub const fn size(self) -> bool {
        matches!(self, Self::Size | Self::Both)
    }

    /// Whether pressure changes the opacity.
    pub const fn opacity(self) -> bool {
        matches!(self, Self::Opacity | Self::Both)
    }
}

/// Which pressure response a stroke was drawn with (see `raster`): stored per stroke, so a
/// stroke keeps its look when the responses change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Engine {
    /// The response of every stroke saved before engine 2 (no `engine` key in
    /// `drawing.json`).
    Classic,
    /// Engine 2: every brush follows pressure clearly (the pencil darkens faster at a writing
    /// grip and narrows to 35 %, the marker's width spans 55 to 100 %, the airbrush reaches its
    /// flow in one pass). Written as `"engine": 2`.
    V2,
    /// Engine 3: the drawn taper that ends in a point ([`Dynamics::taper`]), and the pencil's
    /// and airbrush's own laws (see `law`). Ink, marker and eraser keep engine 2's widths and
    /// tones. Written as `"engine": 3`.
    V3,
    /// Engine 4: the pencil builds up like graphite where a stroke goes over itself (see
    /// `law::Mode::Graphite`): a pixel the stroke covers again after the pen moved on darkens
    /// as if that pass were a stroke of its own. Every width, tone and taper is engine 3's.
    /// Only pencil strokes get it ([`Engine::current`]), so a drawing without new pencil
    /// strokes stays readable by a build that knows engine 3. Written as `"engine": 4`.
    V4,
}

impl Engine {
    /// The engine new strokes of `brush` get: engine 4 for the pencil (the only brush it
    /// changes), engine 3 for the others, so their strokes are written as before.
    pub const fn current(brush: BrushKind) -> Self {
        match brush {
            BrushKind::Pencil => Self::V4,
            BrushKind::Ink | BrushKind::Marker | BrushKind::Airbrush | BrushKind::Eraser => {
                Self::V3
            }
        }
    }

    /// The number stored in `drawing.json`.
    pub const fn number(self) -> u32 {
        match self {
            Self::Classic => 1,
            Self::V2 => 2,
            Self::V3 => 3,
            Self::V4 => 4,
        }
    }

    /// The engine stored as `n`, `None` for a number this build does not know.
    pub const fn from_number(n: u32) -> Option<Self> {
        match n {
            1 => Some(Self::Classic),
            2 => Some(Self::V2),
            3 => Some(Self::V3),
            4 => Some(Self::V4),
            _ => None,
        }
    }
}

/// How long a stroke's tapered ends are, in brush sizes: 1 to 8 in steps of half a size, 2.5 by
/// default. Stored per stroke (as `taper_length`, see [`Dynamics`]), so a stroke keeps its look
/// when the brush's setting changes later. Held as a count of half sizes, so it is exact,
/// ordered and hashable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaperLength(u8);

impl TaperLength {
    /// The shortest taper, 1 brush size.
    pub const MIN: Self = Self(2);
    /// The longest taper, 8 brush sizes.
    pub const MAX: Self = Self(16);
    /// The length every stroke had before it was a setting, 2.5 brush sizes.
    pub const DEFAULT: Self = Self(5);
    /// What one step of the setting changes, in brush sizes.
    pub const STEP: f32 = 0.5;

    /// The length in brush sizes.
    pub fn sizes(self) -> f32 {
        f32::from(self.0) * Self::STEP
    }

    /// The length of exactly `sizes` brush sizes: `None` unless it is a multiple of
    /// [`TaperLength::STEP`] from [`TaperLength::MIN`] to [`TaperLength::MAX`] (the file format
    /// refuses any other).
    pub fn from_sizes(sizes: f32) -> Option<Self> {
        let halves = sizes / Self::STEP;
        let n = halves.round();
        // Bit for bit: a multiple of the step is exact in `f32`, anything else is not a length.
        let in_range = (f32::from(Self::MIN.0)..=f32::from(Self::MAX.0)).contains(&n);
        (halves.to_bits() == n.to_bits() && in_range).then(|| Self::nearest(sizes))
    }

    /// The length nearest to `sizes` brush sizes, clamped to the range (a number that is no
    /// number is the default).
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a value from 2 to 16, rounded"
    )]
    pub fn nearest(sizes: f32) -> Self {
        if sizes.is_nan() {
            return Self::DEFAULT;
        }
        let halves = (sizes / Self::STEP)
            .round()
            .clamp(f32::from(Self::MIN.0), f32::from(Self::MAX.0));
        Self(halves as u8)
    }

    /// Whether this is the default length (the one a stroke is written without).
    pub const fn is_default(self) -> bool {
        self.0 == Self::DEFAULT.0
    }

    /// Where the length sits in its range, 0 (the shortest) to 1 (the longest): a slider's
    /// position.
    pub fn fraction(self) -> f32 {
        (self.sizes() - Self::MIN.sizes()) / (Self::MAX.sizes() - Self::MIN.sizes())
    }

    /// The length at position `t` of its range, 0 to 1 (clamped), rounded to a step.
    pub fn from_fraction(t: f32) -> Self {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        Self::nearest(Self::MIN.sizes() + t * (Self::MAX.sizes() - Self::MIN.sizes()))
    }
}

impl Default for TaperLength {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How a stroke responds to the pen: what pressure drives, whether the pen's tilt broadens
/// and softens it (pencil shading), and the response's engine. Stored per stroke, so a stroke
/// renders the same whatever the brush settings became; strokes of the first format version
/// have the brush's [`Dynamics::classic`] response, which is not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dynamics {
    /// What pressure drives.
    pub pressure: PressureDrives,
    /// Tilt broadens and softens the stroke (when the points carry tilt).
    pub tilt: bool,
    /// The pressure response's engine.
    pub engine: Engine,
    /// The stroke's ends taper to a point, drawn from its length (engine 3; strokes of
    /// engines 1 and 2 had their tapers baked into their stored pressures). Written as
    /// `+taper`.
    pub taper: bool,
    /// How long the tapered ends are ([`Dynamics::taper`]), in brush sizes. It matters only
    /// with the taper on, and is the default [`TaperLength::DEFAULT`] without it. Written as the
    /// stroke's `taper_length`, and only when it is not the default.
    pub taper_length: TaperLength,
}

impl Dynamics {
    /// The response every stroke had before dynamics were stored: the pencil's pressure drives
    /// width and darkness (a strong darkening, the width from 50 to 100 %, and paper tooth at
    /// a light touch), the airbrush's its flow, the others' their width; no tilt.
    pub const fn classic(brush: BrushKind) -> Self {
        Self {
            pressure: match brush {
                BrushKind::Pencil => PressureDrives::Both,
                BrushKind::Airbrush => PressureDrives::Opacity,
                BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => PressureDrives::Size,
            },
            tilt: false,
            engine: Engine::Classic,
            taper: false,
            taper_length: TaperLength::DEFAULT,
        }
    }

    /// The response a new stroke of `brush` gets by default, with the brush's current engine
    /// ([`Engine::current`]): pressure drives
    /// both width and opacity on the pencil and the airbrush, and the width on the ink pen, the
    /// marker and the eraser (a wide marker whose tone followed pressure would show its dabs
    /// where it turns or crosses itself; its width follows pressure from 40 % instead). Tilt
    /// shading is off for every brush (it is a choice for shading with the pencil's side;
    /// strokes saved with it keep it).
    pub const fn default_for(brush: BrushKind) -> Self {
        Self {
            pressure: match brush {
                BrushKind::Pencil | BrushKind::Airbrush => PressureDrives::Both,
                BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => PressureDrives::Size,
            },
            tilt: false,
            engine: Engine::current(brush),
            taper: false,
            taper_length: TaperLength::DEFAULT,
        }
    }

    /// These dynamics with the ends tapered or not (the length is kept with the taper on and
    /// is the default without it, so strokes that look alike compare equal).
    #[must_use]
    pub fn with_taper(self, on: bool) -> Self {
        Self {
            taper: on,
            taper_length: if on {
                self.taper_length
            } else {
                TaperLength::DEFAULT
            },
            ..self
        }
    }

    /// Whether what pressure drives, the tilt shading and the taper are the brush's classic
    /// ones (the engine aside): `drawing.json` then has no `dynamics` key.
    pub fn classic_drives(self, brush: BrushKind) -> bool {
        let c = Self::classic(brush);
        self.pressure == c.pressure && self.tilt == c.tilt && !self.taper
    }

    /// The `dynamics` value of `drawing.json`: `size`, `opacity` or `both`, then `+tilt` when
    /// tilt shades and `+taper` when the ends taper (in that order).
    pub fn to_name(self) -> String {
        let mut name = self.pressure.as_str().to_owned();
        if self.tilt {
            name.push_str("+tilt");
        }
        if self.taper {
            name.push_str("+taper");
        }
        name
    }

    /// Parses a `dynamics` value ([`Dynamics::to_name`], in exactly that order), with the
    /// classic engine (the engine is a key of its own).
    pub fn from_name(name: &str) -> Option<Self> {
        let (rest, taper) = match name.strip_suffix("+taper") {
            Some(p) => (p, true),
            None => (name, false),
        };
        let (pressure, tilt) = match rest.strip_suffix("+tilt") {
            Some(p) => (p, true),
            None => (rest, false),
        };
        Some(Self {
            pressure: PressureDrives::from_name(pressure)?,
            tilt,
            engine: Engine::Classic,
            taper,
            taper_length: TaperLength::DEFAULT,
        })
    }
}

/// One input sample of a stroke, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StrokePoint {
    /// Horizontal position.
    pub x: f32,
    /// Vertical position.
    pub y: f32,
    /// Pen pressure, 0 to 1 (simulated from speed without a tablet).
    pub pressure: f32,
    /// Pen tilt, each axis -1 to 1, when the tablet reports it.
    pub tilt: Option<(f32, f32)>,
}

impl StrokePoint {
    /// A point without tilt.
    pub const fn new(x: f32, y: f32, pressure: f32) -> Self {
        Self {
            x,
            y,
            pressure,
            tilt: None,
        }
    }

    /// The point with the stored precision.
    #[must_use]
    pub fn quantized(self) -> Self {
        Self {
            x: quantize(self.x, COORD_DECIMALS),
            y: quantize(self.y, COORD_DECIMALS),
            pressure: quantize(self.pressure.clamp(0.0, 1.0), UNIT_DECIMALS),
            tilt: self.tilt.map(|(tx, ty)| {
                (
                    quantize(tx.clamp(-1.0, 1.0), UNIT_DECIMALS),
                    quantize(ty.clamp(-1.0, 1.0), UNIT_DECIMALS),
                )
            }),
        }
    }
}

/// A paint-bucket fill (G): the pixels it painted, stored as runs over their bounding box, with
/// the seed, tolerance and sampling it was made with (kept for reference: the runs are what is
/// drawn, so a fill renders the same whatever the layers under it became).
///
/// `runs` alternate between pixels left alone and pixels painted, starting with pixels left
/// alone, in row-major order over `width` × `height` from `(x, y)`. A trailing run of pixels
/// left alone is not stored and no other run is empty, so one region has one encoding: a fill
/// of a whole 2560 × 1600 canvas is `[0, 4096000]`.
#[derive(Debug, Clone, PartialEq)]
pub struct FillRegion {
    /// The pixel clicked.
    pub seed: (u32, u32),
    /// How far a colour may be from the seed's and still be filled, 0 to 1.
    pub tolerance: f32,
    /// Whether the colours were sampled from every visible layer (`false`: the active layer).
    pub sample_all: bool,
    /// Left of the bounding box.
    pub x: u32,
    /// Top of the bounding box.
    pub y: u32,
    /// Width of the bounding box.
    pub width: u32,
    /// Height of the bounding box.
    pub height: u32,
    /// Alternating run lengths: left alone, painted, left alone, ...
    pub runs: Vec<u32>,
}

/// A row span of painted pixels: `y`, and `x0..x1`.
pub type Span = (u32, u32, u32);

impl FillRegion {
    /// The region of a `width` × `height` mask at `(x, y)` (`mask[row * width + col]`), its runs
    /// in the canonical form.
    pub fn from_mask(
        origin: (u32, u32),
        size: (u32, u32),
        mask: impl IntoIterator<Item = bool>,
    ) -> Self {
        let mut runs = Vec::new();
        let mut on = false;
        let mut len: u32 = 0;
        for m in mask {
            if m == on {
                len += 1;
            } else {
                runs.push(len);
                on = m;
                len = 1;
            }
        }
        if on {
            runs.push(len);
        }
        Self {
            seed: origin,
            tolerance: 0.0,
            sample_all: false,
            x: origin.0,
            y: origin.1,
            width: size.0,
            height: size.1,
            runs,
        }
    }

    /// Whether the runs fit the bounding box and the box fits a `canvas_w` × `canvas_h`
    /// canvas.
    pub fn is_valid(&self, canvas_w: u32, canvas_h: u32) -> bool {
        let area = u64::from(self.width) * u64::from(self.height);
        let total: u64 = self.runs.iter().map(|&r| u64::from(r)).sum();
        u64::from(self.x) + u64::from(self.width) <= u64::from(canvas_w)
            && u64::from(self.y) + u64::from(self.height) <= u64::from(canvas_h)
            && total <= area
    }

    /// The painted pixels as row spans in canvas coordinates, top to bottom.
    pub fn spans(&self) -> impl Iterator<Item = Span> + '_ {
        let w = u64::from(self.width.max(1));
        let mut pos: u64 = 0;
        let mut pending: Option<(u64, u64)> = None;
        let mut runs = self.runs.iter().enumerate();
        std::iter::from_fn(move || {
            loop {
                if let Some((start, end)) = pending {
                    let row = start / w;
                    let row_end = (row + 1) * w;
                    let stop = end.min(row_end);
                    pending = (stop < end).then_some((stop, end));
                    let to = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
                    return Some((
                        self.y + to(row),
                        self.x + to(start - row * w),
                        self.x + to(stop - row * w),
                    ));
                }
                let (i, &len) = runs.next()?;
                let len = u64::from(len);
                if i % 2 == 1 && len > 0 {
                    pending = Some((pos, pos + len));
                }
                pos += len;
            }
        })
    }

    /// The number of painted pixels.
    pub fn area(&self) -> u64 {
        self.runs
            .iter()
            .skip(1)
            .step_by(2)
            .map(|&r| u64::from(r))
            .sum()
    }

    /// An estimate of the heap bytes the region holds.
    pub fn heap_bytes(&self) -> usize {
        size_of::<Self>() + self.runs.capacity() * size_of::<u32>()
    }
}

/// A stroke: the brush settings it was drawn with and its samples. When `fill` is set it is a
/// paint-bucket fill instead: `color` and `opacity` paint the region, and `brush`, `size` and
/// `points` are unused.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// The brush.
    pub brush: BrushKind,
    /// The colour (ignored by the eraser).
    pub color: Rgb8,
    /// The brush diameter at full pressure, in canvas pixels.
    pub size: f32,
    /// The stroke opacity, 0 to 1.
    pub opacity: f32,
    /// The samples, in drawing order.
    pub points: Vec<StrokePoint>,
    /// The region of a paint-bucket fill (shared: undo and the diff copy strokes).
    pub fill: Option<Arc<FillRegion>>,
    /// The stroke's response to the pen, when it is not the brush's
    /// [`Dynamics::classic`] one (which is `None`: see [`Stroke::quantize`]).
    pub dynamics: Option<Dynamics>,
}

impl Stroke {
    /// A paint-bucket fill of `region` with `color` at `opacity`.
    pub fn fill(region: FillRegion, color: Rgb8, opacity: f32) -> Self {
        let mut s = Self {
            brush: BrushKind::Ink,
            color,
            size: MIN_BRUSH_SIZE,
            opacity,
            points: Vec::new(),
            fill: Some(Arc::new(region)),
            dynamics: None,
        };
        s.quantize();
        s
    }

    /// Whether this is a paint-bucket fill.
    pub fn is_fill(&self) -> bool {
        self.fill.is_some()
    }

    /// The stroke's response to the pen.
    pub fn dynamics(&self) -> Dynamics {
        self.dynamics
            .unwrap_or_else(|| Dynamics::classic(self.brush))
    }

    /// Rounds every value to the precision `drawing.json` stores, and drops a
    /// [`Stroke::dynamics`] that is the brush's classic one (so one stroke has one form).
    pub fn quantize(&mut self) {
        if self.fill.is_some() || self.dynamics == Some(Dynamics::classic(self.brush)) {
            self.dynamics = None;
        }
        self.size = quantize(
            self.size.clamp(MIN_BRUSH_SIZE, MAX_BRUSH_SIZE),
            COORD_DECIMALS,
        );
        self.opacity = quantize(self.opacity.clamp(0.0, 1.0), UNIT_DECIMALS);
        for p in &mut self.points {
            *p = p.quantized();
        }
        if let Some(f) = self.fill.as_mut() {
            let t = quantize(f.tolerance.clamp(0.0, 1.0), UNIT_DECIMALS);
            if t.to_bits() != f.tolerance.to_bits() {
                Arc::make_mut(f).tolerance = t;
            }
        }
    }

    /// The stroke mirrored across the vertical line `x = axis_x` (the Y-axis symmetry ruler).
    #[must_use]
    pub fn mirrored(&self, axis_x: f32) -> Self {
        let mut out = self.clone();
        for p in &mut out.points {
            p.x = 2.0 * axis_x - p.x;
            if let Some((tx, ty)) = p.tilt {
                p.tilt = Some((-tx, ty));
            }
        }
        out
    }

    /// An estimate of the heap bytes the stroke holds (the undo budget).
    pub fn heap_bytes(&self) -> usize {
        self.points.capacity() * size_of::<StrokePoint>()
            + self.fill.as_ref().map_or(0, |f| f.heap_bytes())
    }
}

/// Smallest brush diameter.
pub const MIN_BRUSH_SIZE: f32 = 0.5;
/// Largest brush diameter.
pub const MAX_BRUSH_SIZE: f32 = 500.0;

/// A layer: strokes drawn bottom to top, composited with the layer opacity.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// The name shown in the layers panel.
    pub name: String,
    /// Whether the layer is drawn.
    pub visible: bool,
    /// The layer opacity, 0 to 1.
    pub opacity: f32,
    /// The strokes, oldest first.
    pub strokes: Vec<Stroke>,
    /// The innermost group the layer belongs to (`None`: the page's top level).
    pub group: Option<GroupId>,
    /// A locked layer refuses strokes, fills, merging and flattening.
    pub locked: bool,
}

impl Layer {
    /// An empty, visible, opaque, unlocked layer at the top level.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            strokes: Vec::new(),
            group: None,
            locked: false,
        }
    }

    /// An estimate of the heap bytes the layer holds.
    pub fn heap_bytes(&self) -> usize {
        self.name.capacity()
            + self.strokes.capacity() * size_of::<Stroke>()
            + self.strokes.iter().map(Stroke::heap_bytes).sum::<usize>()
    }
}

/// A drawing: canvas size, background and layers (index 0 is the bottom layer).
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// Canvas width in pixels.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
    /// The paper colour under every layer.
    pub background: Rgb8,
    /// The layers, bottom first. Never empty in a drawing the editor holds.
    pub layers: Vec<Layer>,
    /// The layer groups, sorted by id.
    pub groups: Vec<Group>,
}

impl Drawing {
    /// A blank drawing of `width` × `height` on white paper with one layer.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.clamp(1, MAX_SIDE),
            height: height.clamp(1, MAX_SIDE),
            background: Rgb8::WHITE,
            layers: vec![Layer::new("Layer 1")],
            groups: Vec::new(),
        }
    }

    /// The x of the vertical symmetry axis (the canvas centre).
    pub fn symmetry_axis(&self) -> f32 {
        f32::from(u16::try_from(self.width).unwrap_or(u16::MAX)) / 2.0
    }

    /// The total number of strokes.
    pub fn stroke_count(&self) -> usize {
        self.layers.iter().map(|l| l.strokes.len()).sum()
    }

    /// A name for a new layer: `Layer N` with the smallest N not in use.
    pub fn next_layer_name(&self) -> String {
        (1..=self.layers.len() + 1)
            .map(|n| format!("Layer {n}"))
            .find(|name| self.layers.iter().all(|l| &l.name != name))
            .unwrap_or_else(|| "Layer".to_owned())
    }

    /// The group `id`.
    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// The group `id`, to change it.
    pub fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    /// `start` and its ancestors, innermost first. Stops at a missing id, and after
    /// [`MAX_GROUP_DEPTH`] + 1 steps (a cycle).
    pub fn ancestors(&self, start: Option<GroupId>) -> Vec<GroupId> {
        let mut out = Vec::new();
        let mut next = start;
        while let Some(id) = next {
            if out.len() > MAX_GROUP_DEPTH {
                break;
            }
            let Some(g) = self.group(id) else { break };
            out.push(id);
            next = g.parent;
        }
        out
    }

    /// How deep group `id` is nested: 1 for a top-level group, 0 for a missing one.
    pub fn depth_of_group(&self, id: GroupId) -> usize {
        self.ancestors(Some(id)).len()
    }

    /// What the compositor applies to layer `index`: its own visibility and opacity combined
    /// with every enclosing group's (visible only when all are, opacities multiplied).
    pub fn layer_effect(&self, index: usize) -> LayerEffect {
        let Some(layer) = self.layers.get(index) else {
            return LayerEffect {
                visible: false,
                opacity: 0.0,
            };
        };
        let mut effect = LayerEffect {
            visible: layer.visible,
            opacity: layer.opacity,
        };
        for id in self.ancestors(layer.group) {
            if let Some(g) = self.group(id) {
                effect.visible &= g.visible;
                effect.opacity *= g.opacity;
            }
        }
        effect.opacity = effect.opacity.clamp(0.0, 1.0);
        effect
    }

    /// Whether layer `index` is inside group `id` (directly or through nested groups).
    pub fn in_group(&self, index: usize, id: GroupId) -> bool {
        self.layers
            .get(index)
            .is_some_and(|l| self.ancestors(l.group).contains(&id))
    }

    /// The layers inside group `id`, as an index range; `None` when it has none (or does not
    /// exist). Assumes the group is contiguous ([`Drawing::normalize_groups`]).
    pub fn group_range(&self, id: GroupId) -> Option<Range<usize>> {
        let first = (0..self.layers.len()).find(|&i| self.in_group(i, id))?;
        let last = (first..self.layers.len())
            .rev()
            .find(|&i| self.in_group(i, id))?;
        Some(first..last + 1)
    }

    /// The groups inside group `id` (not `id` itself), at any depth.
    pub fn descendants(&self, id: GroupId) -> Vec<GroupId> {
        self.groups
            .iter()
            .filter(|g| g.id != id && self.ancestors(Some(g.id)).contains(&id))
            .map(|g| g.id)
            .collect()
    }

    /// The direct children of `parent` (`None`: the top level), bottom first. A child group
    /// is placed by the start of its range; empty groups are left out.
    pub fn children(&self, parent: Option<GroupId>) -> Vec<StackItem> {
        let mut out: Vec<(usize, StackItem)> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.group == parent)
            .map(|(i, _)| (i, StackItem::Layer(i)))
            .collect();
        for g in self.groups.iter().filter(|g| g.parent == parent) {
            if let Some(r) = self.group_range(g.id) {
                out.push((r.start, StackItem::Group(g.id)));
            }
        }
        out.sort_by_key(|&(at, item)| (at, item));
        out.into_iter().map(|(_, item)| item).collect()
    }

    /// The rows of the layers panel, top first; the contents of a group in `collapsed` are
    /// left out.
    pub fn rows(&self, collapsed: &BTreeSet<GroupId>) -> Vec<StackRow> {
        let mut out = Vec::with_capacity(self.layers.len() + self.groups.len());
        self.push_rows(None, 0, collapsed, &mut out);
        out
    }

    fn push_rows(
        &self,
        parent: Option<GroupId>,
        depth: usize,
        collapsed: &BTreeSet<GroupId>,
        out: &mut Vec<StackRow>,
    ) {
        if depth > MAX_GROUP_DEPTH {
            return;
        }
        for item in self.children(parent).into_iter().rev() {
            match item {
                StackItem::Layer(index) => out.push(StackRow::Layer { index, depth }),
                StackItem::Group(id) => {
                    let folded = collapsed.contains(&id);
                    out.push(StackRow::Group {
                        id,
                        depth,
                        collapsed: folded,
                    });
                    if !folded {
                        self.push_rows(Some(id), depth + 1, collapsed, out);
                    }
                }
            }
        }
    }

    /// The id a new group gets: the largest in use + 1.
    pub fn next_group_id(&self) -> GroupId {
        GroupId(self.groups.iter().map(|g| g.id.0).max().unwrap_or(0) + 1)
    }

    /// A name for a new group: `Group N` with the smallest N not in use.
    pub fn next_group_name(&self) -> String {
        (1..=self.groups.len() + 1)
            .map(|n| format!("Group {n}"))
            .find(|name| self.groups.iter().all(|g| &g.name != name))
            .unwrap_or_else(|| "Group".to_owned())
    }

    /// A name for a copy of the layer named `base`: `<base> copy`, then `<base> copy 2`, ...
    pub fn copy_layer_name(&self, base: &str) -> String {
        copy_name(base, |name| self.layers.iter().any(|l| l.name == name))
    }

    /// Repairs the groups so the invariant holds: groups without layers are dropped, a group
    /// whose layers are split keeps its first contiguous run (the others leave it for its
    /// parent, without reordering), dangling references and parent cycles are cut, and
    /// `groups` is sorted by id.
    pub fn normalize_groups(&mut self) {
        let mut repaired = false;
        // Dangling references and cycles (the reader refuses them; edits never make them).
        for i in 0..self.layers.len() {
            if let Some(id) = self.layers[i].group
                && self.group(id).is_none()
            {
                self.layers[i].group = None;
                repaired = true;
            }
        }
        for gi in 0..self.groups.len() {
            let id = self.groups[gi].id;
            let parent = self.groups[gi].parent;
            let chain = self.ancestors(Some(id));
            let ends_at_root = chain
                .last()
                .and_then(|&top| self.group(top))
                .is_some_and(|top| top.parent.is_none());
            let dangling = parent.is_some_and(|p| self.group(p).is_none());
            if dangling || !ends_at_root || chain.len() > MAX_GROUP_DEPTH {
                self.groups[gi].parent = None;
                repaired = true;
            }
        }
        self.drop_empty_groups();
        // Contiguity.
        let mut ids: Vec<GroupId> = self.groups.iter().map(|g| g.id).collect();
        ids.sort();
        for id in ids {
            let Some(parent) = self.group(id).map(|g| g.parent) else {
                continue;
            };
            let Some(first) = (0..self.layers.len()).find(|&i| self.in_group(i, id)) else {
                continue;
            };
            let mut end = first;
            while end < self.layers.len() && self.in_group(end, id) {
                end += 1;
            }
            for i in end..self.layers.len() {
                if self.in_group(i, id) {
                    self.layers[i].group = parent;
                    repaired = true;
                }
            }
        }
        self.drop_empty_groups();
        self.groups.sort_by_key(|g| g.id);
        if repaired {
            tracing::warn!("ui.imagination.groupsRepaired");
        }
    }

    fn drop_empty_groups(&mut self) {
        loop {
            let before = self.groups.len();
            let keep: Vec<bool> = self
                .groups
                .iter()
                .map(|g| (0..self.layers.len()).any(|i| self.in_group(i, g.id)))
                .collect();
            let mut k = keep.into_iter();
            self.groups.retain(|_| k.next().unwrap_or(true));
            if self.groups.len() == before {
                break;
            }
        }
    }

    /// An estimate of the heap bytes the drawing holds.
    pub fn heap_bytes(&self) -> usize {
        self.layers.capacity() * size_of::<Layer>()
            + self.layers.iter().map(Layer::heap_bytes).sum::<usize>()
            + self.groups.capacity() * size_of::<Group>()
            + self.groups.iter().map(|g| g.name.capacity()).sum::<usize>()
    }

    /// The drawing with every layer's strokes removed (the stand-in for a missing side of a
    /// compare).
    #[must_use]
    pub fn emptied(&self) -> Self {
        let mut d = self.clone();
        for l in &mut d.layers {
            l.strokes.clear();
        }
        d
    }
}

impl Default for Drawing {
    fn default() -> Self {
        Self::new(DEFAULT_WIDTH, DEFAULT_HEIGHT)
    }
}

/// `base copy`, then `base copy 2`, `base copy 3`, ...: the first that `taken` says is free.
fn copy_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let first = format!("{base} copy");
    if !taken(&first) {
        return first;
    }
    (2..=usize::MAX)
        .map(|n| format!("{base} copy {n}"))
        .find(|name| !taken(name))
        .unwrap_or(first)
}

/// Parses `<prefix><n>`: `n` decimal, 1 to 999 999, no leading zero, no sign.
fn parse_id(s: &str, prefix: char) -> Option<u32> {
    let digits = s.strip_prefix(prefix)?;
    if digits.is_empty()
        || digits.len() > 6
        || digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok()
}

/// A page's id: `p<n>` in `drawing.json`, unique in its notebook, n >= 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageId(pub u32);

impl PageId {
    /// The id as `drawing.json` writes it (`p3`).
    pub fn key(self) -> String {
        format!("p{}", self.0)
    }

    /// Parses [`PageId::key`].
    pub fn parse(s: &str) -> Option<Self> {
        parse_id(s, 'p').map(Self)
    }
}

impl fmt::Display for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "p{}", self.0)
    }
}

/// A layer group's id: `g<n>` in `drawing.json`, unique within its page, n >= 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub u32);

impl GroupId {
    /// The id as `drawing.json` writes it (`g2`).
    pub fn key(self) -> String {
        format!("g{}", self.0)
    }

    /// Parses [`GroupId::key`].
    pub fn parse(s: &str) -> Option<Self> {
        parse_id(s, 'g').map(Self)
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "g{}", self.0)
    }
}

/// A group of layers (and of other groups) on one page.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Its id.
    pub id: GroupId,
    /// The name shown in the layers panel.
    pub name: String,
    /// The enclosing group (`None`: the page's top level).
    pub parent: Option<GroupId>,
    /// Whether its layers are drawn.
    pub visible: bool,
    /// Multiplies its layers' opacity, 0 to 1 (quantized to [`UNIT_DECIMALS`]).
    pub opacity: f32,
}

impl Group {
    /// A visible, opaque group.
    pub fn new(id: GroupId, name: impl Into<String>, parent: Option<GroupId>) -> Self {
        Self {
            id,
            name: name.into(),
            parent,
            visible: true,
            opacity: 1.0,
        }
    }
}

/// What the compositor applies to a layer: its flags combined with its groups'.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerEffect {
    /// The layer and every enclosing group are visible.
    pub visible: bool,
    /// The layer's opacity times every enclosing group's.
    pub opacity: f32,
}

/// A page: its id, its name and its canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Its id.
    pub id: PageId,
    /// The name shown in the pages strip.
    pub name: String,
    /// Its canvas.
    pub drawing: Drawing,
}

impl Page {
    /// An estimate of the heap bytes the page holds.
    pub fn heap_bytes(&self) -> usize {
        self.name.capacity() + self.drawing.heap_bytes()
    }
}

/// A notebook: the pages of one drawing file, in the user's order. Never empty once
/// normalized; every page has the size and paper of the first.
#[derive(Debug, Clone, PartialEq)]
pub struct Notebook {
    /// The pages, in the user's order.
    pub pages: Vec<Page>,
}

impl Default for Notebook {
    fn default() -> Self {
        Self::new(DEFAULT_WIDTH, DEFAULT_HEIGHT)
    }
}

impl Notebook {
    /// One blank page, `p1` "Page 1", of `width` × `height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self::from_drawing(Drawing::new(width, height))
    }

    /// One blank page of `size`.
    pub fn with_size(size: CanvasSize) -> Self {
        Self::new(size.width, size.height)
    }

    /// `drawing` as the only page, `p1` "Page 1" (a version 1 file, the demo, tests).
    pub fn from_drawing(drawing: Drawing) -> Self {
        Self {
            pages: vec![Page {
                id: PageId(1),
                name: "Page 1".to_owned(),
                drawing,
            }],
        }
    }

    /// The canvas width (the first page's).
    pub fn width(&self) -> u32 {
        self.pages
            .first()
            .map_or(DEFAULT_WIDTH, |p| p.drawing.width)
    }

    /// The canvas height (the first page's).
    pub fn height(&self) -> u32 {
        self.pages
            .first()
            .map_or(DEFAULT_HEIGHT, |p| p.drawing.height)
    }

    /// The paper colour (the first page's).
    pub fn background(&self) -> Rgb8 {
        self.pages
            .first()
            .map_or(Rgb8::WHITE, |p| p.drawing.background)
    }

    /// The page at `index`.
    pub fn page(&self, index: usize) -> Option<&Page> {
        self.pages.get(index)
    }

    /// The page at `index`, to change it.
    pub fn page_mut(&mut self, index: usize) -> Option<&mut Page> {
        self.pages.get_mut(index)
    }

    /// The index of page `id`.
    pub fn index_of(&self, id: PageId) -> Option<usize> {
        self.pages.iter().position(|p| p.id == id)
    }

    /// The id a new page gets: the largest in use + 1.
    pub fn next_page_id(&self) -> PageId {
        PageId(self.pages.iter().map(|p| p.id.0).max().unwrap_or(0) + 1)
    }

    /// A name for a new page: `Page N` with the smallest N not in use.
    pub fn next_page_name(&self) -> String {
        (1..=self.pages.len() + 1)
            .map(|n| format!("Page {n}"))
            .find(|name| self.pages.iter().all(|p| &p.name != name))
            .unwrap_or_else(|| "Page".to_owned())
    }

    /// A name for a copy of the page named `base`: `<base> copy`, then `<base> copy 2`, ...
    pub fn copy_page_name(&self, base: &str) -> String {
        copy_name(base, |name| self.pages.iter().any(|p| p.name == name))
    }

    /// A new blank page: the next id and name, the notebook's size and paper, one layer.
    pub fn blank_page(&self) -> Page {
        let mut drawing = Drawing::new(self.width(), self.height());
        drawing.background = self.background();
        Page {
            id: self.next_page_id(),
            name: self.next_page_name(),
            drawing,
        }
    }

    /// A copy of the page at `index` with a new id and a copy name; its canvas is cloned as is
    /// (group ids are per page, so they are kept).
    pub fn duplicate_page(&self, index: usize) -> Option<Page> {
        let page = self.pages.get(index)?;
        Some(Page {
            id: self.next_page_id(),
            name: self.copy_page_name(&page.name),
            drawing: page.drawing.clone(),
        })
    }

    /// The number of strokes on every page.
    pub fn stroke_count(&self) -> usize {
        self.pages.iter().map(|p| p.drawing.stroke_count()).sum()
    }

    /// An estimate of the heap bytes the notebook holds.
    pub fn heap_bytes(&self) -> usize {
        self.pages.capacity() * size_of::<Page>()
            + self.pages.iter().map(Page::heap_bytes).sum::<usize>()
    }

    /// Makes the notebook valid: at least one page, at most [`MAX_PAGES`], unique ids, every
    /// page at least one layer and the first page's size and paper, and its groups repaired
    /// ([`Drawing::normalize_groups`]).
    pub fn normalize(&mut self) {
        if self.pages.is_empty() {
            *self = Self::default();
        }
        if self.pages.len() > MAX_PAGES {
            tracing::warn!(pages = self.pages.len(), "ui.imagination.pagesDropped");
            self.pages.truncate(MAX_PAGES);
        }
        let mut seen = BTreeSet::new();
        for i in 0..self.pages.len() {
            let id = self.pages[i].id;
            if id.0 == 0 || !seen.insert(id) {
                let fresh = PageId(self.pages.iter().map(|p| p.id.0).max().unwrap_or(0) + 1);
                self.pages[i].id = fresh;
                seen.insert(fresh);
            }
        }
        let (w, h, bg) = (self.width(), self.height(), self.background());
        for page in &mut self.pages {
            let d = &mut page.drawing;
            d.width = w;
            d.height = h;
            d.background = bg;
            if d.layers.is_empty() {
                d.layers.push(Layer::new("Layer 1"));
            }
            d.normalize_groups();
        }
    }
}

/// A canvas size accepted for a new drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CanvasSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Why a canvas size is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CanvasSizeError {
    /// A side under [`MIN_SIDE`].
    #[error("Each side must be at least 16 px")]
    TooSmall,
    /// A side over [`MAX_SIDE`].
    #[error("Each side must be at most 8192 px")]
    TooLarge,
}

impl CanvasSize {
    /// The size of a new drawing unless the user picks another.
    pub const DEFAULT: Self = Self {
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
    };

    /// `width` × `height`, each side within [`MIN_SIDE`]..=[`MAX_SIDE`].
    ///
    /// # Errors
    ///
    /// [`CanvasSizeError`] for a side out of range.
    pub fn new(width: u32, height: u32) -> Result<Self, CanvasSizeError> {
        if width < MIN_SIDE || height < MIN_SIDE {
            return Err(CanvasSizeError::TooSmall);
        }
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(CanvasSizeError::TooLarge);
        }
        Ok(Self { width, height })
    }

    /// Portrait for landscape and the other way round.
    #[must_use]
    pub fn swapped(self) -> Self {
        Self {
            width: self.height,
            height: self.width,
        }
    }

    /// The canvas memory of the open editor: five RGBA buffers.
    pub fn memory_bytes(self) -> u64 {
        5 * u64::from(self.width) * u64::from(self.height) * 4
    }
}

/// The sizes the new drawing dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CanvasPreset {
    /// 1920 × 1080.
    FullHd,
    /// 2560 × 1600 (the default).
    Laptop,
    /// 3840 × 2160.
    Uhd4k,
    /// A4 at 300 dpi, portrait.
    A4Portrait,
    /// A4 at 300 dpi, landscape.
    A4Landscape,
    /// 2048 × 2048.
    Square,
}

impl CanvasPreset {
    /// Every preset, in the dialog's order.
    pub const ALL: [Self; 6] = [
        Self::FullHd,
        Self::Laptop,
        Self::Uhd4k,
        Self::A4Portrait,
        Self::A4Landscape,
        Self::Square,
    ];

    /// The preset's size.
    pub const fn size(self) -> CanvasSize {
        let (width, height) = match self {
            Self::FullHd => (1920, 1080),
            Self::Laptop => (2560, 1600),
            Self::Uhd4k => (3840, 2160),
            Self::A4Portrait => (2480, 3508),
            Self::A4Landscape => (3508, 2480),
            Self::Square => (2048, 2048),
        };
        CanvasSize { width, height }
    }

    /// The label of the preset's button (also its accessible name).
    pub const fn label(self) -> &'static str {
        match self {
            Self::FullHd => "Full HD · 1920 × 1080",
            Self::Laptop => "Laptop · 2560 × 1600",
            Self::Uhd4k => "4K · 3840 × 2160",
            Self::A4Portrait => "A4 portrait · 2480 × 3508 (300 dpi)",
            Self::A4Landscape => "A4 landscape · 3508 × 2480 (300 dpi)",
            Self::Square => "Square · 2048 × 2048",
        }
    }

    /// The preset of `size`, if one has it.
    pub fn of(size: CanvasSize) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.size() == size)
    }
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

    #[test]
    fn quantize_rounds_and_normalizes_negative_zero() {
        assert_eq!(quantize(1.234_56, 2), 1.23);
        assert_eq!(quantize(1.235_1, 2), 1.24);
        assert_eq!(quantize(-0.001, 2), 0.0);
        assert!(quantize(-0.001, 2).is_sign_positive());
        assert_eq!(quantize(f32::NAN, 2), 0.0);
        // Idempotent: re-quantizing a quantized value changes nothing.
        let q = quantize(1_234.567_8, 2);
        assert_eq!(quantize(q, 2), q);
    }

    #[test]
    fn new_strokes_default_to_engine_3_and_the_pencil_to_engine_4_with_pressure_everywhere() {
        use PressureDrives::{Both, Size};
        for (brush, drives, engine) in [
            (BrushKind::Pencil, Both, Engine::V4),
            (BrushKind::Ink, Size, Engine::V3),
            (BrushKind::Marker, Size, Engine::V3),
            (BrushKind::Airbrush, Both, Engine::V3),
            (BrushKind::Eraser, Size, Engine::V3),
        ] {
            let d = Dynamics::default_for(brush);
            assert_eq!(
                (d.pressure, d.tilt, d.engine, d.taper),
                (drives, false, engine, false)
            );
            assert_eq!(Engine::current(brush), engine);
            assert_eq!(Dynamics::classic(brush).engine, Engine::Classic);
        }
        // Engine 4 is the newest this build knows.
        for e in [Engine::Classic, Engine::V2, Engine::V3, Engine::V4] {
            assert_eq!(Engine::from_number(e.number()), Some(e));
        }
        assert_eq!(Engine::from_number(5), None);
        for name in ["size+taper", "both+tilt+taper", "opacity+tilt", "both"] {
            assert_eq!(
                Dynamics::from_name(name).map(Dynamics::to_name).as_deref(),
                Some(name)
            );
        }
        assert_eq!(Dynamics::from_name("size+taper+tilt"), None);
        assert!(
            !Dynamics {
                taper: true,
                ..Dynamics::classic(BrushKind::Ink)
            }
            .classic_drives(BrushKind::Ink)
        );
        assert_eq!(
            Dynamics::from_name("both+tilt").map(|d| d.engine),
            Some(Engine::Classic)
        );
    }

    #[test]
    fn quantize_keeps_engine_2_dynamics_and_drops_classic_ones() {
        let mut s = Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::BLACK,
            size: 4.0,
            opacity: 1.0,
            points: vec![StrokePoint::new(1.0, 2.0, 0.5)],
            fill: None,
            dynamics: Some(Dynamics::classic(BrushKind::Ink)),
        };
        s.quantize();
        assert_eq!(s.dynamics, None);
        // The same drives with engine 2 is not the classic response.
        let v2 = Dynamics {
            engine: Engine::V2,
            ..Dynamics::classic(BrushKind::Ink)
        };
        s.dynamics = Some(v2);
        s.quantize();
        assert_eq!(s.dynamics, Some(v2));
        assert!(v2.classic_drives(BrushKind::Ink));
        assert!(Dynamics::default_for(BrushKind::Marker).classic_drives(BrushKind::Marker));
        assert!(!Dynamics::default_for(BrushKind::Airbrush).classic_drives(BrushKind::Airbrush));
    }

    #[test]
    fn a_taper_length_is_a_multiple_of_half_a_size_from_one_to_eight() {
        assert_eq!(TaperLength::MIN.sizes(), 1.0);
        assert_eq!(TaperLength::MAX.sizes(), 8.0);
        assert_eq!(TaperLength::DEFAULT.sizes(), 2.5);
        assert_eq!(TaperLength::default(), TaperLength::DEFAULT);
        assert_eq!(TaperLength::DEFAULT.sizes(), crate::feel::TAPER_SIZES);
        assert!(TaperLength::DEFAULT.is_default());
        // Every step of the range, and nothing between.
        let steps: Vec<f32> = (2..=16).map(|n| n as f32 / 2.0).collect();
        for sizes in &steps {
            let length = TaperLength::from_sizes(*sizes).unwrap();
            assert_eq!(length.sizes(), *sizes);
            assert_eq!(TaperLength::nearest(*sizes), length);
            assert_eq!(length.is_default(), *sizes == 2.5);
        }
        assert_eq!(steps.len(), 15);
        for not in [
            0.0,
            0.5,
            0.9,
            2.25,
            2.51,
            7.75,
            8.5,
            9.0,
            -2.5,
            f32::NAN,
            f32::INFINITY,
        ] {
            assert_eq!(TaperLength::from_sizes(not), None, "{not}");
        }
        // The nearest length, clamped; what is no number is the default.
        assert_eq!(TaperLength::nearest(2.2).sizes(), 2.0);
        assert_eq!(TaperLength::nearest(2.3).sizes(), 2.5);
        assert_eq!(TaperLength::nearest(0.0), TaperLength::MIN);
        assert_eq!(TaperLength::nearest(-4.0), TaperLength::MIN);
        assert_eq!(TaperLength::nearest(99.0), TaperLength::MAX);
        assert_eq!(TaperLength::nearest(f32::INFINITY), TaperLength::MAX);
        assert_eq!(TaperLength::nearest(f32::NAN), TaperLength::DEFAULT);
        // A slider position: the ends of the range, and back again at every step.
        assert_eq!(TaperLength::from_fraction(0.0), TaperLength::MIN);
        assert_eq!(TaperLength::from_fraction(1.0), TaperLength::MAX);
        assert_eq!(TaperLength::from_fraction(-3.0), TaperLength::MIN);
        assert_eq!(TaperLength::from_fraction(f32::NAN), TaperLength::MIN);
        assert_eq!(TaperLength::MIN.fraction(), 0.0);
        assert_eq!(TaperLength::MAX.fraction(), 1.0);
        for sizes in steps {
            let length = TaperLength::nearest(sizes);
            assert_eq!(TaperLength::from_fraction(length.fraction()), length);
        }
        // Ordered by length.
        assert!(TaperLength::MIN < TaperLength::DEFAULT && TaperLength::DEFAULT < TaperLength::MAX);
    }

    #[test]
    fn the_taper_length_matters_only_with_the_taper_on() {
        let long = TaperLength::nearest(6.0);
        let d = Dynamics {
            taper_length: long,
            ..Dynamics::default_for(BrushKind::Ink)
        };
        // Off, the length is the default: strokes that look alike compare equal.
        assert_eq!(d.with_taper(false), Dynamics::default_for(BrushKind::Ink));
        let on = d.with_taper(true);
        assert!(on.taper && on.taper_length == long);
        assert_eq!(on.with_taper(false).taper_length, TaperLength::DEFAULT);
        // The name and the classic drives do not know the length.
        assert_eq!(on.to_name(), "size+taper");
        assert_eq!(
            Dynamics::from_name("size+taper").unwrap().taper_length,
            TaperLength::DEFAULT
        );
        assert_eq!(
            Dynamics::classic(BrushKind::Ink).taper_length,
            TaperLength::DEFAULT
        );
        assert_eq!(
            Dynamics::default_for(BrushKind::Ink).taper_length,
            TaperLength::DEFAULT
        );
    }

    #[test]
    fn hex_colours_round_trip() {
        let c = Rgb8::new(0x1a, 0xb2, 0xff);
        assert_eq!(c.to_hex(), "#1ab2ff");
        assert_eq!(Rgb8::from_hex("#1AB2FF"), Some(c));
        assert_eq!(Rgb8::from_hex("1ab2ff"), None);
        assert_eq!(Rgb8::from_hex("#1ab2f"), None);
        assert_eq!(Rgb8::from_hex("#1ab2fg"), None);
    }

    #[test]
    fn brush_names_round_trip() {
        for b in BrushKind::ALL {
            assert_eq!(BrushKind::from_name(b.as_str()), Some(b));
            assert_eq!(BrushKind::ALL[b.index()], b);
        }
        assert_eq!(BrushKind::from_name("crayon"), None);
    }

    #[test]
    fn mirrored_strokes_reflect_x_and_tilt() {
        let s = Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::BLACK,
            size: 4.0,
            opacity: 1.0,
            points: vec![StrokePoint {
                x: 10.0,
                y: 5.0,
                pressure: 0.5,
                tilt: Some((0.25, 0.5)),
            }],
            fill: None,
            dynamics: None,
        };
        let m = s.mirrored(100.0);
        assert_eq!(m.points[0].x, 190.0);
        assert_eq!(m.points[0].y, 5.0);
        assert_eq!(m.points[0].tilt, Some((-0.25, 0.5)));
        assert_eq!(m.mirrored(100.0), s);
    }

    #[test]
    fn fill_regions_encode_canonically_and_iterate_spans() {
        // A 4 × 3 box at (10, 20): row 0 ..##, row 1 ####, row 2 #...
        let mask = [
            false, false, true, true, //
            true, true, true, true, //
            true, false, false, false,
        ];
        let r = FillRegion::from_mask((10, 20), (4, 3), mask);
        assert_eq!(r.runs, [2, 7]);
        assert_eq!(r.area(), 7);
        assert!(r.is_valid(14, 23));
        assert!(!r.is_valid(13, 23));
        let spans: Vec<Span> = r.spans().collect();
        assert_eq!(spans, [(20, 12, 14), (21, 10, 14), (22, 10, 11)]);
        // A box that starts painted has a leading empty run; a full canvas is two numbers.
        let full =
            FillRegion::from_mask((0, 0), (2560, 1600), std::iter::repeat_n(true, 4_096_000));
        assert_eq!(full.runs, [0, 4_096_000]);
        assert_eq!(full.spans().count(), 1600);
        let empty = FillRegion::from_mask((0, 0), (3, 1), [false; 3]);
        assert!(empty.runs.is_empty());
        assert_eq!(empty.spans().count(), 0);
    }

    #[test]
    fn page_and_group_ids_parse_and_print() {
        for n in [1, 3, 42, 999_999] {
            assert_eq!(PageId::parse(&PageId(n).key()), Some(PageId(n)));
            assert_eq!(GroupId::parse(&GroupId(n).key()), Some(GroupId(n)));
        }
        assert_eq!(PageId(3).key(), "p3");
        assert_eq!(PageId(3).to_string(), "p3");
        assert_eq!(GroupId(2).key(), "g2");
        for bad in [
            "p0", "p01", "x1", "p-1", "p+1", "p", "p1000000", "P1", "p1 ", "g1",
        ] {
            assert_eq!(PageId::parse(bad), None, "{bad}");
        }
        assert_eq!(GroupId::parse("p1"), None);
        assert_eq!(GroupId::parse("g0"), None);
    }

    /// Layers bottom first (name, group) and groups (id, parent).
    fn grouped(layers: &[(&str, Option<u32>)], groups: &[(u32, Option<u32>)]) -> Drawing {
        let mut d = Drawing::new(10, 10);
        d.layers = layers
            .iter()
            .map(|&(name, g)| {
                let mut l = Layer::new(name);
                l.group = g.map(GroupId);
                l
            })
            .collect();
        d.groups = groups
            .iter()
            .map(|&(id, p)| Group::new(GroupId(id), format!("G{id}"), p.map(GroupId)))
            .collect();
        d
    }

    #[test]
    fn layer_effects_multiply_through_nested_groups() {
        let mut d = grouped(
            &[("A", Some(2)), ("B", Some(1)), ("C", None)],
            &[(1, None), (2, Some(1))],
        );
        d.groups[0].opacity = 0.5;
        d.groups[1].opacity = 0.5;
        d.layers[0].opacity = 0.8;
        assert_eq!(
            d.layer_effect(0),
            LayerEffect {
                visible: true,
                opacity: 0.2
            }
        );
        assert_eq!(d.layer_effect(1).opacity, 0.5);
        assert_eq!(d.layer_effect(2).opacity, 1.0);
        assert_eq!(d.ancestors(Some(GroupId(2))), [GroupId(2), GroupId(1)]);
        assert_eq!(d.depth_of_group(GroupId(2)), 2);
        assert!(d.in_group(0, GroupId(1)));
        assert!(!d.in_group(2, GroupId(1)));
        assert_eq!(d.group_range(GroupId(1)), Some(0..2));
        assert_eq!(d.group_range(GroupId(2)), Some(0..1));
        // A hidden outer group hides every layer inside.
        d.groups[0].visible = false;
        assert!(!d.layer_effect(0).visible);
        assert!(!d.layer_effect(1).visible);
        assert!(d.layer_effect(2).visible);
        assert_eq!(
            d.layer_effect(9),
            LayerEffect {
                visible: false,
                opacity: 0.0
            }
        );
        // A parent cycle does not loop.
        d.groups[0].parent = Some(GroupId(2));
        assert!(d.ancestors(Some(GroupId(1))).len() <= MAX_GROUP_DEPTH + 1);
    }

    #[test]
    fn children_and_rows_follow_the_stack() {
        let d = grouped(
            &[("A", None), ("B", Some(2)), ("C", Some(1)), ("D", None)],
            &[(1, None), (2, Some(1))],
        );
        assert_eq!(
            d.children(None),
            [
                StackItem::Layer(0),
                StackItem::Group(GroupId(1)),
                StackItem::Layer(3)
            ]
        );
        assert_eq!(
            d.children(Some(GroupId(1))),
            [StackItem::Group(GroupId(2)), StackItem::Layer(2)]
        );
        let rows = d.rows(&BTreeSet::new());
        assert_eq!(
            rows,
            [
                StackRow::Layer { index: 3, depth: 0 },
                StackRow::Group {
                    id: GroupId(1),
                    depth: 0,
                    collapsed: false
                },
                StackRow::Layer { index: 2, depth: 1 },
                StackRow::Group {
                    id: GroupId(2),
                    depth: 1,
                    collapsed: false
                },
                StackRow::Layer { index: 1, depth: 2 },
                StackRow::Layer { index: 0, depth: 0 },
            ]
        );
        let folded = d.rows(&BTreeSet::from([GroupId(1)]));
        assert_eq!(folded.len(), 3);
        assert_eq!(
            folded[1],
            StackRow::Group {
                id: GroupId(1),
                depth: 0,
                collapsed: true
            }
        );
        assert_eq!(d.next_group_id(), GroupId(3));
        assert_eq!(d.next_group_name(), "Group 1");
    }

    #[test]
    fn normalize_groups_drops_empty_groups_and_repairs_split_ones_in_place() {
        // g1 holds A and C with B between: C's run leaves g1 (for g1's parent, the top
        // level). g2 is empty; g3 only holds g4, which is empty too.
        let mut d = grouped(
            &[("A", Some(1)), ("B", None), ("C", Some(1))],
            &[(3, None), (1, None), (2, None), (4, Some(3))],
        );
        d.normalize_groups();
        let names: Vec<&str> = d.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"]);
        assert_eq!(d.layers[0].group, Some(GroupId(1)));
        assert_eq!(d.layers[2].group, None);
        assert_eq!(d.groups.len(), 1);
        assert_eq!(d.groups[0].id, GroupId(1));
        // A split nested group: the stray leaf moves to the parent and stays in it.
        let mut d = grouped(
            &[("A", Some(2)), ("B", Some(1)), ("C", Some(2))],
            &[(1, None), (2, Some(1))],
        );
        d.normalize_groups();
        assert_eq!(d.layers[2].group, Some(GroupId(1)));
        assert_eq!(d.group_range(GroupId(2)), Some(0..1));
        // Dangling references are cut; a sound drawing does not change.
        let mut d = grouped(&[("A", Some(7)), ("B", None)], &[(1, Some(9))]);
        d.normalize_groups();
        assert_eq!(d.layers[0].group, None);
        assert!(d.groups.is_empty());
        let sound = grouped(
            &[("A", Some(2)), ("B", Some(1)), ("C", None)],
            &[(1, None), (2, Some(1))],
        );
        let mut again = sound.clone();
        again.normalize_groups();
        assert_eq!(again, sound);
    }

    #[test]
    fn notebooks_normalize_size_paper_and_layers() {
        let mut nb = Notebook::new(300, 200);
        nb.pages[0].drawing.background = Rgb8::BLACK;
        let mut other = Page {
            id: PageId(1),
            name: "Odd".into(),
            drawing: Drawing::new(50, 60),
        };
        other.drawing.layers.clear();
        nb.pages.push(other);
        nb.normalize();
        let d = &nb.pages[1].drawing;
        assert_eq!((d.width, d.height, d.background), (300, 200, Rgb8::BLACK));
        assert_eq!(d.layers.len(), 1);
        assert_eq!(d.layers[0].name, "Layer 1");
        assert_eq!(nb.pages[1].id, PageId(2), "a duplicate id is replaced");
        let mut empty = Notebook { pages: Vec::new() };
        empty.normalize();
        assert_eq!(empty, Notebook::default());
        let mut many = Notebook::new(16, 16);
        for _ in 0..MAX_PAGES + 3 {
            let p = many.blank_page();
            many.pages.push(p);
        }
        many.normalize();
        assert_eq!(many.pages.len(), MAX_PAGES);
    }

    #[test]
    fn page_ids_and_names() {
        let mut nb = Notebook::new(100, 100);
        assert_eq!(nb.next_page_id(), PageId(2));
        assert_eq!(nb.next_page_name(), "Page 2");
        let mut p = nb.blank_page();
        p.id = PageId(5);
        p.name = "Page 3".into();
        nb.pages.push(p);
        assert_eq!(nb.next_page_id(), PageId(6));
        assert_eq!(nb.next_page_name(), "Page 2");
        assert_eq!(nb.copy_page_name("Page 1"), "Page 1 copy");
        nb.pages[1].name = "Page 1 copy".into();
        assert_eq!(nb.copy_page_name("Page 1"), "Page 1 copy 2");
        assert_eq!(nb.index_of(PageId(5)), Some(1));
        // A blank page has the notebook's size and paper; a duplicate keeps the canvas.
        nb.pages[0].drawing.background = Rgb8::BLACK;
        let blank = nb.blank_page();
        assert_eq!(blank.drawing.background, Rgb8::BLACK);
        assert_eq!(blank.drawing.layers.len(), 1);
        nb.pages[0]
            .drawing
            .groups
            .push(Group::new(GroupId(4), "G", None));
        let dup = nb.duplicate_page(0).unwrap();
        assert_eq!(dup.id, PageId(6));
        assert_eq!(dup.name, "Page 1 copy 2");
        assert_eq!(dup.drawing, nb.pages[0].drawing);
        assert!(nb.duplicate_page(9).is_none());
        assert_eq!(
            Drawing::new(1, 1).copy_layer_name("Layer 1"),
            "Layer 1 copy"
        );
    }

    #[test]
    fn canvas_sizes_and_presets() {
        assert_eq!(
            CanvasSize::new(16, 8192).map(CanvasSize::swapped),
            Ok(CanvasSize {
                width: 8192,
                height: 16
            })
        );
        assert_eq!(CanvasSize::new(15, 100), Err(CanvasSizeError::TooSmall));
        assert_eq!(CanvasSize::new(100, 8193), Err(CanvasSizeError::TooLarge));
        assert_eq!(
            CanvasSizeError::TooSmall.to_string(),
            "Each side must be at least 16 px"
        );
        assert_eq!(CanvasSize::DEFAULT.memory_bytes(), 5 * 2560 * 1600 * 4);
        let expected = [
            (CanvasPreset::FullHd, 1920, 1080, "Full HD · 1920 × 1080"),
            (CanvasPreset::Laptop, 2560, 1600, "Laptop · 2560 × 1600"),
            (CanvasPreset::Uhd4k, 3840, 2160, "4K · 3840 × 2160"),
            (
                CanvasPreset::A4Portrait,
                2480,
                3508,
                "A4 portrait · 2480 × 3508 (300 dpi)",
            ),
            (
                CanvasPreset::A4Landscape,
                3508,
                2480,
                "A4 landscape · 3508 × 2480 (300 dpi)",
            ),
            (CanvasPreset::Square, 2048, 2048, "Square · 2048 × 2048"),
        ];
        assert_eq!(CanvasPreset::ALL.len(), expected.len());
        for (preset, w, h, label) in expected {
            assert_eq!(preset.size(), CanvasSize::new(w, h).unwrap());
            assert_eq!(preset.label(), label);
            assert_eq!(CanvasPreset::of(preset.size()), Some(preset));
        }
        assert_eq!(
            CanvasPreset::of(CanvasSize::DEFAULT),
            Some(CanvasPreset::Laptop)
        );
        assert_eq!(CanvasPreset::of(CanvasSize::new(100, 100).unwrap()), None);
        assert_eq!(
            Notebook::with_size(CanvasPreset::FullHd.size()).width(),
            1920
        );
    }

    #[test]
    fn next_layer_name_fills_gaps() {
        let mut d = Drawing::new(10, 10);
        assert_eq!(d.next_layer_name(), "Layer 2");
        d.layers.push(Layer::new("Layer 3"));
        assert_eq!(d.next_layer_name(), "Layer 2");
    }
}
