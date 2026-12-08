//! The popovers over the canvas: **Pen** (the pressure curve: soft to firm, a minimum width,
//! "Fit to my hand", and a live preview of the curve and of a stroke with the current brush),
//! **View** (the navigation puck, the page-turn animation, the page spread) and the **zoom
//! menu** (Fit, 50 %, 100 %, 200 %).
//!
//! "Fit to my hand", beside Reset at the popover's foot, sets the curve from how the hand
//! pressed in this session ([`PressureCurve::fitted`] over the pen input's
//! [`HandPressures`](crate::feel::HandPressures)): it is greyed, with a line above it that
//! says how much was measured, until enough was drawn with a pen. A fit may lower the curve's
//! top, the pen pressure that counts as full pressure; a line under the sliders says where it
//! is while it is below the pen's whole range, and Reset brings the whole range back with the
//! linear curve.
//!
//! The Pen popover is as high as what it holds and never higher than the canvas less its
//! margin. In a canvas lower than that (a small window) its body scrolls between the title
//! and the foot, which stay in sight: the line about the hand and the two actions are never
//! cut off.
//!
//! The Pen popover also tells whether the pen's pressure arrives: the live reading (raw and
//! after the curve), a test strip to press on, a sparkline and a line about the last stroke
//! (its events, how long it took, its events per second, and whether the pen's pressures came
//! in fine steps or in 256 steps only), and a hint when no pressure arrived, the pressure
//! barely moved, too few pen events arrived or the minimum width holds the pressure up. That
//! is what tells a broken pen pipeline (simulated or frozen pressure, a slow event stream, an
//! 8-bit reading) from a brush or a setting.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "preview sizes are small positive values"
)]

use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    RenderImage, Role, StatefulInteractiveElement as _, Styled as _, Window, div, img, px,
};
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Rect, Stroke as Line, Transform};

use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, eyebrow, labelled, scroll_area, static_text, tooltip,
};

use super::canvas::{rgba8, straight_image};
use super::{ImaginationView, Mode, Popover, Slider};
use crate::feel::{FIT_MIN_SAMPLES, PressureCurve};
use crate::keys::Command;
use crate::model::{BrushKind, Rgb8, Stroke, StrokePoint};
use crate::navigation::{PuckPlace, ZOOM_PRESETS};
use crate::pressure::diag::{PressureSteps, SampleKind, StrokeStats};

/// The pen popover's width.
const POPOVER_WIDTH: f32 = 300.0;
/// The preview's size (logical pixels): the curve on the left, a stroke on the right.
const PREVIEW: (f32, f32) = (276.0, 92.0);
/// The pressure test strip's size (logical pixels).
const STRIP: (f32, f32) = (220.0, 40.0);
/// The last-stroke sparkline's size (logical pixels).
const SPARK: (f32, f32) = (276.0, 36.0);
/// A hardware reading older than this is "no pen sample" (the pen went away).
const LIVE_FRESH: Duration = Duration::from_secs(2);
/// A pressure range narrower than this makes the hint show.
const NARROW: f32 = 0.15;
/// A pen stroke with fewer events a second than this makes the "few pen events" hint show.
const FEW_EVENTS_RATE: f32 = 100.0;
/// The "few pen events" hint needs at least this many events...
const FEW_EVENTS_MIN_EVENTS: u32 = 20;
/// ...over at least this long.
const FEW_EVENTS_MIN_TIME: Duration = Duration::from_millis(250);
/// A minimum width from this up makes the "minimum width" hint show.
const HIGH_MIN: f32 = 0.25;
/// The tooltip of "Fit to my hand" while it can act.
const FIT_TITLE: &str = "Set the curve from how you pressed in this session: your usual \
                         pressure draws at half, your firmest at full";

/// The pressure test strip: a press in progress, its peak, and the last press's peak.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PenStrip {
    /// The pointer is down on the strip.
    pub(crate) pressed: bool,
    /// The newest raw pressure read while pressed (before the curve).
    pub(crate) raw: Option<f32>,
    /// The highest raw pressure of the current press, or of the last one.
    pub(crate) peak: Option<f32>,
}

impl PenStrip {
    fn press(&mut self) {
        *self = Self {
            pressed: true,
            raw: None,
            peak: None,
        };
    }

    fn release(&mut self) {
        self.pressed = false;
    }

    /// Takes a reading while pressed.
    fn feed(&mut self, raw: f32) {
        self.raw = Some(raw);
        self.peak = Some(self.peak.map_or(raw, |p| p.max(raw)));
    }
}

/// The "Last stroke" line: what the last stroke's pointer events got, and, for a stroke long
/// enough to time ([`StrokeStats::rate`]), how long it took and its events per second. The
/// pressures are the ones before the pressure curve. It ends by saying how the pen's pressures
/// were stepped, when the stroke can tell ([`StrokeStats::pressure_steps`]): `, in fine steps`
/// or `, in 256 steps only`.
#[must_use]
pub fn last_stroke_text(stats: &StrokeStats) -> String {
    let (events, Some(lo), Some(hi)) = (stats.events, stats.pressure_min, stats.pressure_max)
    else {
        return "Last stroke: none yet".to_owned();
    };
    if events == 0 {
        return "Last stroke: none yet".to_owned();
    }
    let counts = format!(
        "{} pen, {} filled, {} simulated; pressure {lo:.2}\u{2013}{hi:.2} before the curve{}",
        stats.hardware,
        stats.filled,
        stats.simulated,
        steps_text(stats.pressure_steps())
    );
    match (stats.duration(), stats.rate()) {
        (Some(d), Some(rate)) => format!(
            "Last stroke: {events} events in {:.2} s ({rate:.0} a second): {counts}",
            d.as_secs_f32()
        ),
        _ => format!("Last stroke: {events} events: {counts}"),
    }
}

/// How the "Last stroke" line ends: whether the stroke's pen pressures came in fine steps or
/// on the 256-step grid only (an 8-bit reading), and nothing when the stroke cannot tell.
#[must_use]
pub fn steps_text(steps: Option<PressureSteps>) -> &'static str {
    match steps {
        Some(PressureSteps::Fine) => ", in fine steps",
        Some(PressureSteps::Coarse) => ", in 256 steps only",
        None => "",
    }
}

/// The hint under the last-stroke line, the first that applies:
///
/// 1. a tablet was seen, a pen was near when the stroke began, and no event of the stroke got
///    pen pressure (all simulated);
/// 2. the same, and the stroke had simulated events, or a pressure range under 0.15;
/// 3. the same, and the stroke got pen samples at under 100 events a second while the pen
///    moved (over at least 20 events and 0.25 s);
/// 4. with any pointer, the curve's minimum width is 25 % or more.
///
/// `tablet_seen` is [`crate::pressure::PenInput::tablet_seen`]: a pen was seen in this session,
/// even if none is near now (the popover opened with a mouse). A stroke drawn with a mouse or a
/// trackpad ([`StrokeStats::pen_near`] false) gets no pen hint.
#[must_use]
pub fn pressure_hint(
    stats: &StrokeStats,
    tablet_seen: bool,
    curve: PressureCurve,
) -> Option<String> {
    if tablet_seen
        && stats.pen_near
        && stats.events > 0
        && let (Some(lo), Some(hi)) = (stats.pressure_min, stats.pressure_max)
    {
        if stats.hardware == 0 && stats.filled == 0 {
            return Some(
                "No pen pressure reached the last stroke: the pen moved the pointer like a \
                 mouse. Check that the Wacom driver is installed and running."
                    .to_owned(),
            );
        }
        if stats.simulated > 0 || hi - lo < NARROW {
            return Some(
                "Pressure barely changed. Check the Wacom driver and its Tip Feel".to_owned(),
            );
        }
        if stats.hardware > 0
            && stats.events >= FEW_EVENTS_MIN_EVENTS
            && stats.duration().is_some_and(|d| d >= FEW_EVENTS_MIN_TIME)
            && let Some(rate) = stats.rate()
            && rate < FEW_EVENTS_RATE
        {
            return Some(format!(
                "Few pen events reached the last stroke ({rate:.0} a second). Check the \
                 tablet's connection and driver."
            ));
        }
    }
    (curve.min >= HIGH_MIN).then(|| {
        format!(
            "Minimum width is {:.0}%: every touch draws at least that wide and dark. Lower it \
             or press Reset.",
            curve.min * 100.0
        )
    })
}

/// The line above "Fit to my hand": how much of the hand was measured in this session.
/// `samples` is how many pen pressures the session's strokes gave
/// ([`HandPressures::len`](crate::feel::HandPressures::len)), and `fitted` whether the curve
/// in use is the one they fit.
///
/// With fewer than [`FIT_MIN_SAMPLES`] it says what is missing (the button is greyed, and this
/// is its tooltip); a mouse or a trackpad never adds any.
#[must_use]
pub fn fit_text(samples: usize, fitted: bool) -> String {
    if samples == 0 {
        "Draw a few words with the pen first.".to_owned()
    } else if samples < FIT_MIN_SAMPLES {
        format!("Draw a few words more: {samples} of {FIT_MIN_SAMPLES} pen samples so far.")
    } else if fitted {
        format!("Fitted to {samples} pen samples of this session.")
    } else {
        format!("Ready: {samples} pen samples of this session.")
    }
}

/// The line under the sliders while the curve's top is below the pen's whole range: the share
/// of the pen's range that already draws at full pressure. `None` at the whole range.
#[must_use]
pub fn top_text(curve: PressureCurve) -> Option<String> {
    (curve.top < 1.0).then(|| {
        format!(
            "Full pressure at {:.0}% of the pen's range",
            curve.top * 100.0
        )
    })
}

/// The live readout: the raw pressure and what it is after the curve.
fn live_text(raw: Option<f32>, curve: PressureCurve) -> String {
    raw.map_or_else(
        || "no pen sample".to_owned(),
        |r| format!("pressure {r:.2} \u{2192} {:.2} after curve", curve.apply(r)),
    )
}

/// The strip's peak line.
fn peak_text(strip: &PenStrip) -> String {
    match strip.peak {
        Some(p) if strip.pressed => format!("Test press peak: {p:.2} (pressing)"),
        Some(p) => format!("Test press peak: {p:.2}"),
        None => "Test press peak: none yet".to_owned(),
    }
}

/// The sparkline of one stroke's pressures (before the curve), `scale` device pixels per
/// logical pixel: the line of the pressures, and a dot where a value was filled in (accent) or
/// simulated (`warn`).
fn pressure_sparkline(
    stats: &StrokeStats,
    ink: [u8; 4],
    accent: [u8; 4],
    warn: [u8; 4],
    scale: f32,
) -> Option<Pixmap> {
    let (w, h) = (
        (SPARK.0 * scale).round() as u32,
        (SPARK.1 * scale).round() as u32,
    );
    let mut out = Pixmap::new(w, h)?;
    let s = scale;
    let pad = 4.0;
    let (x0, x1) = (pad * s, (SPARK.0 - pad) * s);
    let y_of = |p: f32| (pad + (1.0 - p.clamp(0.0, 1.0)) * (SPARK.1 - 2.0 * pad)) * s;
    let mut rule = Paint::default();
    rule.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 50));
    rule.anti_alias = true;
    for level in [0.0, 1.0] {
        let mut b = PathBuilder::new();
        b.move_to(x0, y_of(level));
        b.line_to(x1, y_of(level));
        if let Some(path) = b.finish() {
            out.stroke_path(
                &path,
                &rule,
                &Line {
                    width: s,
                    ..Line::default()
                },
                Transform::identity(),
                None,
            );
        }
    }
    let n = stats.samples.len();
    let x_of = |i: usize| x0 + (x1 - x0) * i as f32 / (n.max(2) - 1) as f32;
    let mut line = PathBuilder::new();
    for (i, (p, _)) in stats.samples.iter().enumerate() {
        if i == 0 {
            line.move_to(x_of(i), y_of(*p));
        } else {
            line.line_to(x_of(i), y_of(*p));
        }
    }
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 200));
    paint.anti_alias = true;
    if n >= 2
        && let Some(path) = line.finish()
    {
        out.stroke_path(
            &path,
            &paint,
            &Line {
                width: 1.5 * s,
                ..Line::default()
            },
            Transform::identity(),
            None,
        );
    }
    for (i, (p, kind)) in stats.samples.iter().enumerate() {
        let c = match kind {
            SampleKind::Hardware => continue,
            SampleKind::Filled => accent,
            SampleKind::Simulated => warn,
        };
        let mut dot = Paint::default();
        dot.set_color(Color::from_rgba8(c[0], c[1], c[2], 255));
        dot.anti_alias = true;
        if let Some(path) = PathBuilder::from_circle(x_of(i), y_of(*p), 2.4 * s) {
            out.fill_path(
                &path,
                &dot,
                tiny_skia::FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
    Some(out)
}

/// The pressure preview: the curve's graph and a stroke drawn with `brush` whose pressure goes
/// from nothing to full and back (and whose tilt leans when the brush shades with tilt), at
/// `scale` device pixels per logical pixel.
#[expect(
    clippy::too_many_arguments,
    reason = "the inputs of one picture, each from a different owner"
)]
pub(crate) fn pressure_preview(
    curve: PressureCurve,
    brush: BrushKind,
    settings: crate::editor::BrushSettings,
    color: Rgb8,
    paper: Rgb8,
    ink: [u8; 4],
    accent: [u8; 4],
    scale: f32,
) -> Option<Pixmap> {
    let (w, h) = (
        (PREVIEW.0 * scale).round() as u32,
        (PREVIEW.1 * scale).round() as u32,
    );
    let mut out = Pixmap::new(w, h)?;
    let s = scale;
    // The graph: a square with the linear diagonal and the curve.
    let side = PREVIEW.1 - 12.0;
    let (gx, gy) = (6.0, 6.0);
    let mut frame = Paint::default();
    frame.set_color(Color::from_rgba8(ink[0], ink[1], ink[2], 60));
    frame.anti_alias = true;
    let rect = Rect::from_xywh(gx * s, gy * s, side * s, side * s)?;
    out.stroke_path(
        &PathBuilder::from_rect(rect),
        &frame,
        &Line {
            width: s,
            ..Line::default()
        },
        Transform::identity(),
        None,
    );
    let mut diag = PathBuilder::new();
    diag.move_to(gx * s, (gy + side) * s);
    diag.line_to((gx + side) * s, gy * s);
    if let Some(path) = diag.finish() {
        out.stroke_path(&path, &frame, &Line::default(), Transform::identity(), None);
    }
    let mut graph = PathBuilder::new();
    for i in 0..=48 {
        let x = i as f32 / 48.0;
        let y = curve.apply(x);
        let (px, py) = ((gx + x * side) * s, (gy + (1.0 - y) * side) * s);
        if i == 0 {
            graph.move_to(px, py);
        } else {
            graph.line_to(px, py);
        }
    }
    let mut line = Paint::default();
    line.set_color(Color::from_rgba8(accent[0], accent[1], accent[2], 255));
    line.anti_alias = true;
    if let Some(path) = graph.finish() {
        out.stroke_path(
            &path,
            &line,
            &Line {
                width: 2.0 * s,
                ..Line::default()
            },
            Transform::identity(),
            None,
        );
    }
    // The stroke, on the drawing's paper.
    let (sx, sw) = (gx + side + 10.0, PREVIEW.0 - (gx + side + 10.0) - 4.0);
    let paper_rect = Rect::from_xywh(sx * s, 4.0 * s, sw * s, (PREVIEW.1 - 8.0) * s)?;
    let mut fill = Paint::default();
    fill.set_color(Color::from_rgba8(paper.r, paper.g, paper.b, 255));
    out.fill_rect(paper_rect, &fill, Transform::identity(), None);
    // Built in logical pixels and drawn at `scale` as the canvas draws a stroke at a zoom, so
    // the preview's paper grain is the canvas's.
    let size = settings.size.clamp(2.0, 28.0);
    let n = 64;
    let points = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let x = sx + 12.0 + t * (sw - 24.0);
            let y = PREVIEW.1 * 0.5 + (t * std::f32::consts::TAU).sin() * 18.0;
            let raw = (t * std::f32::consts::PI).sin();
            StrokePoint {
                x,
                y,
                pressure: curve.apply(raw),
                tilt: settings.dynamics.tilt.then_some((t * 0.9, 0.0)),
            }
        })
        .collect();
    let shown = if brush == BrushKind::Eraser {
        BrushKind::Ink
    } else {
        brush
    };
    let stroke = Stroke {
        brush: shown,
        color,
        size,
        opacity: settings.opacity,
        points,
        fill: None,
        // As a new stroke gets it: the brush's current engine, and the taper drawn.
        dynamics: Some(crate::model::Dynamics {
            engine: crate::model::Engine::current(shown),
            ..settings.dynamics.with_taper(settings.taper)
        }),
    };
    crate::raster::render_stroke_scaled(&mut out, &stroke, scale);
    Some(out)
}

impl ImaginationView {
    /// The pressure test strip: press on it with the pen to see the raw and the curved
    /// pressure as bars and the peak as a tick. A press here never starts a canvas stroke (the
    /// popover occludes the canvas).
    fn pen_strip_element(
        strip: PenStrip,
        curve: PressureCurve,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let bar = |frac: f32, color: gpui::Rgba| {
            div()
                .h(px(STRIP.1 * 0.3))
                .w(px((STRIP.0 - 2.0) * frac.clamp(0.0, 1.0)))
                .bg(color)
        };
        let raw = strip.raw.unwrap_or(0.0);
        let peak = strip.peak;
        labelled("pen-test-strip", "Pressure test: press here with the pen")
            .debug_selector(|| "pen-test-strip".to_owned())
            .relative()
            .flex()
            .flex_col()
            .justify_center()
            .gap(space::PX4)
            .w(px(STRIP.0))
            .h(px(STRIP.1))
            .rounded(radius::XS)
            .border_1()
            .border_color(if strip.pressed { t.accent } else { t.line })
            .bg(t.surface)
            .child(bar(raw, t.muted))
            .child(bar(curve.apply(raw), t.accent))
            .when_some(peak, |d, p| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px((STRIP.0 - 2.0) * p.clamp(0.0, 1.0)))
                        .w(px(2.0))
                        .bg(t.warn),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.pane_mut() {
                        p.pen_strip.press();
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_pen_strip(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_pen_strip(cx)),
            )
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.release_pen_strip(cx);
                }
            }))
            .on_mouse_move(cx.listener(|_, _, _, cx| cx.notify()))
            .into_any_element()
    }

    /// The pointer went up or left the test strip.
    fn release_pen_strip(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut()
            && p.pen_strip.pressed
        {
            p.pen_strip.release();
            cx.notify();
        }
    }

    /// The curve that fits how the hand pressed in this session, with the minimum width in
    /// use: `None` while too little was drawn with a pen, or no drawing is open.
    fn hand_fit(&self) -> Option<PressureCurve> {
        let Mode::Editor(p) = &self.mode else {
            return None;
        };
        PressureCurve::fitted(self.pen.as_ref()?.hand(), p.editor.pressure_curve().min)
    }

    /// Whether the pressure curve in use is the one that fits the hand ([`Self::hand_fit`]).
    fn curve_fits_hand(&self) -> bool {
        let Mode::Editor(p) = &self.mode else {
            return false;
        };
        self.hand_fit() == Some(p.editor.pressure_curve())
    }

    /// Sets the pressure curve from how the hand pressed in this session (the Pen popover's
    /// "Fit to my hand"): [`PressureCurve::fitted`] over the pen pressures the session's
    /// strokes gave, with the minimum width as it is. The sliders and the preview then show
    /// the curve, and it is saved with the settings. Returns whether a curve was set: `false`
    /// while too little was drawn with a pen, or no drawing is open.
    pub fn fit_curve_to_hand(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(curve) = self.hand_fit() else {
            return false;
        };
        if let Some(p) = self.pane_mut() {
            p.editor.set_pressure_curve(curve);
        }
        self.changed(cx);
        true
    }

    /// The Pen popover's line above "Fit to my hand" ([`fit_text`]).
    pub fn pen_fit_status(&self) -> String {
        fit_text(
            self.pen.as_ref().map_or(0, |pen| pen.hand().len()),
            self.curve_fits_hand(),
        )
    }

    /// The pressure preview image, drawn again only when what it shows changed.
    fn pen_preview_image(&mut self, t: &Theme, window: &mut Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let (ink, accent) = (rgba8(t.text), rgba8(t.accent));
        let mut retired = None;
        let Mode::Editor(p) = &mut self.mode else {
            return None;
        };
        let e = &p.editor;
        let brush = e.current_brush();
        let settings = e.brush_settings(brush);
        let curve = e.pressure_curve();
        let color = e.color().to_rgb();
        let paper = e.drawing().background;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            curve.firmness.to_bits(),
            curve.min.to_bits(),
            curve.top.to_bits(),
            brush,
            settings.size.to_bits(),
            settings.opacity.to_bits(),
            settings.dynamics,
            color,
            paper,
            scale.to_bits(),
            ink,
            accent,
        )
            .hash(&mut h);
        let key = h.finish();
        if p.pen_preview.as_ref().is_none_or(|(k, _)| *k != key) {
            let image = pressure_preview(curve, brush, settings, color, paper, ink, accent, scale)
                .and_then(|pm| straight_image(&pm));
            if let Some(image) = image
                && let Some((_, old)) = p.pen_preview.replace((key, image))
            {
                retired = Some(old);
            }
        }
        let image = p.pen_preview.as_ref().map(|(_, i)| i.clone());
        self.retired.extend(retired);
        image
    }

    /// The last stroke's sparkline, drawn again only when the stroke's numbers changed.
    fn pen_spark_image(&mut self, t: &Theme, window: &mut Window) -> Option<Arc<RenderImage>> {
        use std::hash::{Hash as _, Hasher as _};
        let scale = window.scale_factor();
        let (ink, accent, warn) = (rgba8(t.text), rgba8(t.accent), rgba8(t.warn));
        let stats = self.pen.as_ref()?.stroke_stats();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            stats.events,
            stats.hardware,
            stats.filled,
            stats.simulated,
            scale.to_bits(),
            ink,
            accent,
            warn,
        )
            .hash(&mut h);
        for (p, kind) in &stats.samples {
            (p.to_bits(), *kind).hash(&mut h);
        }
        let key = h.finish();
        let Mode::Editor(p) = &mut self.mode else {
            return None;
        };
        let mut retired = None;
        if p.pen_spark.as_ref().is_none_or(|(k, _)| *k != key) {
            let image = pressure_sparkline(stats, ink, accent, warn, scale)
                .and_then(|pm| straight_image(&pm));
            if let Some(image) = image
                && let Some((_, old)) = p.pen_spark.replace((key, image))
            {
                retired = Some(old);
            }
        }
        let image = p.pen_spark.as_ref().map(|(_, i)| i.clone());
        self.retired.extend(retired);
        image
    }

    /// The popover open over the canvas (pen, view or zoom), if any.
    pub(super) fn canvas_popover(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let (popover, zoom_left) = match &self.mode {
            Mode::Editor(p) => {
                let left = match (p.bounds.get("zoom"), p.canvas_bounds) {
                    (Some(z), Some(c)) => f32::from(z.origin.x - c.origin.x).max(4.0),
                    _ => 200.0,
                };
                (p.popover?, left)
            }
            Mode::Gallery => return None,
        };
        // A popover's look: a raised, bordered column that takes the pointer (a press on it
        // never reaches the canvas under it).
        let panel = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(Role::Group)
                .aria_label(label)
                .occlude()
                .flex()
                .flex_col()
                .gap(space::PX10)
                .rounded(radius::MENU)
                .bg(t.raised)
                .border_1()
                .border_color(t.line2)
                .shadow(t.shadow())
        };
        // A short popover, placed under the top bar.
        let shell = |id: &'static str, label: &'static str| {
            panel(id, label).absolute().top(space::PX8).p(space::PX12)
        };
        Some(match popover {
            Popover::Pen => {
                let preview = self.pen_preview_image(t, window);
                let spark = self.pen_spark_image(t, window);
                // The newest hardware reading (a pen held still on macOS sends pressure
                // changes only, so the strip polls every frame while it is pressed).
                let now = Instant::now();
                let live = self
                    .pen
                    .as_mut()
                    .and_then(|pen| pen.live(now))
                    .filter(|l| now.saturating_duration_since(l.at) <= LIVE_FRESH)
                    .map(|l| l.pressure);
                let (stats, tablet_seen, measured) = self.pen.as_ref().map_or_else(
                    || (StrokeStats::default(), false, 0),
                    |pen| {
                        (
                            pen.stroke_stats().clone(),
                            pen.tablet_seen(),
                            pen.hand().len(),
                        )
                    },
                );
                let Mode::Editor(p) = &mut self.mode else {
                    return None;
                };
                let curve = p.editor.pressure_curve();
                if p.pen_strip.pressed {
                    if let Some(raw) = live {
                        p.pen_strip.feed(raw);
                    }
                    window.request_animation_frame();
                }
                let strip = p.pen_strip;
                let live_line = live_text(live, curve);
                let hint = pressure_hint(&stats, tablet_seen, curve);
                let fit_ready = measured >= FIT_MIN_SAMPLES;
                let fit_line = fit_text(measured, self.curve_fits_hand());
                let fit_title = if fit_ready {
                    FIT_TITLE.to_owned()
                } else {
                    fit_line.clone()
                };
                let firmness = match curve.firmness {
                    f if (f - 0.5).abs() < 0.03 => "Linear".to_owned(),
                    f if f < 0.5 => format!("Soft {:.0}%", (0.5 - f) * 200.0),
                    f => format!("Firm {:.0}%", (f - 0.5) * 200.0),
                };
                let status = self.pen_status();
                // What scrolls when the canvas is lower than the popover: the curve, the
                // readings and the last stroke. The padding is the scroll area's own, so its
                // scrollbar runs in the popover's margin, clear of the sliders. The popover is
                // as high as what it holds, so the body's least height is left to its content:
                // with the theme's zero minimum (meant for a column of a set height) the body
                // counts as empty while the popover's height is worked out. It still gives
                // way in a low canvas, as any scroll area does.
                let body = scroll_area("pen-popover-scroll")
                    .flex_1()
                    .min_h_auto()
                    .px(space::PX12)
                    .gap(space::PX10)
                    .child(
                        labelled(
                            "pen-preview",
                            "Preview of the pressure curve and of a stroke from light to full \
                             pressure",
                        )
                        .debug_selector(|| "pen-preview".to_owned())
                        .w(px(PREVIEW.0))
                        .h(px(PREVIEW.1))
                        .rounded(radius::XS)
                        .border_1()
                        .border_color(t.line)
                        .when_some(preview, |d, image| {
                            d.child(img(image).w(px(PREVIEW.0)).h(px(PREVIEW.1)))
                        }),
                    )
                    .child(self.slider(Slider::Firmness, "Soft … firm", firmness, t, cx))
                    .child(self.slider(
                        Slider::MinPressure,
                        "Minimum width",
                        format!("{:.0}%", curve.min * 100.0),
                        t,
                        cx,
                    ))
                    .when_some(top_text(curve), |d, top| {
                        d.child(
                            static_text("pen-curve-top", top)
                                .debug_selector(|| "pen-curve-top".to_owned())
                                .text_size(font::CAPTION)
                                .text_color(t.muted),
                        )
                    })
                    .child(
                        static_text(
                            "pen-curve-help",
                            "Soft: a light touch already draws wide and dark. Firm: press \
                             harder. Applies to every brush, before its own size and opacity.",
                        )
                        .text_size(font::CAPTION)
                        .text_color(t.faint),
                    )
                    .when_some(status, |d, status| {
                        d.child(
                            static_text("pen-popover-status", status)
                                .text_size(font::CAPTION)
                                .text_color(t.muted),
                        )
                    })
                    .child(
                        static_text("pen-live-pressure", live_line)
                            .debug_selector(|| "pen-live-pressure".to_owned())
                            .text_size(font::CAPTION)
                            .text_color(t.muted),
                    )
                    .child(Self::pen_strip_element(strip, curve, t, cx))
                    .child(
                        static_text("pen-test-peak", peak_text(&strip))
                            .debug_selector(|| "pen-test-peak".to_owned())
                            .text_size(font::CAPTION)
                            .text_color(t.muted),
                    )
                    .child(
                        labelled(
                            "pen-last-stroke-sparkline",
                            "Sparkline of the last stroke's pressures before the curve; dots \
                             mark filled and simulated values",
                        )
                        .debug_selector(|| "pen-last-stroke-sparkline".to_owned())
                        .w(px(SPARK.0))
                        .h(px(SPARK.1))
                        .rounded(radius::XS)
                        .border_1()
                        .border_color(t.line)
                        .when_some(spark, |d, image| {
                            d.child(img(image).w(px(SPARK.0)).h(px(SPARK.1)))
                        }),
                    )
                    .child(
                        static_text("pen-last-stroke", last_stroke_text(&stats))
                            .debug_selector(|| "pen-last-stroke".to_owned())
                            .text_size(font::CAPTION)
                            .text_color(t.muted),
                    )
                    .when_some(hint, |d, hint| {
                        d.child(
                            static_text("pen-pressure-hint", hint)
                                .debug_selector(|| "pen-pressure-hint".to_owned())
                                .text_size(font::CAPTION)
                                .text_color(t.warn),
                        )
                    });
                // The foot stays in sight whatever scrolls above it: how much of the hand was
                // measured, and the curve's two actions (set it from the hand, or back to
                // linear).
                let foot = div()
                    .debug_selector(|| "pen-popover-foot".to_owned())
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(space::PX10)
                    .px(space::PX12)
                    .pt(space::PX10)
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        static_text("pen-fit-status", fit_line)
                            .debug_selector(|| "pen-fit-status".to_owned())
                            .text_size(font::CAPTION)
                            .text_color(t.muted),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(space::PX8)
                            .child(
                                Button::new("pen-fit", "Fit to my hand")
                                    .ghost()
                                    .disabled(!fit_ready)
                                    .title(fit_title)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fit_curve_to_hand(cx);
                                    })),
                            )
                            .child(
                                Button::new("pen-reset", "Reset")
                                    .ghost()
                                    .title(
                                        "Back to a linear curve over the pen's whole range, \
                                         without a minimum",
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(p) = this.pane_mut() {
                                            p.editor.set_pressure_curve(PressureCurve::default());
                                        }
                                        this.changed(cx);
                                    })),
                            ),
                    );
                // The room the popover may take is the canvas less its margin: this frame,
                // which holds nothing else and takes no pointer event. The popover is as high
                // as what it holds and never higher than the frame; in a lower canvas (a small
                // window) its body scrolls between the title and the foot.
                div()
                    .absolute()
                    .top(space::PX8)
                    .right(space::PX8)
                    .bottom(space::PX8)
                    .flex()
                    .flex_col()
                    .child(
                        panel("pen-popover", "Pen pressure")
                            .w(px(POPOVER_WIDTH))
                            .min_h_0()
                            .max_h_full()
                            .py(space::PX12)
                            .child(
                                div()
                                    .flex_none()
                                    .px(space::PX12)
                                    .child(eyebrow("Pen pressure", t)),
                            )
                            .child(body)
                            .child(foot),
                    )
                    .into_any_element()
            }
            Popover::View => shell("view-popover", "View")
                .right(space::PX8)
                .w(px(240.0))
                .child(eyebrow("View", t))
                .child(
                    ChipButton::new("view-puck", "Navigation puck")
                        .on(self.prefs.puck)
                        .title("Show the round pan, zoom and rotate control over the canvas")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run(Command::TogglePuck, window, cx);
                        })),
                )
                .child(
                    static_text(
                        "view-puck-help",
                        "Drag its centre to pan, the top or bottom of its ring to zoom, its \
                         sides to rotate, the grip above it to move it.",
                    )
                    .text_size(font::CAPTION)
                    .text_color(t.faint),
                )
                .child(
                    div().flex().justify_end().child(
                        Button::new("view-puck-corner", "Puck back to the corner")
                            .ghost()
                            .disabled(self.prefs.puck_at == PuckPlace::CORNER)
                            .title("Put the navigation puck back in the bottom-right corner")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reset_puck_place(cx);
                            })),
                    ),
                )
                .child(
                    ChipButton::new("view-page-turn", "Page-turn animation")
                        .on(self.prefs.page_turn)
                        .title("Slide the page aside when turning to the next or previous page")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_page_turn(cx))),
                )
                .child(
                    ChipButton::new("view-page-spread", "Page spread")
                        .on(self.prefs.page_spread)
                        .title(
                            "Show the pages before and after this one beside it; tap one to turn \
                             to it. They hide when zoomed in too far or rotated; Fit (F) brings \
                             them back",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_page_spread(cx))),
                )
                .into_any_element(),
            Popover::Zoom => {
                let mut menu = shell("zoom-menu", "Zoom")
                    .left(px(zoom_left))
                    .w(px(150.0))
                    .gap(space::PX4)
                    .p(space::PX6);
                let item = |id: &'static str, label: String, command: Command| {
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .role(Role::MenuItem)
                        .aria_label(label.clone())
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .h(px(30.0))
                        .px(space::PX10)
                        .rounded(radius::CONTROL)
                        .text_size(font::CODE)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface))
                        .child(label)
                        .tooltip(tooltip("Zoom"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(command, window, cx);
                        }))
                };
                menu = menu.child(item("zoom-fit", "Fit".to_owned(), Command::Fit));
                for (i, z) in ZOOM_PRESETS.into_iter().enumerate() {
                    let id = ["zoom-50", "zoom-100", "zoom-200"][i];
                    let percent = (z * 100.0).round() as u16;
                    menu = menu.child(item(id, format!("{percent}%"), Command::ZoomTo(percent)));
                }
                menu.into_any_element()
            }
        })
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
    use crate::editor::BrushSettings;

    fn ink_coverage(curve: PressureCurve) -> usize {
        let pm = pressure_preview(
            curve,
            BrushKind::Ink,
            BrushSettings::default_for(BrushKind::Ink),
            Rgb8::BLACK,
            Rgb8::WHITE,
            [255, 255, 255, 255],
            [140, 120, 255, 255],
            1.0,
        )
        .unwrap();
        // Dark pixels in the stroke's half.
        let mut n = 0;
        for y in 0..pm.height() {
            for x in 100..pm.width() {
                let c = pm.pixel(x, y).unwrap();
                if c.red() < 80 && c.green() < 80 && c.blue() < 80 {
                    n += 1;
                }
            }
        }
        n
    }

    fn timed(events: &[(f32, SampleKind)], step_ms: u64) -> StrokeStats {
        let t0 = Instant::now();
        let mut s = StrokeStats {
            pen_near: true,
            ..StrokeStats::default()
        };
        for (i, (p, kind)) in (0u64..).zip(events) {
            s.record_at(*p, *kind, t0 + Duration::from_millis(step_ms * i));
        }
        s
    }

    fn pen(n: usize, lo: f32, hi: f32) -> Vec<(f32, SampleKind)> {
        (0..n)
            .map(|i| {
                let t = i as f32 / (n.max(2) - 1) as f32;
                (lo + (hi - lo) * t, SampleKind::Hardware)
            })
            .collect()
    }

    #[test]
    fn the_last_stroke_line_gives_the_rate_once_the_stroke_is_timed() {
        // 142 events 5 ms apart: 0.705 s, 200 a second.
        let mut events = pen(138, 0.08, 0.86);
        events.extend([(0.5, SampleKind::Filled); 4]);
        let s = timed(&events, 5);
        assert_eq!(
            last_stroke_text(&s),
            "Last stroke: 142 events in 0.70 s (200 a second): 138 pen, 4 filled, 0 simulated; \
             pressure 0.08\u{2013}0.86 before the curve, in fine steps"
        );
        // Without times, or too short to time: the counts only.
        let mut untimed = StrokeStats::default();
        for (p, kind) in &events {
            untimed.record(*p, *kind);
        }
        assert_eq!(
            last_stroke_text(&untimed),
            "Last stroke: 142 events: 138 pen, 4 filled, 0 simulated; pressure \
             0.08\u{2013}0.86 before the curve, in fine steps"
        );
        let tap = timed(&pen(4, 0.3, 0.6), 5);
        assert!(last_stroke_text(&tap).starts_with("Last stroke: 4 events: 4 pen"));
        assert_eq!(
            last_stroke_text(&StrokeStats::default()),
            "Last stroke: none yet"
        );
    }

    /// `n` pen pressures from `lo` to `hi`, each cut to a multiple of `1 / levels` as a
    /// tablet with that many steps reports it.
    fn stepped_pen(n: usize, lo: f32, hi: f32, levels: f32) -> Vec<(f32, SampleKind)> {
        pen(n, lo, hi)
            .into_iter()
            .map(|(p, kind)| ((p * levels).floor() / levels, kind))
            .collect()
    }

    #[test]
    fn the_last_stroke_line_says_how_the_pens_pressures_were_stepped() {
        // The pen's 16 bits: values between the 256 steps.
        let fine = timed(&stepped_pen(138, 0.08, 0.86, 65_535.0), 5);
        assert_eq!(
            last_stroke_text(&fine),
            "Last stroke: 138 events in 0.69 s (200 a second): 138 pen, 0 filled, 0 simulated; \
             pressure 0.08\u{2013}0.86 before the curve, in fine steps"
        );
        // The same press read in 8 bits: every value a multiple of 1 / 255.
        let coarse = timed(&stepped_pen(138, 0.08, 0.86, 255.0), 5);
        assert_eq!(
            last_stroke_text(&coarse),
            "Last stroke: 138 events in 0.69 s (200 a second): 138 pen, 0 filled, 0 simulated; \
             pressure 0.08\u{2013}0.86 before the curve, in 256 steps only"
        );
        // A stroke that cannot tell says nothing more: a tap, a mouse (simulated pressure),
        // a pen held at full pressure.
        let tap = timed(&stepped_pen(4, 0.3, 0.6, 255.0), 5);
        assert!(last_stroke_text(&tap).ends_with("before the curve"));
        let mouse = timed(&[(0.6, SampleKind::Simulated); 30], 5);
        assert!(last_stroke_text(&mouse).ends_with("before the curve"));
        let full = timed(&[(1.0, SampleKind::Hardware); 30], 5);
        assert!(last_stroke_text(&full).ends_with("pressure 1.00\u{2013}1.00 before the curve"));
        assert_eq!(steps_text(None), "");
    }

    #[test]
    fn each_pen_hint_shows_when_it_applies_in_order() {
        let linear = PressureCurve::default();
        let high_min = PressureCurve::new(0.5, 0.4);
        let good = timed(&pen(100, 0.1, 0.8), 5);
        assert_eq!(pressure_hint(&good, true, linear), None);
        // 1. No pressure at all after a pen was seen.
        let mouse_like = timed(&[(0.6, SampleKind::Simulated); 30], 5);
        assert!(
            pressure_hint(&mouse_like, true, linear)
                .is_some_and(|h| h.starts_with("No pen pressure reached the last stroke"))
        );
        // 2. Some simulated events, or a narrow range.
        let mut partly = pen(30, 0.1, 0.8);
        partly.push((0.6, SampleKind::Simulated));
        let partly = timed(&partly, 5);
        let flat = timed(&pen(30, 0.97, 0.99), 5);
        for s in [&partly, &flat] {
            assert_eq!(
                pressure_hint(s, true, linear).as_deref(),
                Some("Pressure barely changed. Check the Wacom driver and its Tip Feel")
            );
        }
        // Filled events alone are pen pressure held through misses: not "no pressure".
        let filled = timed(&[(0.5, SampleKind::Filled); 30], 5);
        assert!(
            pressure_hint(&filled, true, linear).is_some_and(|h| h.starts_with("Pressure barely"))
        );
        // 3. Under 100 events a second over at least 20 events and 0.25 s.
        let slow = timed(&pen(30, 0.1, 0.8), 16);
        assert_eq!(
            pressure_hint(&slow, true, linear).as_deref(),
            Some(
                "Few pen events reached the last stroke (62 a second). Check the tablet's \
                 connection and driver."
            )
        );
        // Too few events, or too short, to tell.
        assert_eq!(
            pressure_hint(&timed(&pen(19, 0.1, 0.8), 20), true, linear),
            None
        );
        assert_eq!(
            pressure_hint(&timed(&pen(20, 0.1, 0.8), 12), true, linear),
            None
        );
        // 4. A high minimum width, with any pointer.
        let min_hint = concat!(
            "Minimum width is 40%: every touch draws at least that wide and dark. ",
            "Lower it or press Reset."
        );
        assert_eq!(
            pressure_hint(&good, true, high_min).as_deref(),
            Some(min_hint)
        );
        assert_eq!(
            pressure_hint(&StrokeStats::default(), false, high_min).as_deref(),
            Some(min_hint)
        );
        assert_eq!(
            pressure_hint(&good, true, PressureCurve::new(0.5, 0.24)),
            None
        );
        // The earlier rules win over the later ones.
        assert!(
            pressure_hint(&mouse_like, true, high_min)
                .is_some_and(|h| h.starts_with("No pen pressure"))
        );
        let slow_flat = timed(&pen(30, 0.5, 0.55), 16);
        assert!(
            pressure_hint(&slow_flat, true, high_min)
                .is_some_and(|h| h.starts_with("Pressure barely"))
        );
        assert!(
            pressure_hint(&slow, true, high_min).is_some_and(|h| h.starts_with("Few pen events"))
        );
        // Without a tablet seen, only the minimum width.
        for s in [&mouse_like, &partly, &flat, &slow] {
            assert_eq!(pressure_hint(s, false, linear), None);
        }
        // A stroke drawn with a mouse or a trackpad (no pen near when it began) gets no pen
        // hint, even once a pen was seen.
        for s in [&mouse_like, &partly, &flat, &slow] {
            let mouse = StrokeStats {
                pen_near: false,
                ..s.clone()
            };
            assert_eq!(pressure_hint(&mouse, true, linear), None);
            assert_eq!(
                pressure_hint(&mouse, true, high_min).as_deref(),
                Some(min_hint)
            );
        }
        assert_eq!(pressure_hint(&StrokeStats::default(), true, linear), None);
    }

    #[test]
    fn the_preview_stroke_follows_the_curve() {
        let soft = ink_coverage(PressureCurve::new(0.0, 0.0));
        let linear = ink_coverage(PressureCurve::default());
        let firm = ink_coverage(PressureCurve::new(1.0, 0.0));
        assert!(soft > linear && linear > firm, "{soft} {linear} {firm}");
        let floor = ink_coverage(PressureCurve::new(1.0, 0.6));
        assert!(floor > firm);
    }
}
