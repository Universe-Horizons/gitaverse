//! The drawing model: a canvas of layers holding vector strokes.
//!
//! Everything here is plain data with no I/O and no GPUI. Values are quantized when a stroke is
//! committed ([`Stroke::quantize`]), with the precision `drawing.json` stores, so a drawing in
//! memory and the same drawing read back from disk render identically.

use std::fmt;
use std::sync::Arc;

/// Default canvas width of a new drawing, in canvas pixels.
pub const DEFAULT_WIDTH: u32 = 2560;
/// Default canvas height of a new drawing, in canvas pixels.
pub const DEFAULT_HEIGHT: u32 = 1600;
/// Largest canvas side accepted when reading a drawing (bounds memory: 8192² RGBA is 256 MiB
/// per buffer, the layer cache holds a handful).
pub const MAX_SIDE: u32 = 8192;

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
    /// Thin, textured by flow: pressure drives opacity more than width.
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

/// How a stroke responds to the pen: what pressure drives, and whether the pen's tilt broadens
/// and softens it (pencil shading). Stored per stroke, so a stroke renders the same whatever
/// the brush settings became; strokes of the first format version have the brush's
/// [`Dynamics::classic`] response, which is not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dynamics {
    /// What pressure drives.
    pub pressure: PressureDrives,
    /// Tilt broadens and softens the stroke (when the points carry tilt).
    pub tilt: bool,
}

impl Dynamics {
    /// The response every stroke had before dynamics were stored: the pencil's pressure drives
    /// width and opacity, the airbrush's its flow, the others' their width; no tilt.
    pub const fn classic(brush: BrushKind) -> Self {
        Self {
            pressure: match brush {
                BrushKind::Pencil => PressureDrives::Both,
                BrushKind::Airbrush => PressureDrives::Opacity,
                BrushKind::Ink | BrushKind::Marker | BrushKind::Eraser => PressureDrives::Size,
            },
            tilt: false,
        }
    }

    /// The response a new stroke of `brush` gets by default: the classic one, with tilt
    /// shading on the pencil.
    pub const fn default_for(brush: BrushKind) -> Self {
        let mut d = Self::classic(brush);
        d.tilt = matches!(brush, BrushKind::Pencil);
        d
    }

    /// The `dynamics` value of `drawing.json`: `size`, `opacity` or `both`, with `+tilt` when
    /// tilt shades.
    pub fn to_name(self) -> String {
        if self.tilt {
            format!("{}+tilt", self.pressure.as_str())
        } else {
            self.pressure.as_str().to_owned()
        }
    }

    /// Parses a `dynamics` value ([`Dynamics::to_name`]).
    pub fn from_name(name: &str) -> Option<Self> {
        let (pressure, tilt) = match name.strip_suffix("+tilt") {
            Some(p) => (p, true),
            None => (name, false),
        };
        Some(Self {
            pressure: PressureDrives::from_name(pressure)?,
            tilt,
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
}

impl Layer {
    /// An empty, visible, opaque layer.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            opacity: 1.0,
            strokes: Vec::new(),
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
}

impl Drawing {
    /// A blank drawing of `width` × `height` on white paper with one layer.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.clamp(1, MAX_SIDE),
            height: height.clamp(1, MAX_SIDE),
            background: Rgb8::WHITE,
            layers: vec![Layer::new("Layer 1")],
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
}

impl Default for Drawing {
    fn default() -> Self {
        Self::new(DEFAULT_WIDTH, DEFAULT_HEIGHT)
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
    fn next_layer_name_fills_gaps() {
        let mut d = Drawing::new(10, 10);
        assert_eq!(d.next_layer_name(), "Layer 2");
        d.layers.push(Layer::new("Layer 3"));
        assert_eq!(d.next_layer_name(), "Layer 2");
    }
}
