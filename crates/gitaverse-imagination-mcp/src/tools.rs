//! The MCP tools: their JSON Schemas and descriptions (written for a language model), the
//! validation of their arguments, and what each one does to the [`Session`].

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "JSON numbers are f64; the editor works in f32 and small integers"
)]

use std::path::PathBuf;

use gitaverse_ui_imagination::editor::{BrushSettings, FillSettings};
use gitaverse_ui_imagination::feel::PressureCurve;
use gitaverse_ui_imagination::model::{
    BrushKind, CanvasSize, MAX_BRUSH_SIZE, MIN_BRUSH_SIZE, PressureDrives, Rgb8, TaperLength,
};
use serde_json::{Map, Value, json};

use crate::pen::{self, DEFAULT_SPEED, MAX_SAMPLES, MAX_SPEED, MIN_SPEED, PenPoint, TimedSample};
use crate::png::{MAX_MAX_SIDE, MAX_RETURNED_SIDE, MIN_MAX_SIDE};
use crate::session::{BrushOptions, CurveOptions, DEFAULT_CANVAS, LayerChange, Session};
use crate::svg;

/// The pressure `stroke` and `stroke_path` use when a point or the call gives none.
pub const DEFAULT_PRESSURE: f32 = 0.6;
/// The most strokes one `strokes` call may draw.
pub const MAX_STROKES_PER_CALL: usize = 500;
/// Below this many samples per second a timed stroke gets a warning (it will look angular).
const SPARSE_RATE_HZ: f64 = 30.0;
/// The largest `minimum` `set_pressure_curve` takes: the editor's `feel::MAX_MIN_PRESSURE`, as
/// the decimal a client sends (the `f32` constant widened to `f64` is a little under 0.9).
const MAX_CURVE_MINIMUM: f64 = 0.9;
/// The lowest `top` `set_pressure_curve` takes: the editor's `feel::MIN_TOP_PRESSURE`, as the
/// decimal a client sends.
const MIN_CURVE_TOP: f64 = 0.3;

/// A tool's result: MCP content items, and whether it failed.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    /// `text` and `image` content items.
    pub content: Vec<Value>,
    /// The tool failed (bad arguments or a refused action); the text says why.
    pub is_error: bool,
}

impl ToolResult {
    fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": text.into()})],
            is_error: false,
        }
    }

    fn json(value: &Value) -> Self {
        Self::text(serde_json::to_string_pretty(value).unwrap_or_default())
    }

    fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": message.into()})],
            is_error: true,
        }
    }

    /// The result as the `tools/call` response's `result`.
    pub fn to_value(&self) -> Value {
        json!({"content": self.content, "isError": self.is_error})
    }
}

// ------------------------------------------------------------------ schemas

const COORDS: &str = "Coordinates are canvas pixels: x grows to the right from the left edge, \
y grows downwards from the top edge, (0, 0) is the top-left corner of the canvas (default \
1600 x 1200).";

fn brush_properties() -> Value {
    json!({
        "brush": {
            "type": "string",
            "enum": ["pencil", "ink", "marker", "airbrush", "eraser"],
            "description": "pencil: thin graphite line with grain (default 3 px, pressure changes size and darkness; going back over a line without lifting darkens it as separate strokes would). ink: smooth ink pen with tapered ends (default 6 px, pressure changes width). marker: broad, slightly transparent felt marker (default 24 px, opacity 0.8, pressure changes width). airbrush: soft spray (default 80 px, opacity 0.6, pressure changes size and density). eraser: removes paint on the active layer (default 30 px)."
        },
        "size": {
            "type": "number", "minimum": MIN_BRUSH_SIZE, "maximum": MAX_BRUSH_SIZE,
            "description": "Brush diameter at full pressure, canvas pixels. Lighter pressure draws thinner when pressure drives size."
        },
        "colour": {
            "type": "string", "pattern": "^#[0-9a-fA-F]{6}$",
            "description": "Colour as #rrggbb (also accepted as `color`). Shared by every brush; the default is near-black #1d1d1f."
        },
        "opacity": {
            "type": "number", "minimum": 0.01, "maximum": 1,
            "description": "Brush opacity, 0.01 to 1."
        },
        "pressure_drives": {
            "type": "string", "enum": ["size", "opacity", "both"],
            "description": "What pen pressure changes: the width, the opacity, or both."
        },
        "smoothing": {
            "type": "number", "minimum": 0, "maximum": 1,
            "description": "Stabilizer strength, 0 (raw pen: every sample is stored as given) to 1. The app default is 0.2. A jitter filter follows the pen within 0.75 px of it; it works on time and speed, so the timing of the points matters a little. Above 0.2 the stroke also trails the pen on a pulled string (up to 16 px at 1), which rounds corners and makes small shapes smaller. Then the stabilizer averages the stroke along its length just behind the pen: slow, shaky lines lose their tremor and the line width stops shivering, while sharp corners, loops and both ends stay where the pen put them. The averaging grows up to 0.2 (12 px of line each way, a point moved by at most 1.2 px) and stays so above it. Above 0 a tip that first runs backwards is cut as the pen's skid on landing or lifting: within 6 px of the tip (on screen) and 50 ms of the touch-down or lift, while the pressure is still rising (or already falling). A tip that turns back on purpose is cut too when it is as short and quick: it stays when the turn is reached more than 50 ms after the touch-down (t_ms) or the tip is 12 px long or more (6 to 12 px may stay, depending on the angle). With one pressure all along, the pressure test always passes."
        },
        "classic_smoothing": {
            "type": "boolean",
            "description": "Classic smoothing (off by default): the stabilizer as it was before the averaging one, with no steadying behind the pen and no tip cut. The jitter filter and, above a smoothing of 0.2, the pulled string are the same; positions and pressures are stored as they give them. With it the stored strokes are exactly what earlier versions stored."
        },
        "taper": {
            "type": "boolean",
            "description": "Thin the start and the end of each stroke to a point (on by default for ink only). The taper is drawn from the stroke's length when the stroke is shown, over `taper_length` brush sizes at each end (2.5 by default; at most 30 % of the stroke each); it is not stored in the pressures. A stroke keeps the length it was drawn with."
        },
        "taper_length": {
            "type": "number", "minimum": 1, "maximum": 8,
            "description": "How long the tapered ends are, in brush sizes: 1 to 8 in steps of 0.5 (another number is rounded to the nearest step), 2.5 by default. It applies when `taper` is on. A short stroke still keeps its body: each end takes at most 30 % of the stroke. Each brush remembers its own; a stroke keeps the length it was drawn with, so changing it does not change strokes already drawn. Reported by canvas_info."
        },
        "tilt_shading": {
            "type": "boolean",
            "description": "Let pen tilt shade the stroke, like the side of a pencil (off by default; needs tilt_x and tilt_y on the points)."
        }
    })
}

fn point_schema() -> Value {
    json!({
        "anyOf": [
            {
                "type": "array", "minItems": 2, "maxItems": 6,
                "items": {"type": ["number", "null"]},
                "description": "[x, y, pressure, t_ms, tilt_x, tilt_y]; only x and y are required. Use null for t_ms to skip it and still give tilt."
            },
            {
                "type": "object",
                "properties": {
                    "x": {"type": "number"}, "y": {"type": "number"},
                    "pressure": {"type": "number", "minimum": 0, "maximum": 1},
                    "t_ms": {"type": "number"},
                    "tilt_x": {"type": "number", "minimum": -1, "maximum": 1},
                    "tilt_y": {"type": "number", "minimum": -1, "maximum": 1}
                },
                "required": ["x", "y"]
            }
        ]
    })
}

fn stroke_properties() -> Value {
    json!({
        "points": {
            "type": "array", "minItems": 1, "maxItems": MAX_SAMPLES,
            "items": point_schema(),
            "description": "The pen's path from touch-down to lift. Each point is [x, y, pressure, t_ms?, tilt_x?, tilt_y?]. Pressure is 0 to 1 (a light touch is 0.1 to 0.3, normal writing 0.4 to 0.7, pressing hard 0.8 to 1; default 0.6). Without t_ms the server walks the path like a hand at about 200 samples per second (slower in tight turns, easing in and out), so a few points are enough for straight lines and 1 point every 5 to 20 px is enough for curves (straight segments join the points: give more points where it bends). With t_ms (milliseconds from the first point, non-decreasing, on every point or none) the points are fed exactly as given: give at least 60 samples per second, real pens give 100 to 300. Tilt is -1 to 1 per axis (only used with the brush's tilt_shading). One point is a dot."
        },
        "brush": {
            "type": "object", "properties": brush_properties(),
            "description": "Brush settings for this stroke only (same fields as set_brush, including colour, so there is no need to call set_brush for each colour change); the brush and colour set before are used again afterwards."
        },
        "speed_px_per_s": {
            "type": "number", "minimum": MIN_SPEED, "maximum": MAX_SPEED,
            "description": "Cruising pen speed for points without t_ms, canvas pixels per second (default 600; 300 is careful drawing, 1200 a quick flick). At the default smoothing the speed changes little; the pen lands on every point you give, but above about 1000 the corners between them round off a little."
        }
    })
}

fn stroke_path_properties() -> Value {
    json!({
        "svg_path": {
            "type": "string",
            "description": "SVG path data in canvas pixels, for example \"M 100 100 C 150 40 250 40 300 100 Q 350 160 400 100 A 50 50 0 0 1 500 100 L 600 100 Z\". Commands: M L H V C S Q T A Z, upper case absolute and lower case relative. Each M starts a new stroke (the pen lifts between subpaths)."
        },
        "pressure": {
            "description": "Pressure along each subpath (t is 0 at its start, 1 at its end): one number for constant pressure, [start, end] for a ramp, or [[t, p], ...] for a profile, for example [[0, 0.2], [0.2, 0.7], [0.8, 0.7], [1, 0.1]] for a stroke that swells and lifts. Default 0.6. The same profile applies to every subpath: for lettering with heavy downstrokes and light upstrokes, give each stroke its own item in `strokes` with its own pressure.",
            "anyOf": [
                {"type": "number", "minimum": 0, "maximum": 1},
                {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
                {"type": "array", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}, "minItems": 1}
            ]
        },
        "brush": {
            "type": "object", "properties": brush_properties(),
            "description": "Brush settings for these strokes only (same fields as set_brush, including colour)."
        },
        "speed_px_per_s": {
            "type": "number", "minimum": MIN_SPEED, "maximum": MAX_SPEED,
            "description": "Cruising pen speed, canvas pixels per second (default 600). The pen slows down in tight curves and corners on its own and lands on every corner of the path."
        }
    })
}

/// The `tools/list` entries.
pub fn list() -> Vec<Value> {
    let empty = json!({"type": "object", "properties": {}, "additionalProperties": false});
    vec![
        json!({
            "name": "new_canvas",
            "title": "New canvas",
            "description": format!("Starts a new drawing (one page, one layer named \"Layer 1\") and discards the current one unless it was saved. {COORDS} Brush settings carry over. Drawing tools create a default 1600 x 1200 white canvas on their own if none exists."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": {"type": "integer", "minimum": 16, "maximum": 8192, "description": "Canvas width in pixels (default 1600)."},
                    "height": {"type": "integer", "minimum": 16, "maximum": 8192, "description": "Canvas height in pixels (default 1200)."},
                    "background": {"type": "string", "pattern": "^#[0-9a-fA-F]{6}$", "description": "Paper colour as #rrggbb (default #ffffff)."},
                    "name": {"type": "string", "description": "The drawing's name, used by save (default \"Sketch\")."}
                }
            }
        }),
        json!({
            "name": "set_brush",
            "title": "Set brush",
            "description": "Chooses the brush and changes its settings for the strokes that follow. Fields you leave out keep their current value; every brush starts from the app's defaults (pencil 3 px, ink 6 px with taper, marker 24 px at 0.8, airbrush 80 px at 0.6, eraser 30 px). Each brush remembers its own size, opacity, smoothing, stabilizer, taper and pressure setting; the colour is shared. Pass reset: true to go back to the brush's defaults first.",
            "inputSchema": {
                "type": "object",
                "properties": merge(brush_properties(), &json!({
                    "reset": {"type": "boolean", "description": "Restore this brush's app defaults before applying the other fields."}
                }))
            }
        }),
        json!({
            "name": "set_pressure_curve",
            "title": "Set the pen pressure curve",
            "description": "Sets the pen pressure curve for the strokes that follow, as the app's Pen popover does (and its \"Fit to my hand\"): every pen pressure goes through it before the brush turns it into width or opacity, so the pressure a stroke stores is the pressure after the curve. after = minimum + (1 - minimum) * min(pressure / top, 1) ^ gamma, where gamma = 3 ^ (2 * firmness - 1). The default is linear (firmness 0.5, minimum 0, top 1: pressures are stored as given). Fields you leave out keep their current value; the curve lasts for the session, over new_canvas and open; strokes already drawn do not change. canvas_info reports it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "firmness": {"type": "number", "minimum": 0, "maximum": 1, "description": "0 is soft (gamma 1/3: a light touch already draws wide and dark), 0.5 linear, 1 firm (gamma 3: it takes a hard press). For a hand whose usual pressure is m, firmness 0.5 + ln(ln 0.5 / ln(m / top)) / (2 ln 3) draws that pressure at half."},
                    "minimum": {"type": "number", "minimum": 0, "maximum": MAX_CURVE_MINIMUM, "description": "The pressure a touch never goes below after the curve (a minimum width or opacity), 0 to 0.9."},
                    "top": {"type": "number", "minimum": MIN_CURVE_TOP, "maximum": 1, "description": "The pen pressure that counts as full pressure, 0.3 to 1 (1 is the pen's whole range). With 0.6, a hand that never presses past 0.6 still reaches full width."},
                    "reset": {"type": "boolean", "description": "Go back to the linear curve (firmness 0.5, minimum 0, top 1) before applying the other fields."}
                }
            }
        }),
        json!({
            "name": "stroke",
            "title": "Draw a stroke",
            "description": format!("Draws one pen stroke (pen down at the first point, up at the last) through Imagination's real pen pipeline: pressure curve, stabilizer, minimum point distance, tapering and the brush's pressure dynamics, exactly as the same pen input in the app. {COORDS} Returns how many points were stored and the stroke's bounds; call render to look at the result. For smooth curves prefer stroke_path."),
            "inputSchema": {"type": "object", "properties": stroke_properties(), "required": ["points"]}
        }),
        json!({
            "name": "strokes",
            "title": "Draw several strokes",
            "description": format!("Draws several strokes in one call, in order (saves round trips). Each item takes the arguments of stroke ({{points, brush?, speed_px_per_s?}}) or of stroke_path ({{svg_path, pressure?, brush?, speed_px_per_s?}}). Every item is checked before anything is drawn. At most {MAX_STROKES_PER_CALL} items."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "strokes": {
                        "type": "array", "minItems": 1, "maxItems": MAX_STROKES_PER_CALL,
                        "items": {"type": "object", "properties": merge(stroke_properties(), &stroke_path_properties())}
                    }
                },
                "required": ["strokes"]
            }
        }),
        json!({
            "name": "stroke_path",
            "title": "Draw an SVG path",
            "description": format!("Draws an SVG path as pen strokes: the path is sampled like a hand moving a pen along it (about 200 samples per second, slower in tight turns) with the pressure profile you give, then fed through the same pen pipeline as stroke. This is the easiest way to draw smooth shapes, letters and outlines. {COORDS}"),
            "inputSchema": {"type": "object", "properties": stroke_path_properties(), "required": ["svg_path"]}
        }),
        json!({
            "name": "add_layer",
            "title": "Add layer",
            "description": "Adds a layer above the active one and makes it active (new strokes go there). Layers are numbered from 0 at the bottom.",
            "inputSchema": {"type": "object", "properties": {"name": {"type": "string", "description": "Layer name (default \"Layer N\")."}}}
        }),
        json!({
            "name": "select_layer",
            "title": "Select layer",
            "description": "Makes a layer active, so new strokes, fills and clear go to it. Give its index (0 is the bottom layer) or its name.",
            "inputSchema": {"type": "object", "properties": {
                "index": {"type": "integer", "minimum": 0, "description": "Layer index, 0 at the bottom."},
                "name": {"type": "string", "description": "Layer name (the topmost layer of that name)."}
            }}
        }),
        json!({
            "name": "set_layer_opacity",
            "title": "Set layer opacity",
            "description": "Sets a layer's opacity (the whole layer, on top of each stroke's own opacity).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "opacity": {"type": "number", "minimum": 0, "maximum": 1},
                    "index": {"type": "integer", "minimum": 0, "description": "Layer index (default: the active layer)."}
                },
                "required": ["opacity"]
            }
        }),
        json!({
            "name": "set_layer",
            "title": "Change a layer",
            "description": "Renames, hides or shows, sets the opacity of, or moves a layer (the active one by default; pick another with index or layer). Each change is one undoable edit. Hidden layers do not render and cannot be drawn on. The first layer is called \"Layer 1\" until you rename it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": {"type": "integer", "minimum": 0, "description": "The layer to change, 0 at the bottom (default: the active layer)."},
                    "layer": {"type": "string", "description": "The layer to change, by its current name (instead of index)."},
                    "name": {"type": "string", "description": "A new name."},
                    "visible": {"type": "boolean", "description": "Show (true) or hide (false) the layer."},
                    "opacity": {"type": "number", "minimum": 0, "maximum": 1, "description": "The whole layer's opacity."},
                    "move_to": {"type": "integer", "minimum": 0, "description": "Move the layer to this position in the stack (0 is the bottom)."}
                }
            }
        }),
        json!({
            "name": "delete_layer",
            "title": "Delete layer",
            "description": "Deletes a layer and its strokes (one undoable edit). The only layer cannot be deleted; use clear.",
            "inputSchema": {"type": "object", "properties": {
                "index": {"type": "integer", "minimum": 0, "description": "Layer index, 0 at the bottom."},
                "name": {"type": "string", "description": "Layer name (instead of index)."}
            }}
        }),
        json!({
            "name": "fill",
            "title": "Fill an area",
            "description": format!("Fills the closed area around a point with a flat colour on the active layer, like the app's paint bucket. The fill reaches a little under the surrounding lines, so it meets them without a gap. By default it looks at all visible layers to find the area's edges, so you can draw outlines on one layer and fill on another layer below them. A gap in the outline lets the fill leak out: render to check. {COORDS}"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": {"type": "number", "description": "A point inside the area, canvas pixels."},
                    "y": {"type": "number"},
                    "colour": {"type": "string", "pattern": "^#[0-9a-fA-F]{6}$", "description": "The fill colour as #rrggbb, for this fill only (default: the current colour)."},
                    "tolerance": {"type": "number", "minimum": 0, "maximum": 1, "description": "How different a colour may be from the one at the point and still be filled, 0 to 1 (default 0.2)."},
                    "opacity": {"type": "number", "minimum": 0.01, "maximum": 1, "description": "The fill's opacity (default 1)."},
                    "sample_all": {"type": "boolean", "description": "Find the edges on all visible layers (default true) or on the active layer alone (false)."}
                },
                "required": ["x", "y"]
            }
        }),
        json!({
            "name": "undo",
            "title": "Undo",
            "description": "Undoes the last edits (strokes, layer changes, clear), like Ctrl+Z in the app.",
            "inputSchema": {"type": "object", "properties": {"steps": {"type": "integer", "minimum": 1, "maximum": 1000, "description": "How many edits to undo (default 1)."}}}
        }),
        json!({
            "name": "redo",
            "title": "Redo",
            "description": "Redoes edits undone by undo.",
            "inputSchema": {"type": "object", "properties": {"steps": {"type": "integer", "minimum": 1, "maximum": 1000, "description": "How many edits to redo (default 1)."}}}
        }),
        json!({
            "name": "clear",
            "title": "Clear",
            "description": "Clears the drawing back to one empty layer (or only the active layer with layer_only). One undoable edit.",
            "inputSchema": {"type": "object", "properties": {"layer_only": {"type": "boolean", "description": "Clear only the active layer's strokes (default false)."}}}
        }),
        json!({
            "name": "render",
            "title": "Render",
            "description": "Renders the drawing exactly as Imagination's canvas shows it and returns it as a PNG image, so you can look at your work. retina (default true) renders at 2 device pixels per view pixel; with zoom 1 that already uses the app's sharp screen-resolution detail view (it applies whenever zoom x scale is above 1). Use region with a higher zoom to inspect details. The returned image is scaled down to at most max_side (default 1024) px on its long side, so thin details such as dots and whiskers can vanish: render a region, or raise max_side. The full-size PNG is saved to disk and its path is returned.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "zoom": {"type": "number", "minimum": 0.05, "maximum": 32, "description": "View zoom, view pixels per canvas pixel (default 1)."},
                    "retina": {"type": "boolean", "description": "Render for a scale-2 (Retina) screen (default true)."},
                    "region": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[x, y, width, height] of the canvas to show, canvas pixels (default: the whole canvas)."},
                    "path": {"type": "string", "description": "Where to save the full-size PNG (default: a numbered file in the server's output folder)."},
                    "max_side": {"type": "integer", "minimum": MIN_MAX_SIDE, "maximum": MAX_MAX_SIDE, "description": "The longest side of the returned image, pixels (default 1024). The file on disk is always full size."}
                }
            }
        }),
        json!({
            "name": "save",
            "title": "Save to a repository",
            "description": "Saves the drawing into <folder>/.imagination/<name>/ (drawing.json and preview.png) in Imagination's own format, so it opens in the app's Imagination tab for that repository. Saving again from this session to the same folder and name replaces it; an existing drawing of that name made elsewhere is never replaced (the name gets a number). Returns the path of drawing.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": {"type": "string", "description": "The repository folder (it must exist; an absolute path is safest, a relative one is taken from the server's working directory); .imagination/ is created inside it."},
                    "name": {"type": "string", "description": "The drawing's name (its folder name; default: the canvas name, else \"Sketch\")."},
                    "idea": {"type": "string", "description": "An idea folder to put the drawing in (created when missing)."}
                },
                "required": ["folder"]
            }
        }),
        json!({
            "name": "open",
            "title": "Open a saved drawing",
            "description": "Opens a drawing saved in <folder>/.imagination/[<idea>/]<name>/ in place of the current one, so you can keep working on it without redrawing it (brush settings carry over; undo starts empty). Saving it again from this session to the same folder, name and idea replaces it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": {"type": "string", "description": "The repository folder that holds .imagination/."},
                    "name": {"type": "string", "description": "The drawing's name (its folder name)."},
                    "idea": {"type": "string", "description": "The idea folder it is in, if any."}
                },
                "required": ["folder", "name"]
            }
        }),
        json!({
            "name": "canvas_info",
            "title": "Canvas info",
            "description": "Returns the canvas size, the layers (index, name, stroke count, opacity, which is active), the current brush settings and the pen pressure curve (firmness, minimum, top and its gamma).",
            "inputSchema": empty
        }),
    ]
}

fn merge(a: Value, b: &Value) -> Value {
    let mut out = match a {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    if let Value::Object(m) = b {
        for (k, v) in m {
            out.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Value::Object(out)
}

// ------------------------------------------------------------------ argument parsing

type Args = Map<String, Value>;

fn number(args: &Args, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|f| f.is_finite())
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be a number")),
    }
}

fn ranged(args: &Args, key: &str, lo: f64, hi: f64) -> Result<Option<f32>, String> {
    match number(args, key)? {
        Some(v) if !(lo..=hi).contains(&v) => Err(format!("`{key}` must be {lo} to {hi}, not {v}")),
        v => Ok(v.map(|v| v as f32)),
    }
}

fn integer(args: &Args, key: &str, lo: u64, hi: u64) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v
                .as_u64()
                .or_else(|| {
                    v.as_f64()
                        .filter(|f| f.fract() == 0.0 && *f >= 0.0)
                        .map(|f| f as u64)
                })
                .ok_or_else(|| format!("`{key}` must be a whole number"))?;
            if (lo..=hi).contains(&n) {
                Ok(Some(n))
            } else {
                Err(format!("`{key}` must be {lo} to {hi}, not {n}"))
            }
        }
    }
}

fn string<'a>(args: &'a Args, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn boolean(args: &Args, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("`{key}` must be true or false")),
    }
}

fn colour(args: &Args, key: &str) -> Result<Option<Rgb8>, String> {
    string(args, key)?
        .map(|s| {
            Rgb8::from_hex(s.trim()).ok_or_else(|| format!("`{key}` must be #rrggbb, not `{s}`"))
        })
        .transpose()
}

fn object<'a>(v: &'a Value, what: &str) -> Result<&'a Args, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} must be an object"))
}

fn brush_options(args: &Args) -> Result<BrushOptions, String> {
    let brush = string(args, "brush")?
        .map(|b| {
            BrushKind::from_name(b.trim()).ok_or_else(|| {
                format!("unknown brush `{b}`: use pencil, ink, marker, airbrush or eraser")
            })
        })
        .transpose()?;
    let pressure_drives = string(args, "pressure_drives")?
        .map(|d| {
            PressureDrives::from_name(d.trim()).ok_or_else(|| {
                format!("`pressure_drives` must be size, opacity or both, not `{d}`")
            })
        })
        .transpose()?;
    let colour = match colour(args, "colour")? {
        Some(c) => Some(c),
        None => colour(args, "color")?,
    };
    Ok(BrushOptions {
        brush,
        reset: boolean(args, "reset")?.unwrap_or(false),
        size: ranged(
            args,
            "size",
            f64::from(MIN_BRUSH_SIZE),
            f64::from(MAX_BRUSH_SIZE),
        )?,
        colour,
        opacity: ranged(args, "opacity", 0.01, 1.0)?,
        pressure_drives,
        smoothing: ranged(args, "smoothing", 0.0, 1.0)?,
        classic_smoothing: boolean(args, "classic_smoothing")?,
        taper: boolean(args, "taper")?,
        taper_length: ranged(
            args,
            "taper_length",
            f64::from(TaperLength::MIN.sizes()),
            f64::from(TaperLength::MAX.sizes()),
        )?
        .map(TaperLength::nearest),
        tilt_shading: boolean(args, "tilt_shading")?,
    })
}

fn curve_options(args: &Args) -> Result<CurveOptions, String> {
    Ok(CurveOptions {
        reset: boolean(args, "reset")?.unwrap_or(false),
        firmness: ranged(args, "firmness", 0.0, 1.0)?,
        minimum: ranged(args, "minimum", 0.0, MAX_CURVE_MINIMUM)?,
        top: ranged(args, "top", MIN_CURVE_TOP, 1.0)?,
    })
}

fn optional_brush(args: &Args) -> Result<Option<BrushOptions>, String> {
    match args.get("brush") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => brush_options(object(v, "`brush`")?).map(Some),
    }
}

fn point(v: &Value, i: usize) -> Result<PenPoint, String> {
    let bad = |why: &str| format!("point {i}: {why}");
    let num = |v: Option<&Value>, what: &str| -> Result<Option<f64>, String> {
        match v {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_f64()
                .filter(|f| f.is_finite())
                .map(Some)
                .ok_or_else(|| bad(&format!("{what} must be a number"))),
        }
    };
    let (x, y, p, t, tx, ty) = match v {
        Value::Array(a) => {
            if a.len() < 2 || a.len() > 6 {
                return Err(bad("must be [x, y, pressure?, t_ms?, tilt_x?, tilt_y?]"));
            }
            (
                num(a.first(), "x")?,
                num(a.get(1), "y")?,
                num(a.get(2), "pressure")?,
                num(a.get(3), "t_ms")?,
                num(a.get(4), "tilt_x")?,
                num(a.get(5), "tilt_y")?,
            )
        }
        Value::Object(o) => (
            num(o.get("x"), "x")?,
            num(o.get("y"), "y")?,
            num(o.get("pressure").or_else(|| o.get("p")), "pressure")?,
            num(o.get("t_ms").or_else(|| o.get("t")), "t_ms")?,
            num(o.get("tilt_x"), "tilt_x")?,
            num(o.get("tilt_y"), "tilt_y")?,
        ),
        _ => {
            return Err(bad(
                "must be an array [x, y, pressure, ...] or an object {x, y, ...}",
            ));
        }
    };
    let (Some(x), Some(y)) = (x, y) else {
        return Err(bad("x and y are required"));
    };
    let far = f64::from(pen::MAX_COORD);
    if x.abs() > far || y.abs() > far {
        return Err(bad(&format!(
            "x and y must be within -{far} to {far} canvas pixels, not ({x}, {y})"
        )));
    }
    let pressure = p.unwrap_or(f64::from(DEFAULT_PRESSURE));
    if !(0.0..=1.0).contains(&pressure) {
        return Err(bad(&format!("pressure must be 0 to 1, not {pressure}")));
    }
    let tilt = match (tx, ty) {
        (None, None) => None,
        (Some(a), Some(b)) if (-1.0..=1.0).contains(&a) && (-1.0..=1.0).contains(&b) => {
            Some((a as f32, b as f32))
        }
        (Some(_), Some(_)) => return Err(bad("tilt_x and tilt_y must be -1 to 1")),
        _ => return Err(bad("give both tilt_x and tilt_y, or neither")),
    };
    Ok(PenPoint {
        x: x as f32,
        y: y as f32,
        pressure: pressure as f32,
        t_ms: t,
        tilt,
    })
}

fn speed(args: &Args) -> Result<f32, String> {
    Ok(ranged(
        args,
        "speed_px_per_s",
        f64::from(MIN_SPEED),
        f64::from(MAX_SPEED),
    )?
    .unwrap_or(DEFAULT_SPEED))
}

/// One stroke ready to draw, with what was noticed while preparing it.
#[derive(Debug, Clone)]
struct Planned {
    samples: Vec<TimedSample>,
    brush: Option<BrushOptions>,
    warnings: Vec<String>,
}

fn plan_stroke(args: &Args) -> Result<Planned, String> {
    let points = match args.get("points") {
        Some(Value::Array(a)) if !a.is_empty() => a,
        Some(Value::Array(_)) => {
            return Err("`points` is empty: give at least one point".to_owned());
        }
        _ => {
            return Err(
                "`points` is required: an array of [x, y, pressure, t_ms?] points".to_owned(),
            );
        }
    };
    if points.len() > MAX_SAMPLES {
        return Err(format!(
            "too many points ({}; at most {MAX_SAMPLES})",
            points.len()
        ));
    }
    let pts = points
        .iter()
        .enumerate()
        .map(|(i, v)| point(v, i))
        .collect::<Result<Vec<_>, _>>()?;
    let brush = optional_brush(args)?;
    let timed = pts.iter().filter(|p| p.t_ms.is_some()).count();
    let mut warnings = Vec::new();
    let samples = if timed == pts.len() {
        let first = pts[0].t_ms.unwrap_or(0.0);
        for (i, w) in pts.windows(2).enumerate() {
            if w[1].t_ms < w[0].t_ms {
                return Err(format!(
                    "point {}: t_ms goes back in time ({} after {})",
                    i + 1,
                    w[1].t_ms.unwrap_or(0.0),
                    w[0].t_ms.unwrap_or(0.0)
                ));
            }
        }
        let mut s = pen::timed_as_given(&pts);
        for p in &mut s {
            p.t_ms -= first;
        }
        let span = s.last().map_or(0.0, |p| p.t_ms);
        if span > pen::MAX_STROKE_MS {
            return Err(format!(
                "the stroke lasts {span} ms: t_ms are milliseconds from the first point, and a \
                 stroke may last at most {} ms",
                pen::MAX_STROKE_MS
            ));
        }
        if s.len() > 2 && span > 0.0 && (s.len() - 1) as f64 / (span / 1000.0) < SPARSE_RATE_HZ {
            warnings.push(format!(
                "the timed points arrive at {:.0} per second; below about 60 the curve fitted through them rounds off corners and can bulge between points (omit t_ms to let the server sample the path)",
                (s.len() - 1) as f64 / (span / 1000.0)
            ));
        }
        s
    } else if timed == 0 {
        pen::pace(&pts, speed(args)?).map_err(|e| {
            format!(
                "the stroke is too long or too slow: it would need more than {} samples",
                e.0
            )
        })?
    } else {
        return Err("give t_ms on every point or on none".to_owned());
    };
    Ok(Planned {
        samples,
        brush,
        warnings,
    })
}

/// A pressure profile: `(t, pressure)` stops, t from 0 to 1, sorted.
fn profile(v: Option<&Value>) -> Result<Vec<(f32, f32)>, String> {
    let p01 = |x: f64, what: &str| -> Result<f32, String> {
        if (0.0..=1.0).contains(&x) {
            Ok(x as f32)
        } else {
            Err(format!("`pressure`: {what} must be 0 to 1, not {x}"))
        }
    };
    match v {
        None | Some(Value::Null) => Ok(vec![(0.0, DEFAULT_PRESSURE), (1.0, DEFAULT_PRESSURE)]),
        Some(Value::Number(n)) => {
            let p = p01(n.as_f64().unwrap_or(-1.0), "the pressure")?;
            Ok(vec![(0.0, p), (1.0, p)])
        }
        Some(Value::Array(a)) if a.len() == 2 && a.iter().all(Value::is_number) => Ok(vec![
            (0.0, p01(a[0].as_f64().unwrap_or(-1.0), "the start")?),
            (1.0, p01(a[1].as_f64().unwrap_or(-1.0), "the end")?),
        ]),
        Some(Value::Array(a)) if !a.is_empty() => {
            let mut stops = Vec::with_capacity(a.len());
            for (i, s) in a.iter().enumerate() {
                let pair = s
                    .as_array()
                    .filter(|p| p.len() == 2)
                    .ok_or_else(|| format!("`pressure` item {i} must be [t, p]"))?;
                let t = p01(pair[0].as_f64().unwrap_or(-1.0), "t")?;
                let p = p01(pair[1].as_f64().unwrap_or(-1.0), "p")?;
                if stops.last().is_some_and(|(lt, _)| t < *lt) {
                    return Err("`pressure` stops must be in order of t".to_owned());
                }
                stops.push((t, p));
            }
            Ok(stops)
        }
        Some(_) => Err("`pressure` must be a number, [start, end] or [[t, p], ...]".to_owned()),
    }
}

fn eval_profile(stops: &[(f32, f32)], t: f32) -> f32 {
    let Some(first) = stops.first() else {
        return DEFAULT_PRESSURE;
    };
    if t <= first.0 {
        return first.1;
    }
    for w in stops.windows(2) {
        let ((t0, p0), (t1, p1)) = (w[0], w[1]);
        if t <= t1 {
            let u = if t1 - t0 > f32::EPSILON {
                (t - t0) / (t1 - t0)
            } else {
                1.0
            };
            return p0 + (p1 - p0) * u;
        }
    }
    stops.last().map_or(DEFAULT_PRESSURE, |s| s.1)
}

fn plan_path(args: &Args) -> Result<Vec<Planned>, String> {
    let d = string(args, "svg_path")?.ok_or_else(|| "`svg_path` is required".to_owned())?;
    let subpaths = svg::parse(d).map_err(|e| format!("`svg_path`: {e}"))?;
    let stops = profile(args.get("pressure"))?;
    let brush = optional_brush(args)?;
    let speed = speed(args)?;
    let far = pen::MAX_COORD;
    if let Some(p) = subpaths
        .iter()
        .flat_map(|sp| &sp.points)
        .find(|p| p.0.abs() > far || p.1.abs() > far)
    {
        return Err(format!(
            "`svg_path` reaches ({}, {}): the path must stay within -{far} to {far} canvas pixels",
            p.0, p.1
        ));
    }
    subpaths
        .iter()
        .map(|sp| {
            let pts: Vec<PenPoint> = sp
                .points
                .iter()
                .map(|p| PenPoint::new(p.0, p.1, DEFAULT_PRESSURE))
                .collect();
            let mut samples = pen::pace(&pts, speed).map_err(|e| {
                format!(
                    "a subpath is too long or too slow: it would need more than {} samples",
                    e.0
                )
            })?;
            // The profile along the samples, not only at the path's vertices: a straight `L`
            // has two vertices, and its middle must still get the middle of the profile.
            pen::set_pressure_along(&mut samples, |t| eval_profile(&stops, t));
            Ok(Planned {
                samples,
                brush: brush.clone(),
                warnings: Vec::new(),
            })
        })
        .collect()
}

// ------------------------------------------------------------------ the tools

/// The server's drawing state and settings.
#[derive(Debug)]
pub struct Drawer {
    /// The drawing session.
    pub session: Session,
    out_dir: PathBuf,
    renders: u32,
}

/// `v` rounded to `decimals` for the results (f32 values print with float noise otherwise).
fn round(v: f32, decimals: i32) -> f64 {
    let k = 10f64.powi(decimals);
    (f64::from(v) * k).round() / k
}

fn brush_json(s: &BrushSettings, brush: BrushKind) -> Value {
    json!({
        "brush": brush.as_str(),
        "size": round(s.size, 2),
        "opacity": round(s.opacity, 3),
        "smoothing": round(s.smoothing, 3),
        "classic_smoothing": s.classic_smoothing,
        "pressure_drives": s.dynamics.pressure.as_str(),
        "taper": s.taper,
        "taper_length": s.dynamics.taper_length.sizes(),
        "tilt_shading": s.dynamics.tilt,
    })
}

/// The pen pressure curve, for results: its three settings and the exponent they give.
fn curve_json(curve: PressureCurve) -> Value {
    json!({
        "firmness": round(curve.firmness, 3),
        "minimum": round(curve.min, 3),
        "top": round(curve.top, 3),
        "gamma": round(curve.gamma(), 3),
    })
}

impl Drawer {
    /// A drawer that saves renders without a `path` into `out_dir`.
    pub fn new(out_dir: PathBuf) -> Self {
        Self {
            session: Session::new(),
            out_dir,
            renders: 0,
        }
    }

    /// The canvas, the layers, the brush and the pressure curve, for results.
    fn state(&self) -> Value {
        let pressure_curve = curve_json(self.session.pressure_curve());
        let Some(e) = self.session.editor() else {
            return json!({
                "canvas": null,
                "note": "no canvas yet: drawing tools create a 1600 x 1200 white one",
                "pressure_curve": pressure_curve,
            });
        };
        let d = e.drawing();
        let brush = e.current_brush();
        let mut b = brush_json(&e.brush_settings(brush), brush);
        if let Value::Object(m) = &mut b {
            m.insert("colour".to_owned(), json!(e.color().to_rgb().to_hex()));
        }
        json!({
            "canvas": {
                "width": d.width,
                "height": d.height,
                "background": d.background.to_hex(),
                "name": self.session.name(),
            },
            "layers": d.layers.iter().enumerate().map(|(i, l)| json!({
                "index": i,
                "name": l.name,
                "strokes": l.strokes.len(),
                "opacity": round(l.opacity, 3),
                "visible": l.visible,
                "active": i == e.active(),
            })).collect::<Vec<_>>(),
            "brush": b,
            "pressure_curve": pressure_curve,
            "can_undo": e.can_undo(),
            "can_redo": e.can_redo(),
        })
    }

    fn draw(&mut self, planned: Vec<Planned>) -> Result<Value, String> {
        let mut reports = Vec::with_capacity(planned.len());
        let mut warnings: Vec<String> = Vec::new();
        for (i, p) in planned.into_iter().enumerate() {
            let r = self
                .session
                .stroke(&p.samples, p.brush.as_ref())
                .map_err(|e| format!("stroke {i}: {e} (the strokes before it were drawn)"))?;
            warnings.extend(p.warnings.into_iter().map(|w| format!("stroke {i}: {w}")));
            if let Some(e) = self.session.editor() {
                let d = e.drawing();
                let outside = r.bounds.is_some_and(|[x, y, w, h]| {
                    x > d.width as f32 || y > d.height as f32 || x + w < 0.0 || y + h < 0.0
                });
                if outside {
                    warnings.push(format!(
                        "stroke {i} is entirely outside the {} x {} canvas",
                        d.width, d.height
                    ));
                }
            }
            reports.push(json!({
                "samples": r.samples,
                "stored_points": r.stored_points,
                "duration_ms": (r.duration_ms * 10.0).round() / 10.0,
                "bounds": r.bounds.map(|b| b.map(|v| round(v, 1))),
            }));
        }
        let active = self
            .session
            .editor()
            .map_or(0, gitaverse_ui_imagination::Editor::active);
        let mut out = json!({
            "drawn": reports.len(),
            "layer": active,
            "strokes": reports,
        });
        if !warnings.is_empty()
            && let Value::Object(m) = &mut out
        {
            m.insert("warnings".to_owned(), json!(warnings));
        }
        Ok(out)
    }

    /// Runs tool `name`; `None` when there is no such tool.
    pub fn call(&mut self, name: &str, args: &Args) -> Option<ToolResult> {
        let result = match name {
            "new_canvas" => self.new_canvas(args),
            "set_brush" => self.set_brush(args),
            "set_pressure_curve" => curve_options(args).map(|opts| {
                self.session.set_pressure_curve(&opts);
                ToolResult::json(&self.state())
            }),
            "stroke" => plan_stroke(args)
                .and_then(|p| self.draw(vec![p]))
                .map(|v| ToolResult::json(&v)),
            "strokes" => self.strokes(args),
            "stroke_path" => plan_path(args)
                .and_then(|p| self.draw(p))
                .map(|v| ToolResult::json(&v)),
            "add_layer" => string(args, "name").map(|n| {
                let index = self.session.add_layer(n);
                ToolResult::json(&json!({"added": index, "state": self.state()}))
            }),
            "select_layer" => self
                .layer_index(args, "index", "name")
                .and_then(|i| i.ok_or_else(|| "give `index` or `name`".to_owned()))
                .and_then(|i| self.session.select_layer(i))
                .map(|()| ToolResult::json(&self.state())),
            "set_layer" => self.set_layer(args),
            "delete_layer" => self.delete_layer(args),
            "fill" => self.fill(args),
            "open" => self.open(args),
            "set_layer_opacity" => self.set_layer_opacity(args),
            "undo" => integer(args, "steps", 1, 1000).map(|s| {
                let n = self.session.undo(s.unwrap_or(1) as usize);
                ToolResult::json(&json!({"undone": n, "state": self.state()}))
            }),
            "redo" => integer(args, "steps", 1, 1000).map(|s| {
                let n = self.session.redo(s.unwrap_or(1) as usize);
                ToolResult::json(&json!({"redone": n, "state": self.state()}))
            }),
            "clear" => boolean(args, "layer_only").map(|l| {
                self.session.clear(l.unwrap_or(false));
                ToolResult::json(&self.state())
            }),
            "render" => self.render(args),
            "save" => self.save(args),
            "canvas_info" => Ok(ToolResult::json(&self.state())),
            _ => return None,
        };
        Some(result.unwrap_or_else(ToolResult::error))
    }

    fn new_canvas(&mut self, args: &Args) -> Result<ToolResult, String> {
        let width = integer(args, "width", 16, 8192)?.map_or(DEFAULT_CANVAS.0, |w| w as u32);
        let height = integer(args, "height", 16, 8192)?.map_or(DEFAULT_CANVAS.1, |h| h as u32);
        CanvasSize::new(width, height).map_err(|e| format!("canvas size: {e:?}"))?;
        let background = colour(args, "background")?.unwrap_or(Rgb8::WHITE);
        let name = string(args, "name")?
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned);
        if let Some(n) = &name {
            gitaverse_ui_imagination::storage::validate_name(n)
                .map_err(|e| format!("`name`: {e}"))?;
        }
        self.session.new_canvas(width, height, background, name);
        Ok(ToolResult::json(&self.state()))
    }

    fn set_brush(&mut self, args: &Args) -> Result<ToolResult, String> {
        let opts = brush_options(args)?;
        self.session.set_brush(&opts);
        Ok(ToolResult::json(&self.state()))
    }

    fn strokes(&mut self, args: &Args) -> Result<ToolResult, String> {
        let items = match args.get("strokes") {
            Some(Value::Array(a)) if !a.is_empty() => a,
            _ => {
                return Err(
                    "`strokes` is required: a non-empty array of stroke arguments".to_owned(),
                );
            }
        };
        if items.len() > MAX_STROKES_PER_CALL {
            return Err(format!(
                "too many strokes ({}; at most {MAX_STROKES_PER_CALL} per call)",
                items.len()
            ));
        }
        let mut planned = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let o = object(item, &format!("stroke {i}"))?;
            let plan = if o.contains_key("svg_path") {
                plan_path(o)
            } else {
                plan_stroke(o).map(|p| vec![p])
            };
            planned.extend(plan.map_err(|e| format!("stroke {i}: {e}"))?);
        }
        self.draw(planned).map(|v| ToolResult::json(&v))
    }

    /// The layer that `index_key` (a number) or `name_key` (a layer name) picks, if either is
    /// given.
    fn layer_index(
        &mut self,
        args: &Args,
        index_key: &str,
        name_key: &str,
    ) -> Result<Option<usize>, String> {
        let index = integer(args, index_key, 0, u64::from(u32::MAX))?.map(|i| i as usize);
        match (index, string(args, name_key)?) {
            (Some(_), Some(_)) => Err(format!("give `{index_key}` or `{name_key}`, not both")),
            (Some(i), None) => Ok(Some(i)),
            (None, Some(n)) => self.session.layer_named(n).map(Some),
            (None, None) => Ok(None),
        }
    }

    fn set_layer(&mut self, args: &Args) -> Result<ToolResult, String> {
        let index = self.layer_index(args, "index", "layer")?;
        let change = LayerChange {
            name: string(args, "name")?.map(str::to_owned),
            visible: boolean(args, "visible")?,
            opacity: ranged(args, "opacity", 0.0, 1.0)?,
            move_to: integer(args, "move_to", 0, u64::from(u32::MAX))?.map(|i| i as usize),
        };
        if change == LayerChange::default() {
            return Err(
                "give at least one of `name`, `visible`, `opacity` or `move_to`".to_owned(),
            );
        }
        let index = self.session.set_layer(index, &change)?;
        Ok(ToolResult::json(
            &json!({"layer": index, "state": self.state()}),
        ))
    }

    fn delete_layer(&mut self, args: &Args) -> Result<ToolResult, String> {
        let index = self
            .layer_index(args, "index", "name")?
            .ok_or_else(|| "give `index` or `name`".to_owned())?;
        self.session.delete_layer(index)?;
        Ok(ToolResult::json(
            &json!({"deleted": index, "state": self.state()}),
        ))
    }

    fn fill(&mut self, args: &Args) -> Result<ToolResult, String> {
        let far = f64::from(pen::MAX_COORD);
        let x = ranged(args, "x", -far, far)?.ok_or_else(|| "`x` is required".to_owned())?;
        let y = ranged(args, "y", -far, far)?.ok_or_else(|| "`y` is required".to_owned())?;
        let defaults = FillSettings::default();
        let settings = FillSettings {
            tolerance: ranged(args, "tolerance", 0.0, 1.0)?.unwrap_or(defaults.tolerance),
            opacity: ranged(args, "opacity", 0.01, 1.0)?.unwrap_or(defaults.opacity),
            sample_all: boolean(args, "sample_all")?.unwrap_or(true),
        };
        let colour = match colour(args, "colour")? {
            Some(c) => Some(c),
            None => colour(args, "color")?,
        };
        let filled = self.session.fill((x, y), settings, colour)?;
        let mut out = json!({"filled": filled, "layer": self.session.editor().map_or(0, gitaverse_ui_imagination::Editor::active)});
        if !filled && let Value::Object(m) = &mut out {
            m.insert(
                "note".to_owned(),
                json!("nothing was filled: the point is outside the canvas, or there is no area around it"),
            );
        }
        Ok(ToolResult::json(&out))
    }

    fn open(&mut self, args: &Args) -> Result<ToolResult, String> {
        let folder = string(args, "folder")?.ok_or_else(|| "`folder` is required".to_owned())?;
        let name = string(args, "name")?.ok_or_else(|| "`name` is required".to_owned())?;
        let idea = string(args, "idea")?;
        self.session.open(&PathBuf::from(folder), name, idea)?;
        Ok(ToolResult::json(&self.state()))
    }

    fn set_layer_opacity(&mut self, args: &Args) -> Result<ToolResult, String> {
        let opacity =
            ranged(args, "opacity", 0.0, 1.0)?.ok_or_else(|| "`opacity` is required".to_owned())?;
        let index = integer(args, "index", 0, u64::from(u32::MAX))?.map(|i| i as usize);
        self.session.set_layer_opacity(index, opacity)?;
        Ok(ToolResult::json(&self.state()))
    }

    fn render(&mut self, args: &Args) -> Result<ToolResult, String> {
        let zoom = number(args, "zoom")?.unwrap_or(1.0) as f32;
        let retina = boolean(args, "retina")?.unwrap_or(true);
        let region = match args.get("region") {
            None | Some(Value::Null) => None,
            Some(Value::Array(a)) if a.len() == 4 => {
                let mut r = [0.0f32; 4];
                for (slot, v) in r.iter_mut().zip(a) {
                    *slot = v
                        .as_f64()
                        .filter(|f| f.is_finite())
                        .ok_or_else(|| "`region` must hold four numbers".to_owned())?
                        as f32;
                }
                Some(r)
            }
            Some(_) => return Err("`region` must be [x, y, width, height]".to_owned()),
        };
        let path = if let Some(p) = string(args, "path")? {
            PathBuf::from(p)
        } else {
            self.renders += 1;
            self.out_dir.join(format!(
                "render-{}-{:03}.png",
                std::process::id(),
                self.renders
            ))
        };
        let max_side = integer(
            args,
            "max_side",
            u64::from(MIN_MAX_SIDE),
            u64::from(MAX_MAX_SIDE),
        )?
        .map_or(MAX_RETURNED_SIDE, |m| m as u32);
        let r = self.session.render(zoom, retina, region, max_side)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, &r.png)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        let info = json!({
            "path": path.display().to_string(),
            "width": r.size.0,
            "height": r.size.1,
            "returned_width": r.returned_size.0,
            "returned_height": r.returned_size.1,
            "zoom": zoom,
            "scale": if retina { 2 } else { 1 },
            "detail_view": r.detail,
        });
        Ok(ToolResult {
            content: vec![
                json!({"type": "text", "text": serde_json::to_string_pretty(&info).unwrap_or_default()}),
                json!({"type": "image", "data": crate::png::base64(&r.returned_png), "mimeType": "image/png"}),
            ],
            is_error: false,
        })
    }

    fn save(&mut self, args: &Args) -> Result<ToolResult, String> {
        let folder = string(args, "folder")?.ok_or_else(|| "`folder` is required".to_owned())?;
        let name = string(args, "name")?;
        let idea = string(args, "idea")?;
        let path = self.session.save(&PathBuf::from(folder), name, idea)?;
        Ok(ToolResult::json(&json!({
            "saved": path.display().to_string(),
            "note": "Open the repository in Gitaverse and the Imagination tab (Ctrl+Shift+D) to see it.",
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &Value) -> Args {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn points_are_validated() {
        assert!(plan_stroke(&args(&json!({"points": []}))).is_err());
        assert!(plan_stroke(&args(&json!({"points": [[1, 2, 1.5]]}))).is_err());
        assert!(plan_stroke(&args(&json!({"points": [[1, 2, 0.5, 0], [3, 4, 0.5]]}))).is_err());
        assert!(plan_stroke(&args(&json!({"points": [[1, 2, 0.5, 10], [3, 4, 0.5, 5]]}))).is_err());
        assert!(plan_stroke(&args(&json!({"points": [[1, 2, 0.5, null, 0.3]]}))).is_err());
        // Far-off points and absurd times are refused (they broke the saved file, or panicked).
        assert!(plan_stroke(&args(&json!({"points": [[1, 2], [1e39, 2]]}))).is_err());
        assert!(plan_stroke(&args(&json!({"points": [[1, 2], [3e4, 2]]}))).is_err());
        assert!(
            plan_stroke(&args(
                &json!({"points": [[1, 2, 0.5, 0], [3, 4, 0.5, 1e300]]})
            ))
            .is_err()
        );
        assert!(plan_path(&args(&json!({"svg_path": "M 0 0 L 1e30 0"}))).is_err());
        let p = plan_stroke(&args(&json!(
            {"points": [[1, 2], {"x": 50, "y": 2, "pressure": 0.2}]})))
        .unwrap();
        assert!(p.samples.len() > 5);
        assert_eq!(p.samples[0].pressure, DEFAULT_PRESSURE);
        let p = plan_stroke(&args(&json!(
            {"points": [[0, 0, 0.5, 100], [10, 0, 0.5, 105]]})))
        .unwrap();
        assert_eq!(p.samples.len(), 2);
        assert_eq!(p.samples[0].t_ms, 0.0);
        assert_eq!(p.samples[1].t_ms, 5.0);
    }

    #[test]
    fn pressure_profiles() {
        assert_eq!(
            profile(Some(&json!(0.3))).unwrap(),
            vec![(0.0, 0.3), (1.0, 0.3)]
        );
        assert_eq!(
            profile(Some(&json!([0.1, 0.9]))).unwrap(),
            vec![(0.0, 0.1), (1.0, 0.9)]
        );
        let stops = profile(Some(&json!([[0, 0.2], [0.5, 0.8], [1, 0.2]]))).unwrap();
        assert!((eval_profile(&stops, 0.25) - 0.5).abs() < 1e-6);
        assert!(profile(Some(&json!([[0.5, 0.2], [0.1, 0.8]]))).is_err());
        assert!(profile(Some(&json!(2))).is_err());
    }

    #[test]
    fn a_profile_swells_the_middle_of_a_straight_line() {
        let planned = plan_path(&args(&json!({
            "svg_path": "M 0 0 L 300 0",
            "pressure": [[0, 0.1], [0.5, 0.9], [1, 0.1]]
        })))
        .unwrap();
        let s = &planned[0].samples;
        assert!((s[0].pressure - 0.1).abs() < 1e-6);
        assert!((s.last().unwrap().pressure - 0.1).abs() < 1e-4);
        let mid = s.iter().find(|p| p.x >= 150.0).unwrap();
        assert!(mid.pressure > 0.85, "{}", mid.pressure);
    }

    #[test]
    fn brush_options_are_validated() {
        assert!(brush_options(&args(&json!({"brush": "crayon"}))).is_err());
        assert!(brush_options(&args(&json!({"size": 0}))).is_err());
        assert!(brush_options(&args(&json!({"colour": "red"}))).is_err());
        let o = brush_options(&args(&json!(
            {"brush": "marker", "color": "#FF0000", "pressure_drives": "both"})))
        .unwrap();
        assert_eq!(o.brush, Some(BrushKind::Marker));
        assert_eq!(o.colour, Some(Rgb8::new(255, 0, 0)));
        assert_eq!(o.pressure_drives, Some(PressureDrives::Both));
    }

    #[test]
    fn curve_options_are_validated() {
        // The ranges are the editor's own.
        assert_eq!(
            (MAX_CURVE_MINIMUM as f32, MIN_CURVE_TOP as f32),
            (
                gitaverse_ui_imagination::feel::MAX_MIN_PRESSURE,
                gitaverse_ui_imagination::feel::MIN_TOP_PRESSURE
            )
        );
        assert_eq!(
            curve_options(&args(&json!({}))).unwrap(),
            CurveOptions::default()
        );
        let o = curve_options(&args(
            &json!({"firmness": 0.813, "minimum": 0.1, "top": 0.6, "reset": true}),
        ))
        .unwrap();
        assert_eq!(
            o,
            CurveOptions {
                reset: true,
                firmness: Some(0.813),
                minimum: Some(0.1),
                top: Some(0.6),
            }
        );
        // The ends of each range are accepted, anything past them refused with its name.
        assert!(curve_options(&args(&json!({"firmness": 0, "minimum": 0.9, "top": 0.3}))).is_ok());
        assert!(curve_options(&args(&json!({"firmness": 1, "minimum": 0, "top": 1}))).is_ok());
        for (bad, name) in [
            (json!({"firmness": 1.5}), "firmness"),
            (json!({"firmness": -0.1}), "firmness"),
            (json!({"minimum": 0.95}), "minimum"),
            (json!({"top": 0.2}), "top"),
            (json!({"top": 1.1}), "top"),
            (json!({"top": "high"}), "top"),
            (json!({"reset": "yes"}), "reset"),
        ] {
            let why = curve_options(&args(&bad)).unwrap_err();
            assert!(why.contains(name), "{bad}: {why}");
        }
    }

    #[test]
    fn every_tool_has_an_object_schema_and_a_description() {
        let tools = list();
        assert!(tools.len() >= 13);
        for t in &tools {
            assert!(
                t["description"].as_str().is_some_and(|d| d.len() > 20),
                "{t}"
            );
            assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        }
    }
}
