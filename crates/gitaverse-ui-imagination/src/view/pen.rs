//! The popovers over the canvas: **Pen** (the pressure curve: soft to firm, a minimum width,
//! and a live preview of the curve and of a stroke with the current brush), **View** (the
//! navigation puck, the page-turn animation, the page spread) and the **zoom menu** (Fit, 50 %,
//! 100 %, 200 %).

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "preview sizes are small positive values"
)]

use std::hash::{Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, RenderImage,
    Role, StatefulInteractiveElement as _, Styled as _, Window, div, img, px,
};
use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Rect, Stroke as Line, Transform};

use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, ChipButton, eyebrow, labelled, static_text, tooltip};

use super::canvas::{rgba8, straight_image};
use super::{ImaginationView, Mode, Popover, Slider};
use crate::feel::PressureCurve;
use crate::keys::Command;
use crate::model::{BrushKind, Rgb8, Stroke, StrokePoint};
use crate::navigation::{PuckPlace, ZOOM_PRESETS};

/// The pen popover's width.
const POPOVER_WIDTH: f32 = 300.0;
/// The preview's size (logical pixels): the curve on the left, a stroke on the right.
const PREVIEW: (f32, f32) = (276.0, 92.0);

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
    let size = settings.size.clamp(2.0, 28.0) * s;
    let n = 64;
    let points = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let x = (sx + 12.0 + t * (sw - 24.0)) * s;
            let y = (PREVIEW.1 * 0.5 + (t * std::f32::consts::TAU).sin() * 18.0) * s;
            let raw = (t * std::f32::consts::PI).sin();
            StrokePoint {
                x,
                y,
                pressure: curve.apply(raw),
                tilt: settings.dynamics.tilt.then_some((t * 0.9, 0.0)),
            }
        })
        .collect();
    let stroke = Stroke {
        brush: if brush == BrushKind::Eraser {
            BrushKind::Ink
        } else {
            brush
        },
        color,
        size,
        opacity: settings.opacity,
        points,
        fill: None,
        dynamics: Some(settings.dynamics),
    };
    crate::raster::render_stroke(&mut out, &stroke);
    Some(out)
}

impl ImaginationView {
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
        let shell = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(Role::Group)
                .aria_label(label)
                .occlude()
                .absolute()
                .top(space::PX8)
                .flex()
                .flex_col()
                .gap(space::PX10)
                .p(space::PX12)
                .rounded(radius::MENU)
                .bg(t.raised)
                .border_1()
                .border_color(t.line2)
                .shadow(t.shadow())
        };
        Some(match popover {
            Popover::Pen => {
                let preview = self.pen_preview_image(t, window);
                let Mode::Editor(p) = &self.mode else {
                    return None;
                };
                let curve = p.editor.pressure_curve();
                let firmness = match curve.firmness {
                    f if (f - 0.5).abs() < 0.03 => "Linear".to_owned(),
                    f if f < 0.5 => format!("Soft {:.0}%", (0.5 - f) * 200.0),
                    f => format!("Firm {:.0}%", (f - 0.5) * 200.0),
                };
                let status = self.pen_status();
                shell("pen-popover", "Pen pressure")
                    .right(space::PX8)
                    .w(px(POPOVER_WIDTH))
                    .child(eyebrow("Pen pressure", t))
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
                        div().flex().justify_end().child(
                            Button::new("pen-reset", "Reset")
                                .ghost()
                                .title("Back to a linear curve without a minimum")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(p) = this.pane_mut() {
                                        p.editor.set_pressure_curve(PressureCurve::default());
                                    }
                                    this.changed(cx);
                                })),
                        ),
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
