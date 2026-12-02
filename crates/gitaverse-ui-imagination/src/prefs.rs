//! Imagination's settings that follow the user rather than a drawing: the pen pressure curve,
//! whether the navigation puck shows and where it sits, the brush presets (each brush's size,
//! opacity, smoothing, stabilizer and dynamics, restored when the brush is chosen again, in
//! every drawing),
//! the canvas size of the last new drawing, whether changing pages is animated and whether the
//! pages before and after the current one show beside it (the page spread).
//!
//! They are kept in the app settings as one JSON object, the `ui.imagination` setting, read and
//! written through the view model's
//! [`ImaginationPrefs`](gitaverse_ui_model::imagination::ImaginationPrefs) contract:
//!
//! ```json
//! {"pressure": {"firmness": 0.5, "min": 0, "top": 1},
//!  "puck": true, "puck_at": {"x": 1, "y": 1},
//!  "canvas": {"width": 2560, "height": 1600}, "page_turn": true, "page_spread": true,
//!  "brush_rev": 3,
//!  "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.2, "pressure": "size", "tilt": false, "taper": true, "taper_length": 2.5, "classic_smoothing": false}, ...}}
//! ```
//!
//! `taper_length` is how long a brush's tapered ends are, in brush sizes (1 to 8 in steps of
//! 0.5; see [`TaperLength`]). Settings saved before it existed have none: it reads as 2.5, the
//! length every taper had. A number out of range or between two steps reads as the nearest
//! length.
//!
//! `classic_smoothing` is a brush's "Classic smoothing" (the stabilizer as it was before the
//! averaging one, see [`BrushSettings::classic_smoothing`]). Settings saved before it existed
//! have none: it reads as off, so every brush draws with the averaging stabilizer until its
//! chip is turned on.
//!
//! `brush_rev` is the revision of the brush defaults the presets were saved with (missing:
//! 1). On reading, a value that still holds an old default, and only while it is still exactly
//! that default, becomes the current one, once:
//!
//! - before revision 2, the pencil's opacity 0.9 becomes 1 and its tilt shading on becomes off;
//! - before revision 3 ([`migrate_rev3`]), the marker's opacity 0.5 becomes 0.8 while its
//!   pressure still drives only the size (as it did by default), and the airbrush's
//!   `"pressure": "opacity"` becomes `"both"`.
//!
//! Nothing else is changed: not the size, smoothing, stabilizer, tilt or taper of the marker
//! and the airbrush, not the ink pen or the eraser, not the pressure curve.
//!
//! `pressure` is the pen pressure curve ([`PressureCurve`]): `firmness` (0 soft, 0.5 linear, 1
//! firm), `min` (the minimum width, 0 to 0.9) and `top` (the pen pressure that counts as full
//! pressure, 0.3 to 1; "Fit to my hand" sets it). Settings saved before the curve had a top
//! have none: it reads as 1, the pen's whole range, which is the curve they were saved with.
//!
//! Reading is lenient: a missing or malformed field keeps its default, so a settings file
//! written by another version never stops the editor from opening. `puck_at` is the puck's
//! [`PuckPlace`]: fractions of the room it can move in over the canvas (1, 1 is the
//! bottom-right corner); without it, or with a value outside 0 to 1, the puck sits in the
//! corner. `pages` (whether the old page strip showed) is no longer read: the page bar is
//! always there and the page overview opens on demand.

use serde_json::{Map, Value, json};

use crate::editor::BrushSettings;
use crate::feel::PressureCurve;
use crate::model::{BrushKind, CanvasSize, PressureDrives, TaperLength};
use crate::navigation::PuckPlace;

/// The revision of the brush defaults that [`Prefs::to_json`] writes as `brush_rev`. 3: the
/// airbrush's pressure drives both width and opacity, and the marker's opacity is 0.8; 2: the
/// pencil follows pen pressure (opacity 1, tilt shading off by default); 1 (or no
/// `brush_rev`): the pencil's opacity was 0.9 and tilt shading was on.
pub const BRUSH_REV: u64 = 3;

/// The pencil's default opacity before brush revision 2.
const OLD_PENCIL_OPACITY: f32 = 0.9;
/// The marker's default opacity before brush revision 3.
const OLD_MARKER_OPACITY: f32 = 0.5;

/// The marker's opacity from brush revision 3 (the brush defaults hold the same).
pub(crate) const MIGRATED_MARKER_OPACITY: f32 = 0.8;
/// What the airbrush's pressure drives from brush revision 3 (the brush defaults hold the
/// same).
pub(crate) const MIGRATED_AIRBRUSH_DRIVES: PressureDrives = PressureDrives::Both;

/// The settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prefs {
    /// The pen pressure curve.
    pub curve: PressureCurve,
    /// Whether the navigation puck shows on the canvas.
    pub puck: bool,
    /// Where the navigation puck sits over the canvas.
    pub puck_at: PuckPlace,
    /// Each brush's settings, in [`BrushKind::ALL`] order.
    pub brushes: [BrushSettings; 5],
    /// The canvas size the new-drawing dialog starts with (the last one created).
    pub canvas: CanvasSize,
    /// Whether changing pages plays the short page-turn animation (off: the page changes at
    /// once, for those who prefer less motion).
    pub page_turn: bool,
    /// Whether the pages before and after the current one show beside it (the page spread).
    pub page_spread: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            curve: PressureCurve::default(),
            puck: true,
            puck_at: PuckPlace::CORNER,
            brushes: BrushSettings::defaults(),
            canvas: CanvasSize::DEFAULT,
            page_turn: true,
            page_spread: true,
        }
    }
}

fn number(v: Option<&Value>) -> Option<f32> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "settings values are small; f32 is the editor's precision"
    )]
    v.and_then(Value::as_f64)
        .map(|f| f as f32)
        .filter(|f| f.is_finite())
}

fn round(v: f32) -> Value {
    json!(f64::from(crate::model::quantize(
        v,
        crate::model::UNIT_DECIMALS
    )))
}

impl Prefs {
    /// The settings in `json` (the `ui.imagination` value), defaults for what is missing or
    /// malformed.
    pub fn from_json(json: &str) -> Self {
        let mut out = Self::default();
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(json) else {
            return out;
        };
        if let Some(Value::Object(p)) = root.get("pressure") {
            out.curve = PressureCurve::new(
                number(p.get("firmness")).unwrap_or(out.curve.firmness),
                number(p.get("min")).unwrap_or(out.curve.min),
            )
            // Without a top (settings from before it existed): the pen's whole range.
            .with_top(number(p.get("top")).unwrap_or(out.curve.top));
        }
        if let Some(puck) = root.get("puck").and_then(Value::as_bool) {
            out.puck = puck;
        }
        if let Some(Value::Object(at)) = root.get("puck_at")
            && let (Some(x), Some(y)) = (number(at.get("x")), number(at.get("y")))
            && let Some(place) = PuckPlace::new(x, y)
        {
            out.puck_at = place;
        }
        if let Some(Value::Object(c)) = root.get("canvas") {
            let side = |k: &str| {
                c.get(k)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
            };
            if let (Some(w), Some(h)) = (side("width"), side("height"))
                && let Ok(size) = CanvasSize::new(w, h)
            {
                out.canvas = size;
            }
        }
        if let Some(turn) = root.get("page_turn").and_then(Value::as_bool) {
            out.page_turn = turn;
        }
        if let Some(spread) = root.get("page_spread").and_then(Value::as_bool) {
            out.page_spread = spread;
        }
        // A missing or malformed revision is the first one.
        let rev = root
            .get("brush_rev")
            .and_then(Value::as_u64)
            .filter(|r| *r >= 1)
            .unwrap_or(1);
        if let Some(Value::Object(brushes)) = root.get("brushes") {
            for brush in BrushKind::ALL {
                let Some(Value::Object(b)) = brushes.get(brush.as_str()) else {
                    continue;
                };
                let s = &mut out.brushes[brush.index()];
                let clamp = |v: Option<f32>, lo: f32, hi: f32, keep: f32| {
                    v.map_or(keep, |v| v.clamp(lo, hi))
                };
                s.size = clamp(
                    number(b.get("size")),
                    crate::model::MIN_BRUSH_SIZE,
                    crate::model::MAX_BRUSH_SIZE,
                    s.size,
                );
                s.opacity = clamp(number(b.get("opacity")), 0.01, 1.0, s.opacity);
                s.smoothing = clamp(number(b.get("smoothing")), 0.0, 1.0, s.smoothing);
                if let Some(d) = b
                    .get("pressure")
                    .and_then(Value::as_str)
                    .and_then(PressureDrives::from_name)
                {
                    s.dynamics.pressure = d;
                }
                if let Some(t) = b.get("tilt").and_then(Value::as_bool) {
                    s.dynamics.tilt = t;
                }
                if let Some(t) = b.get("taper").and_then(Value::as_bool) {
                    s.taper = t;
                }
                // Without it (settings from before the taper length): the length every taper
                // had, 2.5 sizes. Out of range, or between two steps: the nearest length.
                if let Some(n) = number(b.get("taper_length")) {
                    s.dynamics.taper_length = TaperLength::nearest(n);
                }
                // Without it (settings from before the averaging stabilizer): off.
                if let Some(c) = b.get("classic_smoothing").and_then(Value::as_bool) {
                    s.classic_smoothing = c;
                }
                if brush == BrushKind::Pencil && rev < 2 {
                    migrate_pencil(s);
                }
                if rev < 3 {
                    migrate_rev3(brush, s);
                }
            }
        }
        out
    }

    /// The settings as the `ui.imagination` JSON value (keys in a fixed order).
    pub fn to_json(&self) -> String {
        let mut brushes = Map::new();
        for brush in BrushKind::ALL {
            let s = self.brushes[brush.index()];
            brushes.insert(
                brush.as_str().to_owned(),
                json!({
                    "size": round(s.size),
                    "opacity": round(s.opacity),
                    "smoothing": round(s.smoothing),
                    "pressure": s.dynamics.pressure.as_str(),
                    "tilt": s.dynamics.tilt,
                    "taper": s.taper,
                    "taper_length": s.dynamics.taper_length.sizes(),
                    "classic_smoothing": s.classic_smoothing,
                }),
            );
        }
        json!({
            "pressure": {
                "firmness": round(self.curve.firmness),
                "min": round(self.curve.min),
                "top": round(self.curve.top),
            },
            "puck": self.puck,
            "puck_at": {"x": round(self.puck_at.x), "y": round(self.puck_at.y)},
            "canvas": {"width": self.canvas.width, "height": self.canvas.height},
            "page_turn": self.page_turn,
            "page_spread": self.page_spread,
            "brush_rev": BRUSH_REV,
            "brushes": brushes,
        })
        .to_string()
    }
}

/// Brings a pencil preset saved before brush revision 2 to the current defaults where it still
/// holds the old ones: opacity exactly 0.9 becomes 1, tilt shading on becomes off. What
/// pressure drives, the size, the smoothing and the taper stay as saved.
fn migrate_pencil(s: &mut BrushSettings) {
    let current = BrushSettings::default_for(BrushKind::Pencil);
    if (s.opacity - OLD_PENCIL_OPACITY).abs() < 1e-6 {
        s.opacity = current.opacity;
    }
    if s.dynamics.tilt {
        s.dynamics.tilt = current.dynamics.tilt;
    }
}

/// Brings a marker or airbrush preset saved before brush revision 3 to the current defaults
/// where it still holds the old ones: the marker's opacity exactly 0.5 becomes 0.8 while its
/// pressure drives the size alone (a marker whose pressure the user set to drive its opacity
/// chose that opacity too), and the airbrush's pressure driving the opacity becomes both. The
/// size, smoothing, tilt and taper stay as saved, and the other brushes are left alone.
pub(crate) fn migrate_rev3(brush: BrushKind, s: &mut BrushSettings) {
    match brush {
        BrushKind::Marker => {
            if s.dynamics.pressure == PressureDrives::Size
                && (s.opacity - OLD_MARKER_OPACITY).abs() < 1e-6
            {
                s.opacity = MIGRATED_MARKER_OPACITY;
            }
        }
        BrushKind::Airbrush => {
            if s.dynamics.pressure == PressureDrives::Opacity {
                s.dynamics.pressure = MIGRATED_AIRBRUSH_DRIVES;
            }
        }
        BrushKind::Pencil | BrushKind::Ink | BrushKind::Eraser => {}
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
    fn settings_round_trip_through_json() {
        let mut p = Prefs {
            curve: PressureCurve::new(0.8, 0.15).with_top(0.628),
            puck: false,
            puck_at: PuckPlace { x: 0.25, y: 0.5 },
            canvas: CanvasSize::new(1920, 1080).unwrap(),
            page_turn: false,
            page_spread: false,
            ..Prefs::default()
        };
        let pencil = &mut p.brushes[BrushKind::Pencil.index()];
        pencil.size = 7.5;
        pencil.opacity = 0.4;
        pencil.smoothing = 0.65;
        pencil.dynamics.pressure = PressureDrives::Opacity;
        pencil.dynamics.tilt = false;
        p.brushes[BrushKind::Ink.index()].taper = false;
        p.brushes[BrushKind::Marker.index()].classic_smoothing = true;
        p.brushes[BrushKind::Ink.index()].dynamics.taper_length =
            TaperLength::from_sizes(4.5).unwrap();
        p.brushes[BrushKind::Marker.index()].dynamics.taper_length = TaperLength::MAX;
        let json = p.to_json();
        assert!(json.contains(r#""taper_length":4.5"#), "{json}");
        assert_eq!(Prefs::from_json(&json), p);
        // The same settings give the same text.
        assert_eq!(Prefs::from_json(&json).to_json(), json);
    }

    #[test]
    fn reading_is_lenient() {
        assert_eq!(Prefs::from_json(""), Prefs::default());
        assert_eq!(Prefs::from_json("[1, 2]"), Prefs::default());
        assert_eq!(Prefs::from_json("{}"), Prefs::default());
        let p = Prefs::from_json(
            r#"{"pressure": {"firmness": "hard", "min": 5}, "puck": "yes",
                "brushes": {"ink": {"size": 1e9, "pressure": "loud", "taper": false}, "crayon": {}}}"#,
        );
        assert_eq!(p.curve.firmness, 0.5);
        assert_eq!(p.curve.min, crate::feel::MAX_MIN_PRESSURE);
        assert!(p.puck);
        assert_eq!(p.canvas, CanvasSize::DEFAULT);
        assert!(p.page_turn);
        assert!(p.page_spread);
        assert!(Prefs::default().page_spread);
        for bad in [
            r#"{"canvas": {"width": 8, "height": 900}}"#,
            r#"{"canvas": {"width": 9000, "height": 900}}"#,
            r#"{"canvas": {"width": "wide"}}"#,
            r#"{"canvas": [1, 2], "page_turn": "no"}"#,
            r#"{"page_spread": "no"}"#,
            r#"{"puck_at": {"x": 1.5, "y": 0.5}}"#,
            r#"{"puck_at": {"x": 0.5, "y": -0.2}}"#,
            r#"{"puck_at": {"x": "left", "y": 0.5}}"#,
            r#"{"puck_at": {"x": 0.5}}"#,
            r#"{"puck_at": [0.5, 0.5]}"#,
        ] {
            let p = Prefs::from_json(bad);
            assert_eq!(p.canvas, CanvasSize::DEFAULT, "{bad}");
            assert!(p.page_turn, "{bad}");
            assert!(p.page_spread, "{bad}");
            assert_eq!(p.puck_at, PuckPlace::CORNER, "{bad}");
        }
        // Settings from the page strip's days still load: its `pages` flag is ignored.
        let strip = Prefs::from_json(r#"{"pages": false, "puck": false}"#);
        assert!(!strip.puck);
        assert!(strip.page_turn);
        assert!(!strip.to_json().contains("\"pages\""));
        // Settings from before the puck moved keep it in the corner; a place is read back.
        let old = Prefs::from_json(r#"{"puck": true}"#);
        assert_eq!(old.puck_at, PuckPlace::CORNER);
        let moved = Prefs::from_json(r#"{"puck_at": {"x": 0, "y": 0.75}}"#);
        assert_eq!(moved.puck_at, PuckPlace { x: 0.0, y: 0.75 });
        assert_eq!(p.puck_at, PuckPlace::CORNER);
        let ink = p.brushes[BrushKind::Ink.index()];
        assert_eq!(ink.size, crate::model::MAX_BRUSH_SIZE);
        assert_eq!(ink.dynamics.pressure, PressureDrives::Size);
        assert!(!ink.taper);
        assert_eq!(
            p.brushes[BrushKind::Pencil.index()],
            BrushSettings::default_for(BrushKind::Pencil)
        );
    }

    #[test]
    fn a_brushs_taper_length_is_kept_and_settings_without_one_read_as_2_5() {
        let length = |json: &str, kind: BrushKind| brush(json, kind).dynamics.taper_length.sizes();
        // Settings saved before the length: every brush has the length every taper had.
        let old = r#"{"brush_rev": 3, "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.6, "pressure": "size", "tilt": false, "taper": true}}}"#;
        for kind in BrushKind::ALL {
            assert_eq!(length(old, kind), 2.5, "{kind:?}");
        }
        assert!(brush(old, BrushKind::Ink).taper);
        assert_eq!(
            Prefs::default()
                .to_json()
                .matches(r#""taper_length":2.5"#)
                .count(),
            5
        );
        // Each brush's own, written in brush sizes and read back, with the old migrations
        // leaving it alone.
        let own = r#"{"brushes": {"ink": {"taper_length": 6}, "pencil": {"taper_length": 1},
                                  "marker": {"taper_length": 3.5, "pressure": "size", "opacity": 0.5},
                                  "airbrush": {"taper_length": 8, "pressure": "opacity"}}}"#;
        assert_eq!(length(own, BrushKind::Ink), 6.0);
        assert_eq!(length(own, BrushKind::Pencil), 1.0);
        assert_eq!(length(own, BrushKind::Marker), 3.5);
        assert_eq!(length(own, BrushKind::Airbrush), 8.0);
        assert_eq!(length(own, BrushKind::Eraser), 2.5);
        let prefs = Prefs::from_json(own);
        assert_eq!(Prefs::from_json(&prefs.to_json()), prefs);
        // Out of range is clamped, between two steps is the nearest one, anything but a number
        // keeps the default.
        for (text, want) in [
            ("0", 1.0),
            ("-3", 1.0),
            ("0.9", 1.0),
            ("8.4", 8.0),
            ("1e9", 8.0),
            ("4.2", 4.0),
            ("4.3", 4.5),
            ("\"long\"", 2.5),
            ("null", 2.5),
            ("true", 2.5),
            ("[3]", 2.5),
        ] {
            let json = format!(r#"{{"brushes": {{"ink": {{"taper_length": {text}}}}}}}"#);
            assert_eq!(length(&json, BrushKind::Ink), want, "{text}");
        }
    }

    #[test]
    fn the_curves_top_is_kept_and_settings_without_one_read_as_the_whole_range() {
        // Settings saved before the curve had a top: the curve they were saved with.
        let old = Prefs::from_json(r#"{"pressure": {"firmness": 0.75, "min": 0.1}}"#);
        assert_eq!(old.curve, PressureCurve::new(0.75, 0.1));
        assert_eq!(old.curve.top, 1.0);
        assert_eq!(Prefs::from_json("{}").curve.top, 1.0);
        // It is written with the curve, and read back.
        let json = Prefs::default().to_json();
        assert!(
            json.contains(r#""pressure":{"firmness":0.5,"min":0.0,"top":1.0}"#),
            "{json}"
        );
        let fitted = Prefs {
            curve: PressureCurve::new(0.813, 0.0).with_top(0.628),
            ..Prefs::default()
        };
        let json = fitted.to_json();
        assert!(json.contains(r#""top":0.628"#), "{json}");
        assert_eq!(Prefs::from_json(&json), fitted);
        // A top on its own keeps the rest of the curve at its default.
        let only = Prefs::from_json(r#"{"pressure": {"top": 0.5}}"#);
        assert_eq!(only.curve, PressureCurve::default().with_top(0.5));
        // Out of range is clamped, anything else than a number is the whole range.
        let top = |json: &str| Prefs::from_json(json).curve.top;
        assert_eq!(
            top(r#"{"pressure": {"top": 0.05}}"#),
            crate::feel::MIN_TOP_PRESSURE
        );
        assert_eq!(top(r#"{"pressure": {"top": 4}}"#), 1.0);
        assert_eq!(top(r#"{"pressure": {"top": "high"}}"#), 1.0);
        assert_eq!(top(r#"{"pressure": {"top": null}}"#), 1.0);
        // A curve fitted to a hand is on the grid the settings keep: it comes back as it was.
        let mut hand = crate::feel::HandPressures::new();
        for i in 0..400u16 {
            hand.add(0.15 + 0.4 * f32::from(i) / 399.0);
        }
        let curve = PressureCurve::fitted(&hand, 0.05).unwrap();
        assert!(curve.top < 1.0 && curve.firmness > 0.5, "{curve:?}");
        let saved = Prefs {
            curve,
            ..Prefs::default()
        };
        assert_eq!(Prefs::from_json(&saved.to_json()).curve, curve);
    }

    #[test]
    fn classic_smoothing_is_kept_per_brush_and_settings_without_it_read_as_off() {
        // Settings saved before the averaging stabilizer: every brush draws with it.
        let old = Prefs::from_json(
            r#"{"brush_rev": 3, "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.6, "pressure": "size", "tilt": false, "taper": true}}}"#,
        );
        let ink = old.brushes[BrushKind::Ink.index()];
        assert!(!ink.classic_smoothing);
        // The smoothing they chose stays; nothing is migrated (the revision is the same).
        assert_eq!(ink.smoothing, 0.6);
        assert_eq!(BRUSH_REV, 3);
        assert!(
            Prefs::default()
                .brushes
                .iter()
                .all(|b| !b.classic_smoothing)
        );
        // It is written with each brush and read back, for that brush alone.
        let json = Prefs::default().to_json();
        assert_eq!(
            json.matches(r#""classic_smoothing":false"#).count(),
            5,
            "{json}"
        );
        let mut chosen = Prefs::default();
        chosen.brushes[BrushKind::Pencil.index()].classic_smoothing = true;
        let json = chosen.to_json();
        assert_eq!(
            json.matches(r#""classic_smoothing":true"#).count(),
            1,
            "{json}"
        );
        let read = Prefs::from_json(&json);
        assert_eq!(read, chosen);
        assert!(read.brushes[BrushKind::Pencil.index()].classic_smoothing);
        assert!(!read.brushes[BrushKind::Ink.index()].classic_smoothing);
        // Anything else than a boolean keeps the default.
        for odd in ["1", "\"yes\"", "null", "[true]"] {
            let json = format!(r#"{{"brushes": {{"pencil": {{"classic_smoothing": {odd}}}}}}}"#);
            assert!(
                !Prefs::from_json(&json).brushes[BrushKind::Pencil.index()].classic_smoothing,
                "{odd}"
            );
        }
    }

    fn pencil(json: &str) -> BrushSettings {
        Prefs::from_json(json).brushes[BrushKind::Pencil.index()]
    }

    #[test]
    fn old_pencil_defaults_are_migrated_once() {
        // Saved before brush revision 2 (no `brush_rev`): the old defaults become the new.
        let old = r#"{"brushes": {"pencil": {"size": 4, "opacity": 0.9, "smoothing": 0.3, "pressure": "both", "tilt": true, "taper": false},
                      "ink": {"size": 6, "opacity": 0.9, "smoothing": 0.2, "pressure": "size", "tilt": true, "taper": true}}}"#;
        let p = pencil(old);
        assert_eq!(p.opacity, 1.0);
        assert!(!p.dynamics.tilt);
        // What else was saved stays.
        assert_eq!(p.size, 4.0);
        assert_eq!(p.smoothing, 0.3);
        assert_eq!(p.dynamics.pressure, PressureDrives::Both);
        assert!(!p.taper);
        // Only the pencil: the ink keeps its 0.9 and its tilt shading.
        let ink = Prefs::from_json(old).brushes[BrushKind::Ink.index()];
        assert_eq!(ink.opacity, 0.9);
        assert!(ink.dynamics.tilt);
        // What pressure drives stays as saved, even a non-default value.
        let opacity = pencil(
            r#"{"brushes": {"pencil": {"opacity": 0.9, "pressure": "opacity", "tilt": true}}}"#,
        );
        assert_eq!(opacity.dynamics.pressure, PressureDrives::Opacity);
        assert_eq!(opacity.opacity, 1.0);
        // A malformed revision counts as the first.
        for rev in ["\"two\"", "0", "-1", "1.5", "null"] {
            let json = format!(
                r#"{{"brush_rev": {rev}, "brushes": {{"pencil": {{"opacity": 0.9, "tilt": true}}}}}}"#
            );
            let p = pencil(&json);
            assert_eq!((p.opacity, p.dynamics.tilt), (1.0, false), "{rev}");
        }
        // The curve is left alone.
        let curved = Prefs::from_json(
            r#"{"pressure": {"firmness": 0.1, "min": 0.2}, "brushes": {"pencil": {"opacity": 0.9}}}"#,
        );
        assert_eq!(curved.curve, PressureCurve::new(0.1, 0.2));
    }

    #[test]
    fn a_pencil_value_the_user_chose_is_kept() {
        // An opacity the user changed, before revision 2.
        let p = pencil(r#"{"brushes": {"pencil": {"opacity": 0.6, "tilt": false}}}"#);
        assert_eq!(p.opacity, 0.6);
        assert!(!p.dynamics.tilt);
        // Saved at revision 2: 0.9 and tilt shading are the user's choice.
        let p =
            pencil(r#"{"brush_rev": 2, "brushes": {"pencil": {"opacity": 0.9, "tilt": true}}}"#);
        assert_eq!(p.opacity, 0.9);
        assert!(p.dynamics.tilt);
        // And after a round trip.
        let mut prefs = Prefs::default();
        prefs.brushes[BrushKind::Pencil.index()].opacity = 0.9;
        prefs.brushes[BrushKind::Pencil.index()].dynamics.tilt = true;
        assert_eq!(Prefs::from_json(&prefs.to_json()), prefs);
    }

    #[test]
    fn the_brush_revision_is_always_written() {
        let json = Prefs::default().to_json();
        assert!(json.contains("\"brush_rev\":3"), "{json}");
        let old = Prefs::from_json(r#"{"brushes": {"pencil": {"opacity": 0.9, "tilt": true}}}"#);
        let json = old.to_json();
        assert!(json.contains("\"brush_rev\":3"), "{json}");
        assert_eq!(Prefs::from_json(&json), old);
        // A migrated marker is written back as it now is, and read back unchanged.
        let old = Prefs::from_json(
            r#"{"brush_rev": 2, "brushes": {"marker": {"pressure": "size", "opacity": 0.5}}}"#,
        );
        assert_eq!(Prefs::from_json(&old.to_json()), old);
    }

    fn brush(json: &str, kind: BrushKind) -> BrushSettings {
        Prefs::from_json(json).brushes[kind.index()]
    }

    #[test]
    fn old_marker_and_airbrush_defaults_are_migrated_once() {
        let old = r#"{"brush_rev": 2, "brushes": {
            "marker": {"size": 24, "opacity": 0.5, "smoothing": 0.2, "pressure": "size", "tilt": false, "taper": false},
            "airbrush": {"pressure": "opacity", "opacity": 0.6}}}"#;
        let marker = brush(old, BrushKind::Marker);
        assert_eq!(marker.dynamics.pressure, PressureDrives::Size);
        assert_eq!(marker.opacity, MIGRATED_MARKER_OPACITY);
        assert_eq!(marker.opacity, 0.8);
        // What else was saved stays.
        assert_eq!(marker.size, 24.0);
        assert_eq!(marker.smoothing, 0.2);
        assert!(!marker.dynamics.tilt);
        assert!(!marker.taper);
        let airbrush = brush(old, BrushKind::Airbrush);
        assert_eq!(airbrush.dynamics.pressure, MIGRATED_AIRBRUSH_DRIVES);
        assert_eq!(airbrush.dynamics.pressure, PressureDrives::Both);
        assert_eq!(airbrush.opacity, 0.6);
        // Once: written as revision 3, a later read keeps whatever the user sets after.
        let mut prefs = Prefs::from_json(old);
        prefs.brushes[BrushKind::Marker.index()].dynamics.pressure = PressureDrives::Size;
        prefs.brushes[BrushKind::Marker.index()].opacity = 0.5;
        assert_eq!(Prefs::from_json(&prefs.to_json()), prefs);
        // The curve is left alone.
        let curved = Prefs::from_json(
            r#"{"brush_rev": 2, "pressure": {"firmness": 0.3, "min": 0.1},
                "brushes": {"marker": {"pressure": "size"}}}"#,
        );
        assert_eq!(curved.curve, PressureCurve::new(0.3, 0.1));
    }

    #[test]
    fn a_marker_or_airbrush_value_the_user_chose_is_kept() {
        let marker = brush(
            r#"{"brush_rev": 2, "brushes": {"marker": {"pressure": "opacity", "opacity": 0.3}}}"#,
            BrushKind::Marker,
        );
        assert_eq!(marker.dynamics.pressure, PressureDrives::Opacity);
        assert_eq!(marker.opacity, 0.3);
        // A marker whose pressure was set to drive its opacity keeps its 50 %: the user chose
        // the pair.
        for drives in ["opacity", "both"] {
            let marker = brush(
                &format!(
                    r#"{{"brush_rev": 2, "brushes": {{"marker": {{"pressure": "{drives}", "opacity": 0.5}}}}}}"#
                ),
                BrushKind::Marker,
            );
            assert_eq!(marker.opacity, 0.5, "{drives}");
            assert_eq!(marker.dynamics.pressure.as_str(), drives);
        }
        let airbrush = brush(
            r#"{"brush_rev": 2, "brushes": {"airbrush": {"pressure": "size"}}}"#,
            BrushKind::Airbrush,
        );
        assert_eq!(airbrush.dynamics.pressure, PressureDrives::Size);
        // Saved at revision 3: Size and 0.5 are the user's choice.
        let marker = brush(
            r#"{"brush_rev": 3, "brushes": {"marker": {"pressure": "size", "opacity": 0.5}}}"#,
            BrushKind::Marker,
        );
        assert_eq!(marker.dynamics.pressure, PressureDrives::Size);
        assert_eq!(marker.opacity, 0.5);
        let airbrush = brush(
            r#"{"brush_rev": 3, "brushes": {"airbrush": {"pressure": "opacity"}}}"#,
            BrushKind::Airbrush,
        );
        assert_eq!(airbrush.dynamics.pressure, PressureDrives::Opacity);
    }

    #[test]
    fn settings_without_a_revision_get_both_migrations() {
        let old = r#"{"brushes": {
            "pencil": {"opacity": 0.9, "tilt": true},
            "marker": {"size": 30, "opacity": 0.5, "pressure": "size"},
            "airbrush": {"pressure": "opacity"}}}"#;
        let pencil = brush(old, BrushKind::Pencil);
        assert_eq!((pencil.opacity, pencil.dynamics.tilt), (1.0, false));
        let marker = brush(old, BrushKind::Marker);
        assert_eq!(
            (marker.dynamics.pressure, marker.opacity, marker.size),
            (PressureDrives::Size, 0.8, 30.0)
        );
        assert_eq!(
            brush(old, BrushKind::Airbrush).dynamics.pressure,
            PressureDrives::Both
        );
    }

    #[test]
    fn the_pencil_ink_and_eraser_keep_what_pressure_drives() {
        for kind in [BrushKind::Pencil, BrushKind::Ink, BrushKind::Eraser] {
            for expected in PressureDrives::ALL {
                let json = format!(
                    r#"{{"brush_rev": 2, "brushes": {{"{}": {{"pressure": "{}", "opacity": 0.5}}}}}}"#,
                    kind.as_str(),
                    expected.as_str()
                );
                let s = brush(&json, kind);
                assert_eq!(s.dynamics.pressure, expected, "{json}");
                assert_eq!(s.opacity, 0.5, "{json}");
            }
        }
    }
}
