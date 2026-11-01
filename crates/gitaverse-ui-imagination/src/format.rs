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

use std::fmt::Write as _;

use serde::Deserialize;

use crate::model::{
    BrushKind, COORD_DECIMALS, Drawing, Layer, MAX_SIDE, Rgb8, Stroke, StrokePoint, UNIT_DECIMALS,
    quantize,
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

fn write_stroke(out: &mut String, s: &Stroke) {
    out.push_str("{\"brush\": ");
    out.push_str(&json_string(s.brush.as_str()));
    out.push_str(", \"color\": ");
    out.push_str(&json_string(&s.color.to_hex()));
    out.push_str(", \"size\": ");
    out.push_str(&format_number(s.size, COORD_DECIMALS));
    out.push_str(", \"opacity\": ");
    out.push_str(&format_number(s.opacity, UNIT_DECIMALS));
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

#[derive(Deserialize)]
struct StrokeV1 {
    brush: String,
    color: String,
    size: f32,
    opacity: f32,
    points: Vec<Vec<f32>>,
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
            let brush = BrushKind::from_name(&s.brush)
                .ok_or_else(|| FormatError::Invalid(format!("unknown brush {}", s.brush)))?;
            let color = Rgb8::from_hex(&s.color)
                .ok_or_else(|| FormatError::Invalid(format!("bad colour {}", s.color)))?;
            let mut points = Vec::with_capacity(s.points.len());
            for p in &s.points {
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
            let mut stroke = Stroke {
                brush,
                color,
                size: s.size,
                opacity: s.opacity,
                points,
            };
            stroke.quantize();
            strokes.push(stroke);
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

    #[test]
    fn idea_json_is_valid() {
        let v: serde_json::Value = serde_json::from_str(&idea_json()).unwrap();
        assert_eq!(v["format"], IDEA_FORMAT_NAME);
    }
}
