//! `drawing.json`: the deterministic, diff-friendly text form of a [`Notebook`].
//!
//! The writer is hand-made rather than `serde_json::to_string_pretty`, so the layout is fixed:
//! keys in a stable order, two-space indentation, numbers rounded and printed without trailing
//! zeros, one page and one group per line, and one stroke per line, so adding a stroke is a
//! one-line diff. The same notebook always produces the same bytes. The reader uses serde and
//! accepts any JSON layout.
//!
//! ```json
//! {
//!   "format": "gitaverse-imagination-drawing",
//!   "version": 2,
//!   "width": 2560,
//!   "height": 1600,
//!   "background": "#ffffff",
//!   "pages": [
//!     {"id": "p1", "name": "Page 1"},
//!     {"id": "p3", "name": "Cover"}
//!   ],
//!   "groups": [
//!     {"page": "p1", "id": "g1", "name": "Sky", "visible": true, "opacity": 1},
//!     {"page": "p1", "id": "g2", "name": "Stars", "parent": "g1", "visible": false, "opacity": 0.5}
//!   ],
//!   "layers": [
//!     {
//!       "page": "p1",
//!       "name": "Layer 1",
//!       "visible": true,
//!       "opacity": 1,
//!       "strokes": [
//!         {"brush": "ink", "color": "#1d1d1f", "size": 8, "opacity": 1, "points": [[10.5, 20, 0.42], [11, 21.25, 0.5, -0.12, 0.3]]}
//!       ]
//!     },
//!     {
//!       "page": "p1",
//!       "name": "Moon",
//!       "group": "g2",
//!       "visible": true,
//!       "opacity": 1,
//!       "locked": true,
//!       "strokes": []
//!     },
//!     {
//!       "page": "p3",
//!       "name": "Layer 1",
//!       "visible": true,
//!       "opacity": 1,
//!       "strokes": []
//!     }
//!   ]
//! }
//! ```
//!
//! The layout is flat: `pages` lists the pages in the user's order; `groups` and `layers` name
//! their page (and a layer its innermost group, a group its parent). Groups and layers are
//! written page by page in ascending page id order, whatever the user's order, so reordering
//! pages changes only the `pages` lines; within a page, layers are listed bottom first (their
//! order is their stacking order) and groups by id. Page ids (`p<n>`) are unique in the file,
//! group ids (`g<n>`) unique within their page. Every page has the file's `width`, `height`
//! and `background`. Optional keys are left out when they hold their default: `group` and
//! `parent` (the top level), `locked` (false), and `groups` when there is none.
//!
//! Version 1 had no `pages` or `groups` and no `page` key on layers: it reads as a one-page
//! notebook (`p1`, "Page 1"). Saving writes version 2, and that first save's diff is the
//! `version` line, the added `pages` block and one `"page": "p1",` line per layer; the stroke
//! lines do not change. A build that only knows version 1 refuses a version 2 file
//! ([`FormatError::UnsupportedVersion`]), so it never saves over it.
//!
//! A point is `[x, y, pressure]` or `[x, y, pressure, tilt_x, tilt_y]`. Layers are listed
//! bottom first: their order in the array is their stacking order.
//!
//! A paint-bucket fill is a line of the same `strokes` array, in drawing order, told apart by
//! its `fill` key (the colour). `region` is its bounding box `[x, y, width, height]` and `runs`
//! the run lengths over it (see [`FillRegion`]); `seed`, `tolerance` and `sample`
//! (`"layer"` or `"all"`) record how it was made:
//!
//! ```json
//! {"fill": "#e8b04a", "opacity": 1, "seed": [120, 340], "tolerance": 0.2, "sample": "layer", "region": [96, 300, 64, 80], "runs": [0, 40, 24, 40, 24, 4952]}
//! ```
//!
//! Fills did not change the format version: a build without them refuses such a file (a
//! stroke without `brush` is invalid), so it never opens it and never saves over it.
//!
//! A stroke may have a `dynamics` key after `opacity`: what the pen's pressure drove
//! (`"size"`, `"opacity"` or `"both"`) and `+tilt` when the pen's tilt broadened and softened
//! it (pencil shading), for example `"dynamics": "both+tilt"`. It is written only when it
//! differs from the brush's classic response (pencil: both; airbrush: opacity; ink, marker and
//! eraser: size; no tilt), which every stroke without the key has, so files written before it
//! read and render as they did. Dynamics did not change the format version either: a build
//! without them ignores the key (an unknown key of the same version) and draws such a stroke
//! with the classic response, and if it saves, the key is gone; the points are kept.
//!
//! A stroke may also have an `engine` key, after `dynamics` (or after `opacity` when there is
//! no `dynamics`): the pressure response it was drawn with. Strokes drawn since engine 2 carry
//! `"engine": 2` (every brush follows pressure clearly: see `raster`); a stroke without the
//! key has the classic response of the strokes saved before it, so older files read and render
//! as they did. A number this build does not know refuses the file
//! ([`FormatError::Invalid`]), so it is never opened or saved over. The key did not change the
//! format version: a build that predates it ignores it and draws such a stroke with the classic
//! response, and if it saves, the key is gone; the points are kept (the same policy as
//! `dynamics`).
//!
//! Pencil strokes drawn since engine 4 carry `"engine": 4` (the pencil builds up where a stroke
//! goes over itself, `law::Mode::Graphite`; its widths and tones are engine 3's); every other
//! brush still writes `"engine": 3` ([`Engine::current`]), so a drawing without new pencil
//! strokes is written exactly as before and stays readable by a build that knows engine 3. A
//! build that knows only engine 3 refuses a file with an engine-4 stroke, as above, so it never
//! saves over it; strokes written before keep their engine and their bytes. Engine 4 on
//! another brush (never written) has engine 3's laws and is written back as 4.
//!
//! A stroke drawn with tapered ends (`+taper`) may have a `taper_length` key, after `engine`
//! (or after `dynamics`, or `opacity`, when those are not written): how long its ends taper, in
//! brush sizes, from 1 to 8 in steps of 0.5, for example `"taper_length": 4.5`. The default,
//! 2.5 (what every tapered stroke had before the length was a setting), is not written: a
//! stroke without the key has it, so files written before it read, render and save
//! byte-identical, and a stroke at the default is written exactly as it always was. A number
//! that is not on the grid (7.25, 9, 0.5) refuses the file ([`FormatError::Invalid`]), as an
//! engine this build does not know does, so it is never opened or saved over; a length on a
//! stroke without `+taper` is read and dropped, as `"engine": 1` is. The key did not change the
//! format version, and it follows the policy of `dynamics` and `engine` for a build that
//! predates it: it ignores the key and draws the stroke with the 2.5-size taper it always
//! drew, and if it saves, the key is gone; the points and `+taper` are kept.

use std::fmt::Write as _;

use serde::Deserialize;

use crate::model::{
    BrushKind, COORD_DECIMALS, Drawing, Dynamics, Engine, FillRegion, Group, GroupId, Layer,
    MAX_GROUP_DEPTH, MAX_PAGES, MAX_SIDE, MIN_BRUSH_SIZE, Notebook, Page, PageId, Rgb8, Stroke,
    StrokePoint, TaperLength, UNIT_DECIMALS, quantize,
};

/// The `format` value of a drawing file.
pub const FORMAT_NAME: &str = "gitaverse-imagination-drawing";
/// The `format` value of an idea folder's `idea.json`.
pub const IDEA_FORMAT_NAME: &str = "gitaverse-imagination-idea";
/// The newest format version this build reads and writes (it reads 1 too).
pub const FORMAT_VERSION: u32 = 2;
/// The version of an idea folder's `idea.json` (the drawing format's bump did not change it).
pub const IDEA_FORMAT_VERSION: u32 = 1;

/// Why a `drawing.json` could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatError {
    /// Not valid JSON, or not the expected shape.
    #[error("not a valid drawing file: {0}")]
    Invalid(String),
    /// The file names another format.
    #[error("not a Gitaverse drawing")]
    NotADrawing,
    /// Written by a newer Gitaverse; it must not be opened (and so never overwritten).
    #[error("drawing format version {0} is newer than this Gitaverse supports ({FORMAT_VERSION})")]
    UnsupportedVersion(u32),
}

/// Formats `v` rounded to `decimals` places, without trailing zeros (`1.5`, `2`, `-0.25`).
pub fn format_number(v: f32, decimals: u32) -> String {
    let q = quantize(v, decimals);
    let mut s = format!("{:.*}", decimals as usize, q);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" { "0".to_owned() } else { s }
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned())
}

fn write_point(out: &mut String, p: &StrokePoint) {
    out.push('[');
    out.push_str(&format_number(p.x, COORD_DECIMALS));
    out.push_str(", ");
    out.push_str(&format_number(p.y, COORD_DECIMALS));
    out.push_str(", ");
    out.push_str(&format_number(p.pressure, UNIT_DECIMALS));
    if let Some((tx, ty)) = p.tilt {
        out.push_str(", ");
        out.push_str(&format_number(tx, UNIT_DECIMALS));
        out.push_str(", ");
        out.push_str(&format_number(ty, UNIT_DECIMALS));
    }
    out.push(']');
}

fn write_fill(out: &mut String, s: &Stroke, f: &FillRegion) {
    out.push_str("{\"fill\": ");
    out.push_str(&json_string(&s.color.to_hex()));
    out.push_str(", \"opacity\": ");
    out.push_str(&format_number(s.opacity, UNIT_DECIMALS));
    let _ = write!(
        out,
        ", \"seed\": [{}, {}], \"tolerance\": {}, \"sample\": {}",
        f.seed.0,
        f.seed.1,
        format_number(f.tolerance, UNIT_DECIMALS),
        json_string(if f.sample_all { "all" } else { "layer" })
    );
    let _ = write!(
        out,
        ", \"region\": [{}, {}, {}, {}], \"runs\": [",
        f.x, f.y, f.width, f.height
    );
    for (i, r) in f.runs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{r}");
    }
    out.push_str("]}");
}

/// The line of `drawing.json` that holds `s` (without indentation or the comma): the stroke's
/// canonical form, which the history's diff matches strokes by.
pub fn stroke_line(s: &Stroke) -> String {
    let mut out = String::with_capacity(96 + s.points.len() * 24);
    write_stroke(&mut out, s);
    out
}

fn write_stroke(out: &mut String, s: &Stroke) {
    if let Some(f) = &s.fill {
        write_fill(out, s, f);
        return;
    }
    out.push_str("{\"brush\": ");
    out.push_str(&json_string(s.brush.as_str()));
    out.push_str(", \"color\": ");
    out.push_str(&json_string(&s.color.to_hex()));
    out.push_str(", \"size\": ");
    out.push_str(&format_number(s.size, COORD_DECIMALS));
    out.push_str(", \"opacity\": ");
    out.push_str(&format_number(s.opacity, UNIT_DECIMALS));
    if let Some(d) = s.dynamics {
        if !d.classic_drives(s.brush) {
            out.push_str(", \"dynamics\": ");
            out.push_str(&json_string(&d.to_name()));
        }
        if d.engine != Engine::Classic {
            let _ = write!(out, ", \"engine\": {}", d.engine.number());
        }
        if d.taper && !d.taper_length.is_default() {
            let _ = write!(
                out,
                ", \"taper_length\": {}",
                format_number(d.taper_length.sizes(), 1)
            );
        }
    }
    out.push_str(", \"points\": [");
    for (i, p) in s.points.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_point(out, p);
    }
    out.push_str("]}");
}

fn write_layer(out: &mut String, page: PageId, layer: &Layer) {
    out.push_str("    {\n");
    let _ = writeln!(out, "      \"page\": {},", json_string(&page.key()));
    let _ = writeln!(out, "      \"name\": {},", json_string(&layer.name));
    if let Some(g) = layer.group {
        let _ = writeln!(out, "      \"group\": {},", json_string(&g.key()));
    }
    let _ = writeln!(out, "      \"visible\": {},", layer.visible);
    let _ = writeln!(
        out,
        "      \"opacity\": {},",
        format_number(layer.opacity, UNIT_DECIMALS)
    );
    if layer.locked {
        out.push_str("      \"locked\": true,\n");
    }
    if layer.strokes.is_empty() {
        out.push_str("      \"strokes\": []\n");
    } else {
        out.push_str("      \"strokes\": [\n");
        for (si, stroke) in layer.strokes.iter().enumerate() {
            out.push_str("        ");
            write_stroke(out, stroke);
            out.push_str(if si + 1 < layer.strokes.len() {
                ",\n"
            } else {
                "\n"
            });
        }
        out.push_str("      ]\n");
    }
    out.push_str("    }");
}

fn write_group(out: &mut String, page: PageId, g: &Group) {
    let _ = write!(
        out,
        "    {{\"page\": {}, \"id\": {}, \"name\": {}",
        json_string(&page.key()),
        json_string(&g.id.key()),
        json_string(&g.name)
    );
    if let Some(p) = g.parent {
        let _ = write!(out, ", \"parent\": {}", json_string(&p.key()));
    }
    let _ = write!(
        out,
        ", \"visible\": {}, \"opacity\": {}}}",
        g.visible,
        format_number(g.opacity, UNIT_DECIMALS)
    );
}

/// Writes `items` as the lines of a JSON array whose `[` is already written: `[]` when empty.
fn write_lines<T>(out: &mut String, items: &[T], mut write: impl FnMut(&mut String, &T)) {
    if items.is_empty() {
        out.push(']');
        return;
    }
    for (i, item) in items.iter().enumerate() {
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        write(out, item);
    }
    out.push_str("\n  ]");
}

/// The bytes of `drawing.json` for `notebook` (UTF-8, `\n` line ends, final newline).
///
/// Pages are listed in the user's order; groups and layers page by page in ascending page id
/// order (so reordering pages changes only the `pages` lines), layers bottom first.
pub fn to_json(notebook: &Notebook) -> String {
    let points: usize = notebook
        .pages
        .iter()
        .flat_map(|p| &p.drawing.layers)
        .flat_map(|l| &l.strokes)
        .map(|s| 96 + s.points.len() * 24)
        .sum();
    let mut out = String::with_capacity(512 + notebook.pages.len() * 160 + points);
    out.push_str("{\n");
    let _ = writeln!(out, "  \"format\": {},", json_string(FORMAT_NAME));
    let _ = writeln!(out, "  \"version\": {FORMAT_VERSION},");
    let _ = writeln!(out, "  \"width\": {},", notebook.width());
    let _ = writeln!(out, "  \"height\": {},", notebook.height());
    let _ = writeln!(
        out,
        "  \"background\": {},",
        json_string(&notebook.background().to_hex())
    );
    out.push_str("  \"pages\": [");
    write_lines(&mut out, &notebook.pages, |out, p| {
        let _ = write!(
            out,
            "    {{\"id\": {}, \"name\": {}}}",
            json_string(&p.id.key()),
            json_string(&p.name)
        );
    });
    out.push_str(",\n");
    let mut by_id: Vec<&Page> = notebook.pages.iter().collect();
    by_id.sort_by_key(|p| p.id);
    let mut groups: Vec<(PageId, &Group)> = by_id
        .iter()
        .flat_map(|p| p.drawing.groups.iter().map(move |g| (p.id, g)))
        .collect();
    groups.sort_by_key(|(page, g)| (*page, g.id));
    if !groups.is_empty() {
        out.push_str("  \"groups\": [");
        write_lines(&mut out, &groups, |out, (page, g)| {
            write_group(out, *page, g);
        });
        out.push_str(",\n");
    }
    let layers: Vec<(PageId, &Layer)> = by_id
        .iter()
        .flat_map(|p| p.drawing.layers.iter().map(move |l| (p.id, l)))
        .collect();
    out.push_str("  \"layers\": [");
    write_lines(&mut out, &layers, |out, (page, l)| {
        write_layer(out, *page, l);
    });
    out.push_str("\n}\n");
    out
}

#[derive(Deserialize)]
struct Header {
    format: Option<String>,
    version: Option<u32>,
}

#[derive(Deserialize)]
struct FileV1 {
    width: u32,
    height: u32,
    background: String,
    layers: Vec<LayerV1>,
}

#[derive(Deserialize)]
struct LayerV1 {
    name: String,
    visible: bool,
    opacity: f32,
    strokes: Vec<StrokeV1>,
}

#[derive(Deserialize)]
struct FileV2 {
    width: u32,
    height: u32,
    background: String,
    pages: Vec<PageV2>,
    #[serde(default)]
    groups: Vec<GroupV2>,
    layers: Vec<LayerV2>,
}

#[derive(Deserialize)]
struct PageV2 {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct GroupV2 {
    page: String,
    id: String,
    name: String,
    parent: Option<String>,
    visible: bool,
    opacity: f32,
}

#[derive(Deserialize)]
struct LayerV2 {
    page: String,
    name: String,
    group: Option<String>,
    visible: bool,
    opacity: f32,
    #[serde(default)]
    locked: bool,
    strokes: Vec<StrokeV1>,
}

/// A stroke line, or a fill line (with `fill` instead of `brush`, `color`, `size` and
/// `points`).
#[derive(Deserialize)]
struct StrokeV1 {
    brush: Option<String>,
    color: Option<String>,
    size: Option<f32>,
    opacity: f32,
    points: Option<Vec<Vec<f32>>>,
    dynamics: Option<String>,
    engine: Option<u32>,
    taper_length: Option<f32>,
    fill: Option<String>,
    seed: Option<(u32, u32)>,
    tolerance: Option<f32>,
    sample: Option<String>,
    region: Option<(u32, u32, u32, u32)>,
    runs: Option<Vec<u32>>,
}

#[expect(
    clippy::many_single_char_names,
    reason = "x, y, w, h of the region as the file names them"
)]
fn parse_fill(s: StrokeV1, width: u32, height: u32) -> Result<Stroke, FormatError> {
    let invalid = |why: &str| FormatError::Invalid(why.to_owned());
    let hex = s.fill.unwrap_or_default();
    let color =
        Rgb8::from_hex(&hex).ok_or_else(|| FormatError::Invalid(format!("bad colour {hex}")))?;
    let (x, y, w, h) = s
        .region
        .ok_or_else(|| invalid("a fill without \"region\""))?;
    let runs = s.runs.ok_or_else(|| invalid("a fill without \"runs\""))?;
    let sample_all = match s.sample.as_deref() {
        None | Some("layer") => false,
        Some("all") => true,
        Some(other) => return Err(FormatError::Invalid(format!("unknown sample {other}"))),
    };
    let region = FillRegion {
        seed: s.seed.unwrap_or((x, y)),
        tolerance: s.tolerance.unwrap_or(0.0),
        sample_all,
        x,
        y,
        width: w,
        height: h,
        runs,
    };
    if !region.is_valid(width, height) {
        return Err(invalid("a fill region outside the canvas"));
    }
    Ok(Stroke::fill(region, color, s.opacity))
}

fn parse_stroke(s: StrokeV1, width: u32, height: u32) -> Result<Stroke, FormatError> {
    if s.fill.is_some() {
        return parse_fill(s, width, height);
    }
    let name = s
        .brush
        .ok_or_else(|| FormatError::Invalid("a stroke without \"brush\"".to_owned()))?;
    let brush = BrushKind::from_name(&name)
        .ok_or_else(|| FormatError::Invalid(format!("unknown brush {name}")))?;
    let hex = s.color.unwrap_or_default();
    let color =
        Rgb8::from_hex(&hex).ok_or_else(|| FormatError::Invalid(format!("bad colour {hex}")))?;
    let raw = s.points.unwrap_or_default();
    let mut points = Vec::with_capacity(raw.len());
    for p in &raw {
        points.push(match p.as_slice() {
            [x, y, pressure] => StrokePoint::new(*x, *y, *pressure),
            [x, y, pressure, tx, ty] => StrokePoint {
                x: *x,
                y: *y,
                pressure: *pressure,
                tilt: Some((*tx, *ty)),
            },
            _ => {
                return Err(FormatError::Invalid(format!(
                    "a point has {} numbers (3 or 5 expected)",
                    p.len()
                )));
            }
        });
    }
    let engine = match s.engine {
        None => Engine::Classic,
        Some(n) => Engine::from_number(n)
            .ok_or_else(|| FormatError::Invalid(format!("unknown engine {n}")))?,
    };
    let taper_length = match s.taper_length {
        None => TaperLength::DEFAULT,
        Some(n) => TaperLength::from_sizes(n)
            .ok_or_else(|| FormatError::Invalid(format!("unknown taper length {n}")))?,
    };
    let dynamics = match s.dynamics.as_deref() {
        None => (engine != Engine::Classic).then(|| Dynamics {
            engine,
            ..Dynamics::classic(brush)
        }),
        Some(name) => {
            let named = Dynamics::from_name(name)
                .ok_or_else(|| FormatError::Invalid(format!("unknown dynamics {name}")))?;
            Some(Dynamics {
                engine,
                taper_length: if named.taper {
                    taper_length
                } else {
                    TaperLength::DEFAULT
                },
                ..named
            })
        }
    };
    let mut stroke = Stroke {
        brush,
        color,
        size: s.size.unwrap_or(MIN_BRUSH_SIZE),
        opacity: s.opacity,
        points,
        fill: None,
        dynamics,
    };
    stroke.quantize();
    Ok(stroke)
}

/// The version a file declares, checked against [`FORMAT_VERSION`] (also used before
/// overwriting a file, so a newer drawing is never replaced by an older format).
///
/// # Errors
///
/// [`FormatError::UnsupportedVersion`] for a newer file, [`FormatError::NotADrawing`] for
/// another format, [`FormatError::Invalid`] for malformed JSON.
pub fn check_version(bytes: &[u8]) -> Result<u32, FormatError> {
    let header: Header =
        serde_json::from_slice(bytes).map_err(|e| FormatError::Invalid(e.to_string()))?;
    if header.format.as_deref() != Some(FORMAT_NAME) {
        return Err(FormatError::NotADrawing);
    }
    let version = header
        .version
        .ok_or_else(|| FormatError::Invalid("missing \"version\"".to_owned()))?;
    if version > FORMAT_VERSION {
        return Err(FormatError::UnsupportedVersion(version));
    }
    if version == 0 {
        return Err(FormatError::Invalid("version 0".to_owned()));
    }
    Ok(version)
}

/// Parses `drawing.json` into a notebook (a version 1 file is one page, `p1` "Page 1").
/// Values are quantized to the stored precision and clamped to their ranges, and the notebook
/// is normalized ([`Notebook::normalize`]: an empty page gets a layer, split or empty groups
/// are repaired rather than refused).
///
/// # Errors
///
/// See [`check_version`]; [`FormatError::Invalid`] for a canvas size out of range, an unknown
/// brush, a bad colour, a point that is not 3 or 5 numbers, no pages or too many, a bad or
/// duplicate page or group id, a reference to a page or group that does not exist, a parent
/// cycle or groups nested deeper than [`MAX_GROUP_DEPTH`].
pub fn from_json(bytes: &[u8]) -> Result<Notebook, FormatError> {
    let version = check_version(bytes)?;
    let mut notebook = if version == 1 {
        Notebook::from_drawing(read_v1(bytes)?)
    } else {
        read_v2(bytes)?
    };
    notebook.normalize();
    Ok(notebook)
}

fn check_canvas(width: u32, height: u32) -> Result<(), FormatError> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(FormatError::Invalid(format!(
            "canvas {width}×{height} is outside 1..={MAX_SIDE}"
        )));
    }
    Ok(())
}

fn unit(v: f32) -> f32 {
    quantize(v.clamp(0.0, 1.0), UNIT_DECIMALS)
}

fn read_v1(bytes: &[u8]) -> Result<Drawing, FormatError> {
    let file: FileV1 =
        serde_json::from_slice(bytes).map_err(|e| FormatError::Invalid(e.to_string()))?;
    check_canvas(file.width, file.height)?;
    let background = Rgb8::from_hex(&file.background)
        .ok_or_else(|| FormatError::Invalid(format!("bad colour {}", file.background)))?;
    let mut layers = Vec::with_capacity(file.layers.len());
    for l in file.layers {
        let mut strokes = Vec::with_capacity(l.strokes.len());
        for s in l.strokes {
            strokes.push(parse_stroke(s, file.width, file.height)?);
        }
        layers.push(Layer {
            name: l.name,
            visible: l.visible,
            opacity: unit(l.opacity),
            strokes,
            group: None,
            locked: false,
        });
    }
    Ok(Drawing {
        width: file.width,
        height: file.height,
        background,
        layers,
        groups: Vec::new(),
    })
}

fn invalid(why: impl Into<String>) -> FormatError {
    FormatError::Invalid(why.into())
}

fn read_v2(bytes: &[u8]) -> Result<Notebook, FormatError> {
    let file: FileV2 =
        serde_json::from_slice(bytes).map_err(|e| FormatError::Invalid(e.to_string()))?;
    check_canvas(file.width, file.height)?;
    let background = Rgb8::from_hex(&file.background)
        .ok_or_else(|| invalid(format!("bad colour {}", file.background)))?;
    if file.pages.is_empty() {
        return Err(invalid("no pages"));
    }
    if file.pages.len() > MAX_PAGES {
        return Err(invalid(format!(
            "{} pages (at most {MAX_PAGES})",
            file.pages.len()
        )));
    }
    let mut pages: Vec<Page> = Vec::with_capacity(file.pages.len());
    for p in file.pages {
        let id = PageId::parse(&p.id).ok_or_else(|| invalid(format!("bad page id {}", p.id)))?;
        if pages.iter().any(|q| q.id == id) {
            return Err(invalid(format!("duplicate page id {}", p.id)));
        }
        let mut drawing = Drawing::new(file.width, file.height);
        drawing.background = background;
        drawing.layers.clear();
        pages.push(Page {
            id,
            name: p.name,
            drawing,
        });
    }
    let ids: Vec<PageId> = pages.iter().map(|p| p.id).collect();
    let page_index = |key: &str| -> Result<usize, FormatError> {
        let id = PageId::parse(key).ok_or_else(|| invalid(format!("bad page id {key}")))?;
        ids.iter()
            .position(|&p| p == id)
            .ok_or_else(|| invalid(format!("unknown page {key}")))
    };
    let group_id =
        |key: &str| GroupId::parse(key).ok_or_else(|| invalid(format!("bad group id {key}")));
    let mut groups: Vec<(usize, Group)> = Vec::with_capacity(file.groups.len());
    for g in file.groups {
        let page = page_index(&g.page)?;
        let id = group_id(&g.id)?;
        if groups.iter().any(|(p, q)| *p == page && q.id == id) {
            return Err(invalid(format!(
                "duplicate group id {} on {}",
                g.id, g.page
            )));
        }
        let parent = g.parent.as_deref().map(group_id).transpose()?;
        groups.push((
            page,
            Group {
                id,
                name: g.name,
                parent,
                visible: g.visible,
                opacity: unit(g.opacity),
            },
        ));
    }
    for (page, g) in &groups {
        pages[*page].drawing.groups.push(g.clone());
    }
    for page in &mut pages {
        let d = &mut page.drawing;
        d.groups.sort_by_key(|g| g.id);
        for g in &d.groups {
            if let Some(parent) = g.parent
                && d.group(parent).is_none()
            {
                return Err(invalid(format!(
                    "group {} has an unknown parent {parent}",
                    g.id
                )));
            }
        }
        for g in &d.groups {
            // Walk up: a chain longer than the depth limit is a cycle or too deep.
            let mut depth = 1;
            let mut next = g.parent;
            while let Some(p) = next {
                depth += 1;
                if p == g.id {
                    return Err(invalid(format!("group {} is its own ancestor", g.id)));
                }
                if depth > MAX_GROUP_DEPTH {
                    return Err(invalid(format!(
                        "group {} is nested deeper than {MAX_GROUP_DEPTH} (or in a cycle)",
                        g.id
                    )));
                }
                next = d.group(p).and_then(|x| x.parent);
            }
        }
    }
    for l in file.layers {
        let page = page_index(&l.page)?;
        let d = &mut pages[page].drawing;
        let group = l.group.as_deref().map(group_id).transpose()?;
        if let Some(g) = group
            && d.group(g).is_none()
        {
            return Err(invalid(format!("unknown group {g} on {}", l.page)));
        }
        let mut strokes = Vec::with_capacity(l.strokes.len());
        for s in l.strokes {
            strokes.push(parse_stroke(s, file.width, file.height)?);
        }
        d.layers.push(Layer {
            name: l.name,
            visible: l.visible,
            opacity: unit(l.opacity),
            strokes,
            group,
            locked: l.locked,
        });
    }
    Ok(Notebook { pages })
}

/// The bytes of an idea folder's `idea.json` (it keeps the folder in git when it is empty).
pub fn idea_json() -> String {
    format!(
        "{{\n  \"format\": {},\n  \"version\": {IDEA_FORMAT_VERSION}\n}}\n",
        json_string(IDEA_FORMAT_NAME)
    )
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

    fn sample_drawing() -> Drawing {
        let mut d = Drawing::new(640, 480);
        d.background = Rgb8::new(250, 248, 240);
        d.layers[0].strokes.push(Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::new(0x1d, 0x1d, 0x1f),
            size: 8.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(10.5, 20.0, 0.42),
                StrokePoint {
                    x: 11.0,
                    y: 21.25,
                    pressure: 0.5,
                    tilt: Some((-0.12, 0.3)),
                },
            ],
            fill: None,
            dynamics: None,
        });
        let mut top = Layer::new("Ink \"top\"");
        top.visible = false;
        top.opacity = 0.5;
        d.layers.push(top);
        d
    }

    fn sample() -> Notebook {
        Notebook::from_drawing(sample_drawing())
    }

    /// The first page's drawing of `json`.
    fn first(json: &str) -> Drawing {
        from_json(json.as_bytes()).unwrap().pages.remove(0).drawing
    }

    #[test]
    fn numbers_have_no_trailing_zeros() {
        assert_eq!(format_number(1.0, 2), "1");
        assert_eq!(format_number(1.5, 2), "1.5");
        assert_eq!(format_number(1.256, 2), "1.26");
        assert_eq!(format_number(-0.25, 3), "-0.25");
        assert_eq!(format_number(-0.0001, 3), "0");
        assert_eq!(format_number(100.0, 2), "100");
    }

    const SAMPLE_V2: &str = r##"{
  "format": "gitaverse-imagination-drawing",
  "version": 2,
  "width": 640,
  "height": 480,
  "background": "#faf8f0",
  "pages": [
    {"id": "p1", "name": "Page 1"}
  ],
  "layers": [
    {
      "page": "p1",
      "name": "Layer 1",
      "visible": true,
      "opacity": 1,
      "strokes": [
        {"brush": "ink", "color": "#1d1d1f", "size": 8, "opacity": 1, "points": [[10.5, 20, 0.42], [11, 21.25, 0.5, -0.12, 0.3]]}
      ]
    },
    {
      "page": "p1",
      "name": "Ink \"top\"",
      "visible": false,
      "opacity": 0.5,
      "strokes": []
    }
  ]
}
"##;

    /// The same drawing as written by version 1.
    const SAMPLE_V1: &str = r##"{
  "format": "gitaverse-imagination-drawing",
  "version": 1,
  "width": 640,
  "height": 480,
  "background": "#faf8f0",
  "layers": [
    {
      "name": "Layer 1",
      "visible": true,
      "opacity": 1,
      "strokes": [
        {"brush": "ink", "color": "#1d1d1f", "size": 8, "opacity": 1, "points": [[10.5, 20, 0.42], [11, 21.25, 0.5, -0.12, 0.3]]}
      ]
    },
    {
      "name": "Ink \"top\"",
      "visible": false,
      "opacity": 0.5,
      "strokes": []
    }
  ]
}
"##;

    #[test]
    fn layout_is_one_stroke_per_line() {
        assert_eq!(to_json(&sample()), SAMPLE_V2);
    }

    #[test]
    fn version_1_converts_to_version_2_touching_only_the_header_pages_and_page_keys() {
        let nb = from_json(SAMPLE_V1.as_bytes()).unwrap();
        assert_eq!(nb, sample());
        assert_eq!(nb.pages.len(), 1);
        assert_eq!(nb.pages[0].id, PageId(1));
        assert_eq!(nb.pages[0].name, "Page 1");
        assert!(nb.pages[0].drawing.groups.is_empty());
        let v2 = to_json(&nb);
        assert_eq!(v2, SAMPLE_V2);
        // Every stroke line of the v1 file is in the v2 file, byte for byte.
        let strokes = |s: &str| -> Vec<String> {
            s.lines()
                .filter(|l| l.starts_with("        {"))
                .map(str::to_owned)
                .collect()
        };
        assert!(!strokes(SAMPLE_V1).is_empty());
        assert_eq!(strokes(SAMPLE_V1), strokes(&v2));
        // The diff: the version line, the pages block, and one page line per layer.
        let old: Vec<&str> = SAMPLE_V1.lines().collect();
        let added: Vec<&str> = v2.lines().filter(|l| !old.contains(l)).collect();
        assert_eq!(
            added,
            [
                "  \"version\": 2,",
                "  \"pages\": [",
                "    {\"id\": \"p1\", \"name\": \"Page 1\"}",
                "  ],",
                "      \"page\": \"p1\",",
                "      \"page\": \"p1\","
            ]
        );
        let new: Vec<&str> = v2.lines().collect();
        let removed: Vec<&str> = old.iter().copied().filter(|l| !new.contains(l)).collect();
        assert_eq!(removed, ["  \"version\": 1,"]);
    }

    /// A notebook with three pages (ids out of the user's order), groups, a lock.
    fn rich() -> Notebook {
        let mut nb = sample();
        nb.pages[0].name = "Cover".into();
        let mut p3 = nb.blank_page();
        p3.id = PageId(3);
        p3.name = "Sky".into();
        let d = &mut p3.drawing;
        d.layers.push(Layer::new("Moon"));
        d.layers.push(Layer::new("Stars"));
        d.groups.push(Group::new(GroupId(1), "Night", None));
        let mut inner = Group::new(GroupId(2), "Up \"high\"", Some(GroupId(1)));
        inner.visible = false;
        inner.opacity = 0.5;
        d.groups.push(inner);
        d.layers[1].group = Some(GroupId(1));
        d.layers[1].locked = true;
        d.layers[2].group = Some(GroupId(2));
        d.layers[2].strokes = nb.pages[0].drawing.layers[0].strokes.clone();
        let mut p2 = nb.blank_page();
        p2.id = PageId(2);
        p2.name = "Page 2".into();
        // The user's order: p3, p1, p2.
        nb.pages.insert(0, p3);
        nb.pages.push(p2);
        nb.normalize();
        nb
    }

    #[test]
    fn version_2_round_trips_byte_for_byte() {
        let nb = rich();
        let a = to_json(&nb);
        let back = from_json(a.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), a);
        // Written twice, the same bytes.
        assert_eq!(to_json(&nb), a);
        assert!(a.contains(
            "  \"pages\": [\n    {\"id\": \"p3\", \"name\": \"Sky\"},\n    {\"id\": \"p1\", \"name\": \"Cover\"},\n    {\"id\": \"p2\", \"name\": \"Page 2\"}\n  ],\n"
        ));
        assert!(a.contains(
            "  \"groups\": [\n    {\"page\": \"p3\", \"id\": \"g1\", \"name\": \"Night\", \"visible\": true, \"opacity\": 1},\n    {\"page\": \"p3\", \"id\": \"g2\", \"name\": \"Up \\\"high\\\"\", \"parent\": \"g1\", \"visible\": false, \"opacity\": 0.5}\n  ],\n"
        ));
        assert!(a.contains(
            "      \"page\": \"p3\",\n      \"name\": \"Moon\",\n      \"group\": \"g1\",\n      \"visible\": true,\n      \"opacity\": 1,\n      \"locked\": true,\n      \"strokes\": []\n"
        ));
        // Layers are written page by page in id order: p1's before p2's before p3's.
        let at = |needle: &str| a.find(needle).unwrap();
        assert!(at("\"page\": \"p1\",\n      \"name\"") < at("\"page\": \"p2\",\n      \"name\""));
        assert!(at("\"page\": \"p2\",\n      \"name\"") < at("\"page\": \"p3\",\n      \"name\""));
        // Without groups, there is no groups key.
        assert!(!to_json(&sample()).contains("\"groups\""));
    }

    fn section<'a>(json: &'a str, key: &str) -> &'a str {
        let start = json.find(&format!("  \"{key}\": [")).unwrap();
        let rest = &json[start..];
        let end = rest.find("\n  ]").map_or(rest.len(), |e| e + 4);
        &rest[..end]
    }

    #[test]
    fn reordering_pages_changes_only_the_pages_lines() {
        let nb = rich();
        let mut moved = nb.clone();
        moved.pages.swap(0, 2);
        let (a, b) = (to_json(&nb), to_json(&moved));
        assert_ne!(section(&a, "pages"), section(&b, "pages"));
        assert_eq!(section(&a, "layers"), section(&b, "layers"));
        assert_eq!(section(&a, "groups"), section(&b, "groups"));
        let changed = a.lines().zip(b.lines()).filter(|(x, y)| x != y).count();
        assert_eq!(a.lines().count(), b.lines().count());
        assert_eq!(changed, 2);
    }

    #[test]
    fn moving_a_layer_into_a_group_changes_one_line() {
        let nb = rich();
        let mut moved = nb.clone();
        // "Layer 1" of p3 (index 0) joins "Night", which then starts at it: still contiguous.
        moved.pages[0].drawing.layers[0].group = Some(GroupId(1));
        let (a, b) = (to_json(&nb), to_json(&moved));
        let a_lines: Vec<&str> = a.lines().collect();
        let b_lines: Vec<&str> = b.lines().collect();
        assert_eq!(b_lines.len(), a_lines.len() + 1);
        let extra: Vec<&&str> = b_lines.iter().filter(|l| !a_lines.contains(l)).collect();
        assert!(extra.is_empty(), "{extra:?}");
        // One inserted line, everything else in place.
        let pos = a_lines
            .iter()
            .zip(&b_lines)
            .position(|(x, y)| x != y)
            .unwrap();
        assert_eq!(b_lines[pos], "      \"group\": \"g1\",");
        assert_eq!(&b_lines[pos + 1..], &a_lines[pos..]);
    }

    fn rejects(json: &str, why: &str) {
        assert!(
            matches!(from_json(json.as_bytes()), Err(FormatError::Invalid(_))),
            "{why}: {:?}",
            from_json(json.as_bytes()).map(|_| ())
        );
    }

    #[test]
    fn bad_references_and_ids_are_refused() {
        let a = to_json(&rich());
        rejects(
            &a.replace(
                "{\"id\": \"p2\", \"name\": \"Page 2\"}",
                "{\"id\": \"p1\", \"name\": \"Page 2\"}",
            ),
            "duplicate page id",
        );
        rejects(
            &a.replace("{\"id\": \"p2\",", "{\"id\": \"p02\","),
            "bad page id",
        );
        rejects(
            &a.replacen(
                "\"page\": \"p3\",\n      \"name\"",
                "\"page\": \"p9\",\n      \"name\"",
                1,
            ),
            "unknown page on a layer",
        );
        rejects(
            &a.replace("\"group\": \"g2\"", "\"group\": \"g7\""),
            "unknown group on a layer",
        );
        rejects(
            &a.replace(
                "{\"page\": \"p3\", \"id\": \"g1\"",
                "{\"page\": \"p1\", \"id\": \"g1\"",
            ),
            "a group of another page",
        );
        rejects(
            &a.replace("\"id\": \"g2\", \"name\"", "\"id\": \"g1\", \"name\""),
            "duplicate group id",
        );
        rejects(
            &a.replace(
                "\"name\": \"Night\", \"visible\"",
                "\"name\": \"Night\", \"parent\": \"g2\", \"visible\"",
            ),
            "a parent cycle",
        );
        rejects(
            &a.replace("\"parent\": \"g1\"", "\"parent\": \"g5\""),
            "an unknown parent",
        );
        rejects(
            &a.replace(
                "  \"pages\": [\n    {\"id\": \"p3\", \"name\": \"Sky\"},\n    {\"id\": \"p1\", \"name\": \"Cover\"},\n    {\"id\": \"p2\", \"name\": \"Page 2\"}\n  ],",
                "  \"pages\": [],",
            ),
            "no pages",
        );
    }

    #[test]
    fn groups_nested_deeper_than_four_are_refused() {
        let mut nb = Notebook::new(100, 100);
        let d = &mut nb.pages[0].drawing;
        for id in 1..=5 {
            d.groups.push(Group::new(
                GroupId(id),
                format!("G{id}"),
                (id > 1).then(|| GroupId(id - 1)),
            ));
        }
        d.layers[0].group = Some(GroupId(5));
        // Written as is (the writer does not check), refused when read.
        rejects(&to_json(&nb), "depth 5");
        nb.pages[0].drawing.groups.pop();
        nb.pages[0].drawing.layers[0].group = Some(GroupId(4));
        let ok = from_json(to_json(&nb).as_bytes()).unwrap();
        assert_eq!(ok.pages[0].drawing.groups.len(), 4);
        assert_eq!(ok.pages[0].drawing.depth_of_group(GroupId(4)), 4);
    }

    #[test]
    fn split_and_empty_groups_are_repaired_on_read() {
        let mut nb = Notebook::new(100, 100);
        let d = &mut nb.pages[0].drawing;
        d.layers = ["A", "B", "C"].map(Layer::new).to_vec();
        d.groups.push(Group::new(GroupId(1), "Split", None));
        d.groups.push(Group::new(GroupId(2), "Empty", None));
        d.layers[0].group = Some(GroupId(1));
        d.layers[2].group = Some(GroupId(1));
        let read = from_json(to_json(&nb).as_bytes()).unwrap();
        let d = &read.pages[0].drawing;
        let names: Vec<&str> = d.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"], "not reordered");
        assert_eq!(d.layers[0].group, Some(GroupId(1)));
        assert_eq!(d.layers[2].group, None, "the second run left the group");
        assert_eq!(d.groups.len(), 1, "the empty group is gone");
        // A page without layers gets one.
        let mut bare = to_json(&Notebook::new(100, 100));
        bare = bare.replace(
            "{\"id\": \"p1\", \"name\": \"Page 1\"}",
            "{\"id\": \"p1\", \"name\": \"Page 1\"},\n    {\"id\": \"p2\", \"name\": \"Empty\"}",
        );
        let read = from_json(bare.as_bytes()).unwrap();
        assert_eq!(read.pages[1].drawing.layers.len(), 1);
        assert_eq!(read.pages[1].drawing.layers[0].name, "Layer 1");
    }

    #[test]
    fn versions_1_and_2_are_read_and_3_refused() {
        assert_eq!(check_version(SAMPLE_V1.as_bytes()), Ok(1));
        assert_eq!(check_version(SAMPLE_V2.as_bytes()), Ok(2));
        let v3 = SAMPLE_V2.replace("\"version\": 2", "\"version\": 3");
        assert_eq!(
            from_json(v3.as_bytes()),
            Err(FormatError::UnsupportedVersion(3))
        );
        assert_eq!(
            check_version(v3.as_bytes()),
            Err(FormatError::UnsupportedVersion(3))
        );
    }

    #[test]
    fn round_trips_and_is_byte_identical() {
        let d = sample();
        let a = to_json(&d);
        let back = from_json(a.as_bytes()).unwrap();
        assert_eq!(back, d);
        assert_eq!(to_json(&back), a);
    }

    #[test]
    fn values_are_quantized_on_read() {
        let json = to_json(&sample()).replace("10.5, 20, 0.42", "10.5049, 20.0001, 0.42049");
        let d = first(&json);
        assert_eq!(
            d.layers[0].strokes[0].points[0],
            StrokePoint::new(10.5, 20.0, 0.42)
        );
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(
            from_json(br#"{"format": "something", "version": 1}"#),
            Err(FormatError::NotADrawing)
        );
        assert!(matches!(
            from_json(b"not json"),
            Err(FormatError::Invalid(_))
        ));
        for json in [SAMPLE_V1, SAMPLE_V2] {
            let bad_point = json.replace("[10.5, 20, 0.42]", "[10.5, 20]");
            rejects(&bad_point, "a point of 2 numbers");
            let bad_brush = json.replace("\"ink\"", "\"crayon\"");
            rejects(&bad_brush, "an unknown brush");
            let huge = json.replace("\"width\": 640", "\"width\": 100000");
            rejects(&huge, "a huge canvas");
        }
    }

    #[test]
    fn unknown_fields_of_the_same_version_are_ignored() {
        let json = to_json(&sample()).replace(
            "\"width\": 640,",
            "\"width\": 640,\n  \"comment\": \"hand edited\",",
        );
        assert_eq!(from_json(json.as_bytes()).unwrap(), sample());
    }

    fn with_fill() -> Notebook {
        let mut d = sample_drawing();
        let mut region = FillRegion::from_mask(
            (96, 300),
            (4, 2),
            [true, true, false, false, false, true, true, true],
        );
        region.seed = (97, 300);
        region.tolerance = 0.2;
        d.layers[0]
            .strokes
            .push(Stroke::fill(region, Rgb8::new(0xe8, 0xb0, 0x4a), 1.0));
        Notebook::from_drawing(d)
    }

    #[test]
    fn fills_are_one_line_and_round_trip() {
        let d = with_fill();
        let json = to_json(&d);
        assert!(json.contains(
            "        {\"fill\": \"#e8b04a\", \"opacity\": 1, \"seed\": [97, 300], \"tolerance\": 0.2, \"sample\": \"layer\", \"region\": [96, 300, 4, 2], \"runs\": [0, 2, 3, 3]}\n"
        ));
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, d);
        assert_eq!(to_json(&back), json);
        let line = json
            .lines()
            .find(|l| l.contains("\"fill\""))
            .unwrap()
            .trim()
            .trim_end_matches(',');
        assert_eq!(stroke_line(&d.pages[0].drawing.layers[0].strokes[1]), line);
    }

    #[test]
    fn bad_fills_are_refused() {
        let json = to_json(&with_fill());
        for (from, to) in [
            ("[96, 300, 4, 2]", "[96, 300, 4000, 2]"),
            ("\"runs\": [0, 2, 3, 3]", "\"runs\": [0, 2, 3, 30]"),
            ("\"sample\": \"layer\"", "\"sample\": \"some\""),
            ("\"fill\": \"#e8b04a\"", "\"fill\": \"orange\""),
        ] {
            rejects(&json.replace(from, to), to);
        }
        let no_runs = json.replace(", \"runs\": [0, 2, 3, 3]", "");
        assert!(from_json(no_runs.as_bytes()).is_err());
    }

    #[test]
    fn idea_json_is_valid_and_keeps_version_1() {
        let v: serde_json::Value = serde_json::from_str(&idea_json()).unwrap();
        assert_eq!(v["format"], IDEA_FORMAT_NAME);
        assert_eq!(v["version"], 1);
    }

    #[test]
    fn dynamics_are_written_only_when_not_classic_and_read_back() {
        let mut d = sample_drawing();
        let mut pencil = d.layers[0].strokes[0].clone();
        pencil.brush = BrushKind::Pencil;
        pencil.dynamics = Some(Dynamics {
            tilt: true,
            ..Dynamics::classic(BrushKind::Pencil)
        });
        pencil.quantize();
        d.layers[0].strokes.push(pencil);
        let mut classic = d.layers[0].strokes[0].clone();
        classic.dynamics = Some(Dynamics::classic(BrushKind::Ink));
        classic.quantize();
        assert_eq!(classic.dynamics, None, "the classic response is not stored");
        let nb = Notebook::from_drawing(d);
        let json = to_json(&nb);
        assert!(json.contains("\"opacity\": 1, \"dynamics\": \"both+tilt\", \"points\""));
        assert_eq!(json.matches("\"dynamics\"").count(), 1);
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), json);
        // Every value parses; an unknown one is refused rather than misread.
        for name in ["size", "opacity", "both", "size+tilt", "opacity+tilt"] {
            let read = first(&json.replace("both+tilt", name));
            let s = &read.layers[0].strokes[1];
            assert_eq!(s.dynamics().to_name(), name);
        }
        assert!(from_json(json.replace("both+tilt", "loud").as_bytes()).is_err());
    }

    #[test]
    fn the_engine_is_written_only_for_engines_after_the_classic_one_and_read_back() {
        let mut d = sample_drawing();
        let base = d.layers[0].strokes[0].clone();
        // An ink stroke with the classic drives and engine 2: `engine` after `opacity`.
        let mut ink = base.clone();
        ink.dynamics = Some(Dynamics::default_for(BrushKind::Ink));
        ink.quantize();
        // A marker whose pressure drives both, engine 2: `engine` after `dynamics`.
        let mut marker = base.clone();
        marker.brush = BrushKind::Marker;
        marker.dynamics = Some(Dynamics {
            pressure: crate::model::PressureDrives::Both,
            ..Dynamics::default_for(BrushKind::Marker)
        });
        marker.quantize();
        d.layers[0].strokes.push(ink.clone());
        d.layers[0].strokes.push(marker.clone());
        let nb = Notebook::from_drawing(d);
        let json = to_json(&nb);
        assert!(
            json.contains("\"opacity\": 1, \"engine\": 3, \"points\""),
            "{json}"
        );
        assert!(json.contains("\"dynamics\": \"both\", \"engine\": 3, \"points\""));
        assert_eq!(
            json.matches("\"engine\"").count(),
            2,
            "classic strokes have none"
        );
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), json, "byte-stable");
        let strokes = &back.pages[0].drawing.layers[0].strokes;
        assert_eq!(strokes[0].dynamics(), Dynamics::classic(BrushKind::Ink));
        assert_eq!(strokes[1].dynamics(), Dynamics::default_for(BrushKind::Ink));
        assert_eq!(
            strokes[2].dynamics(),
            Dynamics {
                pressure: crate::model::PressureDrives::Both,
                ..Dynamics::default_for(BrushKind::Marker)
            }
        );
        // `"engine": 1` is the classic response, written without the key.
        let one = from_json(
            json.replacen("\"engine\": 3", "\"engine\": 1", 1)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(one.pages[0].drawing.layers[0].strokes[1].dynamics, None);
        // An engine this build does not know refuses the file, so it is never saved over.
        let five = json.replacen("\"engine\": 3", "\"engine\": 5", 1);
        assert!(
            matches!(from_json(five.as_bytes()), Err(FormatError::Invalid(why)) if why == "unknown engine 5")
        );
    }

    #[test]
    fn a_new_pencil_stroke_is_written_with_engine_4_and_read_back() {
        use crate::law::{BrushParams, Mode};
        let mut d = sample_drawing();
        let base = d.layers[0].strokes[0].clone();
        let new = |brush: BrushKind| {
            let mut s = base.clone();
            s.brush = brush;
            s.dynamics = Some(Dynamics::default_for(brush));
            s.quantize();
            s
        };
        // An old engine-3 pencil stroke beside the new ones.
        let mut old = new(BrushKind::Pencil);
        old.dynamics = Some(Dynamics {
            engine: Engine::V3,
            ..Dynamics::default_for(BrushKind::Pencil)
        });
        d.layers[0].strokes.extend([
            new(BrushKind::Pencil),
            new(BrushKind::Ink),
            new(BrushKind::Marker),
            new(BrushKind::Airbrush),
            new(BrushKind::Eraser),
            old,
        ]);
        let nb = Notebook::from_drawing(d);
        let json = to_json(&nb);
        let lines: Vec<&str> = json.lines().filter(|l| l.contains("\"brush\"")).collect();
        // The new pencil stroke: `"engine": 4` where engine 3 stood (its drives are the
        // pencil's classic ones, so no `dynamics` key); the other brushes still write 3.
        assert!(
            lines[1].trim_start().starts_with("{\"brush\": \"pencil\"")
                && lines[1].contains("\"opacity\": 1, \"engine\": 4, \"points\""),
            "{}",
            lines[1]
        );
        for line in &lines[2..6] {
            assert!(line.contains("\"engine\": 3"), "{line}");
        }
        assert!(lines[6].contains("\"brush\": \"pencil\"") && lines[6].contains("\"engine\": 3"));
        assert_eq!(json.matches("\"engine\": 4").count(), 1);
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), json, "byte-stable");
        let strokes = &back.pages[0].drawing.layers[0].strokes;
        assert_eq!(strokes[1].dynamics().engine, Engine::V4);
        assert_eq!(BrushParams::of(&strokes[1]).mode(), Mode::Graphite);
        assert_eq!(strokes[6].dynamics().engine, Engine::V3);
        assert_eq!(BrushParams::of(&strokes[6]).mode(), Mode::Shaded);
        // A drawing without new pencil strokes is written as before: no engine 4 in it.
        let mut without = nb.clone();
        without.pages[0].drawing.layers[0].strokes.remove(1);
        assert!(!to_json(&without).contains("\"engine\": 4"));
        // Engine 4 on another brush (never written by this build) has engine 3's laws, and
        // is written back as it was read.
        let ink4 = json.replacen(
            "\"brush\": \"ink\", \"color\": \"#1d1d1f\", \"size\": 8, \"opacity\": 1, \"engine\": 3",
            "\"brush\": \"ink\", \"color\": \"#1d1d1f\", \"size\": 8, \"opacity\": 1, \"engine\": 4",
            1,
        );
        assert_ne!(ink4, json);
        let read = from_json(ink4.as_bytes()).unwrap();
        let (three, four) = (
            &back.pages[0].drawing.layers[0].strokes[2],
            &read.pages[0].drawing.layers[0].strokes[2],
        );
        assert_eq!(four.dynamics().engine, Engine::V4);
        let (a, b) = (BrushParams::of(three), BrushParams::of(four));
        assert_eq!(
            (a.mode(), a.radius(0.4), a.tone(0.4)),
            (b.mode(), b.radius(0.4), b.tone(0.4))
        );
        assert_eq!(to_json(&read), ink4);
    }

    #[test]
    fn the_taper_is_written_in_the_dynamics_and_read_back() {
        let mut d = sample_drawing();
        let base = d.layers[0].strokes[0].clone();
        for (brush, dynamics) in [
            (
                BrushKind::Ink,
                Dynamics {
                    taper: true,
                    ..Dynamics::default_for(BrushKind::Ink)
                },
            ),
            (
                BrushKind::Pencil,
                Dynamics {
                    tilt: true,
                    taper: true,
                    ..Dynamics::default_for(BrushKind::Pencil)
                },
            ),
        ] {
            let mut s = base.clone();
            s.brush = brush;
            s.dynamics = Some(dynamics);
            s.quantize();
            assert_eq!(s.dynamics, Some(dynamics), "kept by quantize");
            d.layers[0].strokes.push(s);
        }
        let nb = Notebook::from_drawing(d);
        let json = to_json(&nb);
        assert!(json.contains("\"dynamics\": \"size+taper\", \"engine\": 3, \"points\""));
        // The pencil's current engine is 4.
        assert!(json.contains("\"dynamics\": \"both+tilt+taper\", \"engine\": 4, \"points\""));
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), json, "byte-stable");
        // Only that order is read.
        let swapped = json.replacen("both+tilt+taper", "both+taper+tilt", 1);
        assert!(from_json(swapped.as_bytes()).is_err());
        // An engine-2 stroke with the taper (never written by this build) is read with it.
        let two = json.replacen(
            "\"size+taper\", \"engine\": 3",
            "\"size+taper\", \"engine\": 2",
            1,
        );
        let back = from_json(two.as_bytes()).unwrap();
        let s = &back.pages[0].drawing.layers[0].strokes[1];
        assert!(s.dynamics().taper && s.dynamics().engine == Engine::V2);
    }

    /// A drawing with one tapered stroke per entry of `lengths` (in brush sizes; the ink pen,
    /// then the pencil with tilt shading, alternately).
    fn tapered_drawing(lengths: &[f32]) -> Notebook {
        let mut d = sample_drawing();
        let base = d.layers[0].strokes[0].clone();
        for (i, sizes) in lengths.iter().enumerate() {
            let brush = if i % 2 == 0 {
                BrushKind::Ink
            } else {
                BrushKind::Pencil
            };
            let mut s = base.clone();
            s.brush = brush;
            s.dynamics = Some(Dynamics {
                tilt: brush == BrushKind::Pencil,
                taper: true,
                taper_length: TaperLength::from_sizes(*sizes).unwrap(),
                ..Dynamics::default_for(brush)
            });
            s.quantize();
            d.layers[0].strokes.push(s);
        }
        Notebook::from_drawing(d)
    }

    #[test]
    fn a_taper_length_is_written_only_when_it_is_not_the_default_and_read_back() {
        let nb = tapered_drawing(&[2.5, 4.5, 1.0, 8.0, 3.0]);
        let json = to_json(&nb);
        // Strokes at the default length have their lines exactly as before the key existed.
        assert!(json.contains("\"dynamics\": \"size+taper\", \"engine\": 3, \"points\""));
        // The others carry it after `engine`, in brush sizes.
        // (The pencil's current engine is 4, the ink pen's 3.)
        assert!(json.contains(
            "\"dynamics\": \"both+tilt+taper\", \"engine\": 4, \"taper_length\": 4.5, \"points\""
        ));
        assert!(json.contains("\"engine\": 3, \"taper_length\": 1, \"points\""));
        assert!(json.contains("\"engine\": 4, \"taper_length\": 8, \"points\""));
        assert!(json.contains("\"engine\": 3, \"taper_length\": 3, \"points\""));
        assert_eq!(json.matches("\"taper_length\"").count(), 4);
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, nb);
        assert_eq!(to_json(&back), json, "byte-stable");
        let strokes = &back.pages[0].drawing.layers[0].strokes;
        let lengths: Vec<f32> = strokes[1..]
            .iter()
            .map(|s| s.dynamics().taper_length.sizes())
            .collect();
        assert_eq!(lengths, [2.5, 4.5, 1.0, 8.0, 3.0]);
        // The stroke line (what the history matches strokes by) carries it too.
        assert!(stroke_line(&strokes[2]).contains("\"taper_length\": 4.5"));
        assert!(!stroke_line(&strokes[1]).contains("taper_length"));
    }

    #[test]
    fn a_file_without_taper_lengths_reads_as_2_5_and_saves_byte_identical() {
        // Tapered strokes as the build before the key wrote them, with and without tilt.
        let old = tapered_drawing(&[2.5, 2.5]);
        let json = to_json(&old);
        assert!(!json.contains("taper_length"));
        let back = from_json(json.as_bytes()).unwrap();
        for s in &back.pages[0].drawing.layers[0].strokes[1..] {
            assert!(s.dynamics().taper);
            assert_eq!(s.dynamics().taper_length, TaperLength::DEFAULT);
        }
        assert_eq!(to_json(&back), json);
        // Written explicitly at the default, the key reads the same and is not written back.
        // (The ink pen's stroke has engine 3, the pencil's engine 4.)
        let explicit = json
            .replace(
                "\"engine\": 3, \"points\"",
                "\"engine\": 3, \"taper_length\": 2.5, \"points\"",
            )
            .replace(
                "\"engine\": 4, \"points\"",
                "\"engine\": 4, \"taper_length\": 2.5, \"points\"",
            );
        assert_eq!(explicit.matches("\"taper_length\": 2.5").count(), 2);
        assert_ne!(explicit, json);
        assert_eq!(from_json(explicit.as_bytes()).unwrap(), back);
        // An engine-2 stroke with a taper (never written by this build) reads the key too.
        let two = tapered_drawing(&[6.0]);
        let json = to_json(&two).replace("\"engine\": 3", "\"engine\": 2");
        let s = &from_json(json.as_bytes()).unwrap().pages[0].drawing.layers[0].strokes[1];
        assert_eq!(s.dynamics().engine, Engine::V2);
        assert_eq!(s.dynamics().taper_length.sizes(), 6.0);
    }

    #[test]
    fn a_taper_length_off_the_grid_refuses_the_file_and_one_without_a_taper_is_dropped() {
        let json = to_json(&tapered_drawing(&[4.5]));
        for (bad, text) in [
            (7.25, "7.25"),
            (9.0, "9"),
            (0.5, "0.5"),
            (2.51, "2.51"),
            (0.0, "0"),
        ] {
            let file = json.replace(
                "\"taper_length\": 4.5",
                &format!("\"taper_length\": {text}"),
            );
            assert!(
                matches!(from_json(file.as_bytes()), Err(FormatError::Invalid(why)) if why == format!("unknown taper length {bad}")),
                "{text}"
            );
        }
        let not_a_number = json.replace("\"taper_length\": 4.5", "\"taper_length\": \"long\"");
        assert!(matches!(
            from_json(not_a_number.as_bytes()),
            Err(FormatError::Invalid(_))
        ));
        // On a stroke whose ends are not tapered the length means nothing: read, not kept.
        let untapered = json.replace("\"dynamics\": \"size+taper\"", "\"dynamics\": \"size\"");
        assert_ne!(untapered, json);
        let back = from_json(untapered.as_bytes()).unwrap();
        let s = &back.pages[0].drawing.layers[0].strokes[1];
        assert!(!s.dynamics().taper);
        assert_eq!(s.dynamics().taper_length, TaperLength::DEFAULT);
        assert!(!to_json(&back).contains("taper_length"));
        // What a build that predates the key does: it ignores it. Without the key the same
        // stroke has its points and its taper and the default length, as that build draws it.
        let without = json.replace(", \"taper_length\": 4.5", "");
        let (kept, before) = (
            from_json(without.as_bytes()).unwrap(),
            from_json(json.as_bytes()).unwrap(),
        );
        let (a, b) = (
            &kept.pages[0].drawing.layers[0].strokes[1],
            &before.pages[0].drawing.layers[0].strokes[1],
        );
        assert_eq!(a.points, b.points);
        assert!(a.dynamics().taper && a.dynamics().taper_length == TaperLength::DEFAULT);
        // A key this build does not know is ignored, as before.
        assert!(
            from_json(
                json.replace("\"engine\": 3", "\"engine\": 3, \"later\": 1")
                    .as_bytes()
            )
            .is_ok()
        );
    }

    #[test]
    fn an_engine_2_file_with_baked_tapers_reads_and_writes_byte_identical() {
        // An ink stroke as engine 2 saved it: the taper baked into the stored pressures.
        let old = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 200, "height": 80, "background": "#ffffff", "layers": [{"name": "Layer 1", "visible": true, "opacity": 1, "strokes": [{"brush": "ink", "color": "#1d1d1f", "size": 6, "opacity": 1, "engine": 2, "points": [[10, 40, 0.35], [14, 40, 0.71], [20, 40, 1], [60, 40, 1], [66, 40, 0.71], [70, 40, 0.35]]}]}]}"##;
        let nb = from_json(old.as_bytes()).unwrap();
        let s = &nb.pages[0].drawing.layers[0].strokes[0];
        assert_eq!(s.dynamics().engine, Engine::V2);
        assert!(!s.dynamics().taper, "its taper is in its pressures");
        let again = to_json(&nb);
        assert_eq!(from_json(again.as_bytes()).unwrap(), nb);
        assert_eq!(to_json(&from_json(again.as_bytes()).unwrap()), again);
        assert!(again.contains(
            "\"opacity\": 1, \"engine\": 2, \"points\": [[10, 40, 0.35], [14, 40, 0.71]"
        ));
    }

    #[test]
    fn files_without_dynamics_read_as_before() {
        // A version 1 file from before dynamics: every stroke has its brush's classic response.
        let old = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 100, "height": 80, "background": "#ffffff", "layers": [{"name": "Layer 1", "visible": true, "opacity": 1, "strokes": [{"brush": "pencil", "color": "#000000", "size": 4, "opacity": 1, "points": [[1, 2, 0.5, 0.3, -0.2]]}]}]}"##;
        let nb = from_json(old.as_bytes()).unwrap();
        let s = &nb.pages[0].drawing.layers[0].strokes[0];
        assert_eq!(s.dynamics, None);
        assert_eq!(s.dynamics(), Dynamics::classic(BrushKind::Pencil));
        assert!(
            !s.dynamics().tilt,
            "old strokes keep their look: no tilt shading"
        );
        assert!(!to_json(&nb).contains("dynamics"));
    }
}
