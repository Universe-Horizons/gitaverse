//! `drawing.json`: the deterministic, diff-friendly text form of a [`Drawing`].
//!
//! The writer is hand-made rather than `serde_json::to_string_pretty`, so the layout is fixed:
//! keys in a stable order, two-space indentation, numbers rounded and printed without trailing
//! zeros, and one stroke per line, so adding a stroke is a one-line diff. The same drawing
//! always produces the same bytes. The reader uses serde and accepts any JSON layout.
//!
//! ```json
//! {
//!   "format": "gitaverse-imagination-drawing",
//!   "version": 1,
//!   "width": 2560,
//!   "height": 1600,
//!   "background": "#ffffff",
//!   "layers": [
//!     {
//!       "name": "Layer 1",
//!       "visible": true,
//!       "opacity": 1,
//!       "strokes": [
//!         {"brush": "ink", "color": "#1d1d1f", "size": 8, "opacity": 1, "points": [[10.5, 20, 0.42], [11, 21.25, 0.5, -0.12, 0.3]]}
//!       ]
//!     }
//!   ]
//! }
//! ```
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

use std::fmt::Write as _;

use serde::Deserialize;

use crate::model::{
    BrushKind, COORD_DECIMALS, Drawing, Dynamics, FillRegion, Layer, MAX_SIDE, MIN_BRUSH_SIZE,
    Rgb8, Stroke, StrokePoint, UNIT_DECIMALS, quantize,
};

/// The `format` value of a drawing file.
pub const FORMAT_NAME: &str = "gitaverse-imagination-drawing";
/// The `format` value of an idea folder's `idea.json`.
pub const IDEA_FORMAT_NAME: &str = "gitaverse-imagination-idea";
/// The newest format version this build reads and writes.
pub const FORMAT_VERSION: u32 = 1;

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
        out.push_str(", \"dynamics\": ");
        out.push_str(&json_string(&d.to_name()));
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

/// The bytes of `drawing.json` for `drawing` (UTF-8, `\n` line ends, final newline).
pub fn to_json(drawing: &Drawing) -> String {
    let mut out = String::with_capacity(
        256 + drawing.stroke_count() * 96
            + drawing
                .layers
                .iter()
                .flat_map(|l| &l.strokes)
                .map(|s| s.points.len() * 24)
                .sum::<usize>(),
    );
    out.push_str("{\n");
    let _ = writeln!(out, "  \"format\": {},", json_string(FORMAT_NAME));
    let _ = writeln!(out, "  \"version\": {FORMAT_VERSION},");
    let _ = writeln!(out, "  \"width\": {},", drawing.width);
    let _ = writeln!(out, "  \"height\": {},", drawing.height);
    let _ = writeln!(
        out,
        "  \"background\": {},",
        json_string(&drawing.background.to_hex())
    );
    out.push_str("  \"layers\": [");
    for (li, layer) in drawing.layers.iter().enumerate() {
        out.push_str(if li == 0 { "\n" } else { ",\n" });
        out.push_str("    {\n");
        let _ = writeln!(out, "      \"name\": {},", json_string(&layer.name));
        let _ = writeln!(out, "      \"visible\": {},", layer.visible);
        let _ = writeln!(
            out,
            "      \"opacity\": {},",
            format_number(layer.opacity, UNIT_DECIMALS)
        );
        if layer.strokes.is_empty() {
            out.push_str("      \"strokes\": []\n");
        } else {
            out.push_str("      \"strokes\": [\n");
            for (si, stroke) in layer.strokes.iter().enumerate() {
                out.push_str("        ");
                write_stroke(&mut out, stroke);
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
    if drawing.layers.is_empty() {
        out.push_str("]\n");
    } else {
        out.push_str("\n  ]\n");
    }
    out.push_str("}\n");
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
    let dynamics = match s.dynamics.as_deref() {
        None => None,
        Some(name) => Some(
            Dynamics::from_name(name)
                .ok_or_else(|| FormatError::Invalid(format!("unknown dynamics {name}")))?,
        ),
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

/// Parses `drawing.json`. Values are quantized to the stored precision and clamped to their
/// ranges.
///
/// # Errors
///
/// See [`check_version`]; [`FormatError::Invalid`] for a canvas size out of range, an unknown
/// brush, a bad colour or a point that is not 3 or 5 numbers.
pub fn from_json(bytes: &[u8]) -> Result<Drawing, FormatError> {
    check_version(bytes)?;
    let file: FileV1 =
        serde_json::from_slice(bytes).map_err(|e| FormatError::Invalid(e.to_string()))?;
    if !(1..=MAX_SIDE).contains(&file.width) || !(1..=MAX_SIDE).contains(&file.height) {
        return Err(FormatError::Invalid(format!(
            "canvas {}×{} is outside 1..={MAX_SIDE}",
            file.width, file.height
        )));
    }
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
            opacity: quantize(l.opacity.clamp(0.0, 1.0), UNIT_DECIMALS),
            strokes,
        });
    }
    Ok(Drawing {
        width: file.width,
        height: file.height,
        background,
        layers,
    })
}

/// The bytes of an idea folder's `idea.json` (it keeps the folder in git when it is empty).
pub fn idea_json() -> String {
    format!(
        "{{\n  \"format\": {},\n  \"version\": {FORMAT_VERSION}\n}}\n",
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

    fn sample() -> Drawing {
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

    #[test]
    fn numbers_have_no_trailing_zeros() {
        assert_eq!(format_number(1.0, 2), "1");
        assert_eq!(format_number(1.5, 2), "1.5");
        assert_eq!(format_number(1.256, 2), "1.26");
        assert_eq!(format_number(-0.25, 3), "-0.25");
        assert_eq!(format_number(-0.0001, 3), "0");
        assert_eq!(format_number(100.0, 2), "100");
    }

    #[test]
    fn layout_is_one_stroke_per_line() {
        let json = to_json(&sample());
        let expected = r##"{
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
        assert_eq!(json, expected);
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
        let d = from_json(json.as_bytes()).unwrap();
        assert_eq!(
            d.layers[0].strokes[0].points[0],
            StrokePoint::new(10.5, 20.0, 0.42)
        );
    }

    #[test]
    fn newer_versions_are_refused() {
        let json = to_json(&sample()).replace("\"version\": 1", "\"version\": 2");
        assert_eq!(
            from_json(json.as_bytes()),
            Err(FormatError::UnsupportedVersion(2))
        );
        assert_eq!(
            check_version(json.as_bytes()),
            Err(FormatError::UnsupportedVersion(2))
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
        let bad_point = to_json(&sample()).replace("[10.5, 20, 0.42]", "[10.5, 20]");
        assert!(matches!(
            from_json(bad_point.as_bytes()),
            Err(FormatError::Invalid(_))
        ));
        let bad_brush = to_json(&sample()).replace("\"ink\"", "\"crayon\"");
        assert!(matches!(
            from_json(bad_brush.as_bytes()),
            Err(FormatError::Invalid(_))
        ));
        let huge = to_json(&sample()).replace("\"width\": 640", "\"width\": 100000");
        assert!(matches!(
            from_json(huge.as_bytes()),
            Err(FormatError::Invalid(_))
        ));
    }

    #[test]
    fn unknown_fields_of_the_same_version_are_ignored() {
        let json = to_json(&sample()).replace(
            "\"width\": 640,",
            "\"width\": 640,\n  \"comment\": \"hand edited\",",
        );
        assert_eq!(from_json(json.as_bytes()).unwrap(), sample());
    }

    fn with_fill() -> Drawing {
        let mut d = sample();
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
        d
    }

    #[test]
    fn fills_are_one_line_and_round_trip() {
        let d = with_fill();
        let json = to_json(&d);
        assert!(json.contains(
            "        {\"fill\": \"#e8b04a\", \"opacity\": 1, \"seed\": [97, 300], \"tolerance\": 0.2, \"sample\": \"layer\", \"region\": [96, 300, 4, 2], \"runs\": [0, 2, 3, 3]}\n"
        ));
        assert!(json.contains("\"version\": 1,"), "fills keep version 1");
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, d);
        assert_eq!(to_json(&back), json);
        assert_eq!(
            stroke_line(&d.layers[0].strokes[1]),
            json.lines().nth(13).unwrap().trim().trim_end_matches(',')
        );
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
            let bad = json.replace(from, to);
            assert!(
                matches!(from_json(bad.as_bytes()), Err(FormatError::Invalid(_))),
                "{to}"
            );
        }
        let no_runs = json.replace(", \"runs\": [0, 2, 3, 3]", "");
        assert!(from_json(no_runs.as_bytes()).is_err());
    }

    #[test]
    fn idea_json_is_valid() {
        let v: serde_json::Value = serde_json::from_str(&idea_json()).unwrap();
        assert_eq!(v["format"], IDEA_FORMAT_NAME);
    }

    #[test]
    fn dynamics_are_written_only_when_not_classic_and_read_back() {
        let mut d = sample();
        let mut pencil = d.layers[0].strokes[0].clone();
        pencil.brush = BrushKind::Pencil;
        pencil.dynamics = Some(Dynamics::default_for(BrushKind::Pencil));
        pencil.quantize();
        d.layers[0].strokes.push(pencil);
        let mut classic = d.layers[0].strokes[0].clone();
        classic.dynamics = Some(Dynamics::classic(BrushKind::Ink));
        classic.quantize();
        assert_eq!(classic.dynamics, None, "the classic response is not stored");
        let json = to_json(&d);
        assert!(json.contains("\"opacity\": 1, \"dynamics\": \"both+tilt\", \"points\""));
        assert_eq!(json.matches("\"dynamics\"").count(), 1);
        let back = from_json(json.as_bytes()).unwrap();
        assert_eq!(back, d);
        assert_eq!(to_json(&back), json);
        // Every value parses; an unknown one is refused rather than misread.
        for name in ["size", "opacity", "both", "size+tilt", "opacity+tilt"] {
            let line = json.replace("both+tilt", name);
            let read = from_json(line.as_bytes()).unwrap();
            let s = &read.layers[0].strokes[1];
            assert_eq!(s.dynamics().to_name(), name);
        }
        assert!(from_json(json.replace("both+tilt", "loud").as_bytes()).is_err());
    }

    #[test]
    fn files_without_dynamics_read_as_before() {
        // A version 1 file from before dynamics: every stroke has its brush's classic response.
        let old = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 100, "height": 80, "background": "#ffffff", "layers": [{"name": "Layer 1", "visible": true, "opacity": 1, "strokes": [{"brush": "pencil", "color": "#000000", "size": 4, "opacity": 1, "points": [[1, 2, 0.5, 0.3, -0.2]]}]}]}"##;
        let d = from_json(old.as_bytes()).unwrap();
        let s = &d.layers[0].strokes[0];
        assert_eq!(s.dynamics, None);
        assert_eq!(s.dynamics(), Dynamics::classic(BrushKind::Pencil));
        assert!(
            !s.dynamics().tilt,
            "old strokes keep their look: no tilt shading"
        );
        assert!(!to_json(&d).contains("dynamics"));
    }
}
