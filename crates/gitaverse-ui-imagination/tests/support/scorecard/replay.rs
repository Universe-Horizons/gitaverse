//! Replaying stored strokes as pen input: each stroke's points go through
//! `Editor::begin_stroke`, `extend_stroke` and `end_stroke` again, one sample every
//! [`Replay::interval`], with the stroke's own brush, size, opacity, colour and dynamics. What
//! the editor commits is what the engine stores for that input today: after the pressure
//! curve, the stabilizer (the averaging one, or classic smoothing with
//! [`Replay::classic_smoothing`]), the minimum point distance and the quantization.
//!
//! The view is the one the MCP server draws at (`gitaverse-imagination-mcp`'s `editor_for`):
//! unrotated, a canvas pixel [`Replay::zoom`] view pixels wide. The stabilizer and the minimum
//! point distance work in view pixels, so the zoom is part of the input.

use std::time::{Duration, Instant};

use gitaverse_ui_imagination::editor::{BrushSettings, Editor, StrokeRefused, Tool, dim};
use gitaverse_ui_imagination::feel::{ONE_EURO_SHARE, PressureCurve};
use gitaverse_ui_imagination::format::format_number;
use gitaverse_ui_imagination::model::{Notebook, Stroke, TaperLength};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::transform::ViewTransform;

use super::is_pen_stroke;

/// The pause between two strokes on the replay's clock.
const STROKE_GAP: Duration = Duration::from_millis(400);

/// How strokes are replayed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Replay {
    /// The smoothing of every brush, 0 to 1 (the side panel shows it as 0 to 100).
    pub(crate) smoothing: f32,
    /// Every brush's "Classic smoothing": the stabilizer as it was before the averaging one.
    pub(crate) classic_smoothing: bool,
    /// How long every tapered stroke's ends are on the replay (`None`: each stroke's own, which
    /// the editor keeps). The replay draws the strokes again with it, so it is what the
    /// stored strokes record; the scorecard's measures do not read the taper.
    pub(crate) taper_length: Option<TaperLength>,
    /// The pen pressure curve.
    pub(crate) curve: PressureCurve,
    /// View pixels per canvas pixel.
    pub(crate) zoom: f32,
    /// The time from one sample to the next.
    pub(crate) interval: Duration,
}

impl Default for Replay {
    /// The app's defaults: smoothing 20 with the averaging stabilizer, the linear curve,
    /// 100 %, a pen at 200 samples a second.
    fn default() -> Self {
        Self {
            smoothing: ONE_EURO_SHARE,
            classic_smoothing: false,
            taper_length: None,
            curve: PressureCurve::default(),
            zoom: 1.0,
            interval: Duration::from_millis(5),
        }
    }
}

impl Replay {
    /// `notebook` with every pen stroke replaced by what the editor stores when the stroke's
    /// points are drawn again. Pages, layers, fills and strokes without a point stay as they
    /// are, so the strokes keep their numbers.
    ///
    /// # Errors
    ///
    /// A message when the editor refuses a stroke or does not commit exactly one.
    pub(crate) fn run(&self, notebook: &Notebook) -> Result<Notebook, String> {
        let canvas = (dim(notebook.width()), dim(notebook.height()));
        // Every stroke is drawn on a blank page of the drawing's size: what the editor stores
        // does not depend on the layer it is drawn on.
        let mut editor = Editor::new(Notebook::new(notebook.width(), notebook.height()), canvas);
        editor.view = ViewTransform {
            zoom: self.zoom,
            rotation: 0.0,
            pan: (0.0, 0.0),
            canvas,
            view: (canvas.0 * self.zoom, canvas.1 * self.zoom),
        };
        editor.set_pressure_curve(self.curve);
        let mut clock = Instant::now();
        let mut out = notebook.clone();
        for stroke in out
            .pages
            .iter_mut()
            .flat_map(|page| &mut page.drawing.layers)
            .flat_map(|layer| &mut layer.strokes)
            .filter(|stroke| is_pen_stroke(stroke))
        {
            *stroke = self.draw(&mut editor, stroke, &mut clock)?;
        }
        Ok(out)
    }

    /// Draws `stroke`'s points again, the first at `clock` (left a pause after the last), and
    /// returns what the editor committed.
    fn draw(
        &self,
        editor: &mut Editor,
        stroke: &Stroke,
        clock: &mut Instant,
    ) -> Result<Stroke, String> {
        let mut dynamics = stroke.dynamics();
        if let Some(length) = self.taper_length.filter(|_| dynamics.taper) {
            dynamics.taper_length = length;
        }
        editor.set_tool(Tool::Brush(stroke.brush));
        let mut presets = editor.brush_presets();
        presets[stroke.brush.index()] = BrushSettings {
            size: stroke.size,
            opacity: stroke.opacity,
            smoothing: self.smoothing,
            dynamics,
            taper: dynamics.taper,
            classic_smoothing: self.classic_smoothing,
        };
        editor.set_brush_presets(presets);
        editor.set_rgb(stroke.color);
        let before = committed(editor).len();
        for (i, p) in stroke.points.iter().enumerate() {
            let pen = PenSample {
                pressure: p.pressure,
                tilt: p.tilt,
            };
            if i == 0 {
                editor
                    .begin_stroke((p.x, p.y), pen, *clock)
                    .map_err(|refused| match refused {
                        StrokeRefused::LayerHidden => "the replay's layer is hidden",
                        StrokeRefused::LayerLocked => "the replay's layer is locked",
                        StrokeRefused::NotABrush => "the replay's tool is not a brush",
                    })?;
            } else {
                *clock += self.interval;
                editor.extend_stroke((p.x, p.y), pen, *clock);
            }
        }
        editor.end_stroke();
        *clock += STROKE_GAP;
        match committed(editor).get(before..) {
            Some([one]) => Ok(one.clone()),
            other => Err(format!(
                "a stroke of {} points was committed as {} strokes",
                stroke.points.len(),
                other.map_or(0, <[Stroke]>::len)
            )),
        }
    }

    /// The settings in words, for the scorecard's heading.
    pub(crate) fn describe(&self) -> String {
        let curve = if self.curve.is_identity() {
            "linear".to_owned()
        } else {
            format!("gamma {}", format_number(self.curve.gamma(), 3))
        };
        // The top is named only when it is not the pen's whole range.
        let top = if self.curve.top < 1.0 {
            format!(", full pressure at {}", format_number(self.curve.top, 3))
        } else {
            String::new()
        };
        // The stabilizer is named only when it is not the default one.
        let classic = if self.classic_smoothing {
            " with classic smoothing"
        } else {
            ""
        };
        // The taper length is named only when it was set.
        let taper = self.taper_length.map_or_else(String::new, |length| {
            format!(", tapers {} sizes long", format_number(length.sizes(), 1))
        });
        format!(
            "smoothing {}{classic}{taper}, pressure curve {curve} (firmness {}, minimum {}{top}), zoom \
             {}, {} ms between samples",
            format_number(self.smoothing * 100.0, 2),
            format_number(self.curve.firmness, 3),
            format_number(self.curve.min, 3),
            format_number(self.zoom, 3),
            self.interval.as_secs_f64() * 1000.0,
        )
    }
}

/// The strokes of the editor's active layer.
fn committed(editor: &Editor) -> &[Stroke] {
    editor
        .drawing()
        .layers
        .get(editor.active())
        .map_or(&[], |layer| layer.strokes.as_slice())
}
