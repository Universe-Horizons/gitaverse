//! Imagination's settings that follow the user rather than a drawing: the pen pressure curve,
//! whether the navigation puck shows and where it sits, the brush presets (each brush's size,
//! opacity, smoothing and dynamics, restored when the brush is chosen again, in every drawing),
//! the canvas size of the last new drawing, whether changing pages is animated and whether the
//! pages before and after the current one show beside it (the page spread).
//!
//! They are kept in the app settings as one JSON object, the `ui.imagination` setting, read and
//! written through the view model's
//! [`ImaginationPrefs`](gitaverse_ui_model::imagination::ImaginationPrefs) contract:
//!
//! ```json
//! {"pressure": {"firmness": 0.5, "min": 0}, "puck": true, "puck_at": {"x": 1, "y": 1},
//!  "canvas": {"width": 2560, "height": 1600}, "page_turn": true, "page_spread": true,
//!  "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.2, "pressure": "size", "tilt": false, "taper": true}, ...}}
//! ```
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
use crate::model::{BrushKind, CanvasSize, PressureDrives};
use crate::navigation::PuckPlace;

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
            );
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
                }),
            );
        }
        json!({
            "pressure": {"firmness": round(self.curve.firmness), "min": round(self.curve.min)},
            "puck": self.puck,
            "puck_at": {"x": round(self.puck_at.x), "y": round(self.puck_at.y)},
            "canvas": {"width": self.canvas.width, "height": self.canvas.height},
            "page_turn": self.page_turn,
            "page_spread": self.page_spread,
            "brushes": brushes,
        })
        .to_string()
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
            curve: PressureCurve::new(0.8, 0.15),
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
        let json = p.to_json();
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
}
