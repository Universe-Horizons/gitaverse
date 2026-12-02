//! The editor's side panel: the brush puck with size and opacity sliders, the colour wheel
//! with recent colours, and the layers panel.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "widget sizes are small positive values"
)]

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Bounds, Context, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Point, RenderImage, Role,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, img, px, relative,
};

use gitaverse_ui_theme::metrics::{font, icon, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, IconButton, eyebrow, field, labelled, scroll_area, static_text,
};
use gitaverse_ui_theme::{IconName, Theme};

use super::{DeleteTarget, Drag, ImaginationView, Mode, RenameTarget, Slider};
use crate::color::{self, Hsv, WheelHit};
use crate::editor::SelectMode;
use crate::model::GroupId;
use crate::model::{MAX_BRUSH_SIZE, MIN_BRUSH_SIZE};
use crate::stack::{self, StackItem, StackRow};

/// The side panel's width.
const PANEL_WIDTH: f32 = 268.0;
/// The colour wheel's side.
const WHEEL_SIDE: f32 = 208.0;
/// The largest puck drawn (the size slider shows the rest).
const PUCK_MAX: f32 = 56.0;
/// A slider track's height.
const TRACK_HEIGHT: f32 = 14.0;
/// A recent-colour swatch's side.
const SWATCH: f32 = 18.0;
/// The tooltip of the "Classic smoothing" chip.
const CLASSIC_SMOOTHING_TITLE: &str =
    "The stabilizer as it was: no steadying behind the pen, no tips cut";

/// The tooltip of the "Taper length" slider.
const TAPER_LENGTH_TITLE: &str = "How far from each end a stroke narrows to its point, in brush sizes. Strokes already drawn keep their length";

/// The taper length slider's value, in brush sizes: `2.5 sizes`, `3 sizes`, `1 size`.
pub(super) fn taper_length_text(length: crate::model::TaperLength) -> String {
    let sizes = length.sizes();
    if length == crate::model::TaperLength::MIN {
        format!("{sizes} size")
    } else {
        format!("{sizes} sizes")
    }
}

/// The size slider's position for a brush diameter (logarithmic).
pub(super) fn size_to_fraction(size: f32) -> f32 {
    ((size / MIN_BRUSH_SIZE).ln() / (MAX_BRUSH_SIZE / MIN_BRUSH_SIZE).ln()).clamp(0.0, 1.0)
}

/// The brush diameter at a size slider position.
pub(super) fn fraction_to_size(t: f32) -> f32 {
    MIN_BRUSH_SIZE * (MAX_BRUSH_SIZE / MIN_BRUSH_SIZE).powf(t.clamp(0.0, 1.0))
}

impl Slider {
    const fn key(self) -> &'static str {
        match self {
            Self::Size => "slider-size",
            Self::Opacity => "slider-opacity",
            Self::LayerOpacity => "slider-layer-opacity",
            Self::Tolerance => "slider-tolerance",
            Self::Smoothing => "slider-smoothing",
            Self::Firmness => "slider-firmness",
            Self::MinPressure => "slider-min-pressure",
            Self::TaperLength => "slider-taper-length",
        }
    }

    /// The slider's tooltip, when it has one.
    const fn title(self) -> Option<&'static str> {
        match self {
            Self::TaperLength => Some(TAPER_LENGTH_TITLE),
            _ => None,
        }
    }
}

impl ImaginationView {
    pub(super) fn store_bounds(&mut self, key: &'static str, bounds: Bounds<Pixels>) {
        if let Some(p) = self.pane_mut() {
            p.bounds.insert(key, bounds);
        }
    }

    /// Sets a slider from a pointer position; `true` when it changed the drawing (the layer
    /// opacity), which is then an edit to save.
    pub(super) fn slider_at(&mut self, s: Slider, pos: Point<Pixels>) -> bool {
        let Some(p) = self.pane_mut() else {
            return false;
        };
        let Some(b) = p.bounds.get(s.key()).copied() else {
            return false;
        };
        let w = f32::from(b.size.width).max(1.0);
        let t = (f32::from(pos.x - b.origin.x) / w).clamp(0.0, 1.0);
        self.set_slider(s, t)
    }

    /// Sets a slider to fraction `t`; `true` when it changed the drawing.
    pub fn set_slider_fraction(&mut self, s: Slider, t: f32) -> bool {
        self.set_slider(s, t)
    }

    fn set_slider(&mut self, s: Slider, t: f32) -> bool {
        let Some(p) = self.pane_mut() else {
            return false;
        };
        p.frame_dirty = true;
        let filling = p.editor.tool() == crate::editor::Tool::Fill;
        match s {
            Slider::Size => p.editor.set_size(fraction_to_size(t)),
            Slider::Opacity if filling => p.editor.set_fill_opacity(t),
            Slider::Opacity => p.editor.set_opacity(t),
            Slider::Tolerance => p.editor.set_fill_tolerance(t),
            Slider::Smoothing => p.editor.set_smoothing(t),
            Slider::TaperLength => p
                .editor
                .set_taper_length(crate::model::TaperLength::from_fraction(t)),
            // Each slider moves its own part of the curve; the top stays where a fit put it.
            Slider::Firmness => {
                let c = p.editor.pressure_curve();
                p.editor
                    .set_pressure_curve(crate::feel::PressureCurve::new(t, c.min).with_top(c.top));
            }
            Slider::MinPressure => {
                let c = p.editor.pressure_curve();
                p.editor.set_pressure_curve(
                    crate::feel::PressureCurve::new(c.firmness, t * crate::feel::MAX_MIN_PRESSURE)
                        .with_top(c.top),
                );
            }
            Slider::LayerOpacity => {
                if let Some(g) = p.editor.selected_group() {
                    p.editor.set_group_opacity(g, t);
                } else {
                    let active = p.editor.active();
                    p.editor.set_layer_opacity(active, t);
                }
                return true;
            }
        }
        false
    }

    pub(super) fn slider_fraction(&self, s: Slider) -> f32 {
        let Mode::Editor(p) = &self.mode else {
            return 0.0;
        };
        let e = &p.editor;
        let b = e.brush_settings(e.current_brush());
        let fill = e.fill_settings();
        let filling = e.tool() == crate::editor::Tool::Fill;
        match s {
            Slider::Size => size_to_fraction(b.size),
            Slider::Opacity if filling => fill.opacity,
            Slider::Opacity => b.opacity,
            Slider::Tolerance => fill.tolerance,
            Slider::Smoothing => b.smoothing,
            Slider::TaperLength => b.dynamics.taper_length.fraction(),
            Slider::Firmness => e.pressure_curve().firmness,
            Slider::MinPressure => e.pressure_curve().min / crate::feel::MAX_MIN_PRESSURE,
            Slider::LayerOpacity => match e.selected_group() {
                Some(g) => e.drawing().group(g).map_or(1.0, |g| g.opacity),
                None => e
                    .drawing()
                    .layers
                    .get(e.active())
                    .map_or(1.0, |l| l.opacity),
            },
        }
    }

    /// Picks from the colour wheel at a pointer position; returns whether the ring was hit.
    pub(super) fn wheel_at(&mut self, pos: Point<Pixels>, drag_hue: Option<bool>) -> Option<bool> {
        let p = self.pane_mut()?;
        let b = p.bounds.get("wheel").copied()?;
        let side = f32::from(b.size.width);
        let hit = color::wheel_hit(
            side,
            f32::from(pos.x - b.origin.x),
            f32::from(pos.y - b.origin.y),
            drag_hue,
        )?;
        let c = p.editor.color();
        match hit {
            WheelHit::Hue(h) => {
                p.editor.set_color(Hsv::new(h, c.s, c.v));
                Some(true)
            }
            WheelHit::SatVal(s, v) => {
                p.editor.set_color(Hsv::new(c.h, s, v));
                Some(false)
            }
        }
    }

    pub(super) fn side_panel(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let wheel = self.wheel_image(window);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(PANEL_WIDTH))
            .min_h_0()
            .border_l_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(
                scroll_area("imagination-side")
                    .flex_1()
                    .p(space::PX12)
                    .gap(space::PX16)
                    .child(self.brush_section(t, cx))
                    .child(self.color_section(wheel, t, cx))
                    .child(self.layers_section(t, cx)),
            )
            .into_any_element()
    }

    fn wheel_image(&mut self, window: &mut Window) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        let side = (WHEEL_SIDE * scale).round() as u32;
        let mut retired = None;
        let Mode::Editor(p) = &mut self.mode else {
            return None;
        };
        let hue = p.editor.color().h;
        let key = hue.to_bits() ^ side.rotate_left(16);
        if p.wheel.as_ref().is_none_or(|(k, _)| *k != key) {
            let pixels = color::wheel_pixels(side, hue);
            let mut bgra = pixels;
            for px in bgra.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
            let image = image::RgbaImage::from_raw(side, side, bgra)
                .map(|b| Arc::new(RenderImage::new([image::Frame::new(b)])));
            if let Some(image) = image
                && let Some((_, old)) = p.wheel.replace((key, image))
            {
                retired = Some(old);
            }
        }
        let image = p.wheel.as_ref().map(|(_, i)| i.clone());
        self.retired.extend(retired);
        image
    }

    pub(super) fn bounds_probe(key: &'static str, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let entity = cx.entity();
        canvas(
            move |bounds, _, cx| entity.update(cx, |v, _| v.store_bounds(key, bounds)),
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(super) fn slider(
        &self,
        s: Slider,
        label: &str,
        value: String,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let fraction = self.slider_fraction(s);
        let key = s.key();
        div()
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(font::SMALL)
                    .child(div().text_color(t.muted).child(label.to_owned()))
                    .child(div().text_color(t.text).child(value.clone())),
            )
            .child(
                div()
                    .id(key)
                    .debug_selector(move || key.to_owned())
                    .role(Role::Slider)
                    .aria_label(label.to_owned())
                    .aria_value(value)
                    .tab_index(0)
                    .relative()
                    .h(px(TRACK_HEIGHT))
                    .w_full()
                    .rounded(radius::PILL)
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.line2)
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(fraction))
                            .rounded(radius::PILL)
                            .bg(t.accent_soft),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(fraction))
                            .ml(px(-TRACK_HEIGHT / 2.0))
                            .w(px(TRACK_HEIGHT))
                            .rounded_full()
                            .bg(t.accent),
                    )
                    .child(Self::bounds_probe(key, cx))
                    .when_some(s.title(), |d, title| {
                        d.tooltip(gitaverse_ui_theme::widgets::tooltip(title))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            if let Some(p) = this.pane_mut() {
                                p.drag = Some(Drag::Slider(s));
                            }
                            if this.slider_at(s, ev.position) {
                                this.edited(cx);
                            } else {
                                this.changed(cx);
                            }
                        }),
                    )
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                        let step = match ev.keystroke.key.as_str() {
                            "left" | "down" => -0.05,
                            "right" | "up" => 0.05,
                            _ => return,
                        };
                        let now = this.slider_fraction(s);
                        if this.set_slider(s, now + step) {
                            this.edited(cx);
                        } else {
                            this.changed(cx);
                        }
                        cx.stop_propagation();
                    })),
            )
            .into_any_element()
    }

    /// The paint bucket's settings: tolerance, opacity and what it samples.
    fn fill_section(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let f = p.editor.fill_settings();
        let mut samples = div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .text_size(font::SMALL)
            .child(div().text_color(t.muted).child("Sample"));
        for (all, label, id) in [
            (false, "Layer", "fill-sample-layer"),
            (true, "All layers", "fill-sample-all"),
        ] {
            samples = samples.child(
                ChipButton::new(id, label)
                    .on(f.sample_all == all)
                    .title(if all {
                        "Fill by the colours of every visible layer"
                    } else {
                        "Fill by the colours of the active layer only"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.pane_mut() {
                            p.editor.set_fill_sample_all(all);
                        }
                        this.changed(cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(space::PX10)
            .child(eyebrow("Paint bucket", t))
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child("Click to fill an area of the active layer with the colour."),
            )
            .child(self.slider(
                Slider::Tolerance,
                "Tolerance",
                format!("{:.0}%", f.tolerance * 100.0),
                t,
                cx,
            ))
            .child(self.slider(
                Slider::Opacity,
                "Opacity",
                format!("{:.0}%", f.opacity * 100.0),
                t,
                cx,
            ))
            .child(samples)
            .into_any_element()
    }

    fn brush_section(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        if p.editor.tool() == crate::editor::Tool::Fill {
            return self.fill_section(t, cx);
        }
        if p.editor.tool().is_navigation() {
            return self.nav_section(t, cx);
        }
        let e = &p.editor;
        let brush = e.current_brush();
        let b = e.brush_settings(brush);
        let c = e.color().to_rgb();
        let puck = (b.size * 0.5).clamp(2.0, PUCK_MAX);
        let fill = gpui::Rgba {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: b.opacity,
        };
        let eraser = brush == crate::model::BrushKind::Eraser;
        div()
            .flex()
            .flex_col()
            .gap(space::PX10)
            .child(eyebrow("Brush", t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX12)
                    .child(
                        labelled("brush-puck", format!("{} preview", brush.label()))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(PUCK_MAX + 8.0))
                            .rounded_full()
                            .border_1()
                            .border_color(t.line2)
                            .bg(t.surface)
                            .child(
                                div()
                                    .size(px(puck))
                                    .rounded_full()
                                    .when(eraser, |d| d.border_1().border_color(t.muted))
                                    .when(!eraser, |d| d.bg(fill)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::PX2)
                            .child(
                                static_text("brush-name", brush.label())
                                    .font_weight(font::SEMIBOLD),
                            )
                            .child(
                                div()
                                    .text_size(font::CAPTION)
                                    .text_color(t.faint)
                                    .child("[ and ] change the size"),
                            ),
                    ),
            )
            .child(self.slider(Slider::Size, "Size", format!("{:.1} px", b.size), t, cx))
            .child(self.slider(
                Slider::Opacity,
                "Opacity",
                format!("{:.0}%", b.opacity * 100.0),
                t,
                cx,
            ))
            .child(self.slider(
                Slider::Smoothing,
                "Smoothing",
                format!("{:.0}", b.smoothing * 100.0),
                t,
                cx,
            ))
            .child(Self::stabilizer_control(b, cx))
            .child(self.dynamics_controls(b, t, cx))
            .into_any_element()
    }

    /// Which stabilizer the Smoothing slider sets the strength of: the averaging one, or,
    /// with the chip on, classic smoothing (the stabilizer as it was before it).
    fn stabilizer_control(
        b: crate::editor::BrushSettings,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let classic = b.classic_smoothing;
        div()
            .flex()
            .flex_wrap()
            .gap(space::PX6)
            .child(
                ChipButton::new("brush-classic", "Classic smoothing")
                    .on(classic)
                    .title(CLASSIC_SMOOTHING_TITLE)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.pane_mut() {
                            p.editor.set_classic_smoothing(!classic);
                        }
                        this.changed(cx);
                    })),
            )
            .into_any_element()
    }

    /// What pressure drives on the brush (size, opacity or both), tilt shading and tapered
    /// ends, with how long they are while they are on.
    fn dynamics_controls(
        &self,
        b: crate::editor::BrushSettings,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let mut drives = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::PX6)
            .text_size(font::SMALL)
            .child(div().text_color(t.muted).child("Pressure drives"));
        for d in crate::model::PressureDrives::ALL {
            drives = drives.child(
                ChipButton::new(
                    gpui::SharedString::from(format!("pressure-drives-{}", d.as_str())),
                    d.label(),
                )
                .on(b.dynamics.pressure == d)
                .title(match d {
                    crate::model::PressureDrives::Size => "Pressing harder draws wider",
                    crate::model::PressureDrives::Opacity => "Pressing harder draws darker",
                    crate::model::PressureDrives::Both => "Pressing harder draws wider and darker",
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.pane_mut() {
                        p.editor.set_pressure_drives(d);
                    }
                    this.changed(cx);
                })),
            );
        }
        let (tilt, taper) = (b.dynamics.tilt, b.taper);
        div()
            .flex()
            .flex_col()
            .gap(space::PX8)
            .child(drives)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::PX6)
                    .child(
                        ChipButton::new("brush-tilt", "Tilt shading")
                            .on(tilt)
                            .title("A leaning pen draws broader and softer (needs a pen with tilt)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(p) = this.pane_mut() {
                                    p.editor.set_tilt_shading(!tilt);
                                }
                                this.changed(cx);
                            })),
                    )
                    .child(
                        ChipButton::new("brush-taper", "Tapered ends")
                            .on(taper)
                            .title("Strokes start and end thin")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(p) = this.pane_mut() {
                                    p.editor.set_taper(!taper);
                                }
                                this.changed(cx);
                            })),
                    ),
            )
            .when(taper, |d| {
                d.child(self.slider(
                    Slider::TaperLength,
                    "Taper length",
                    taper_length_text(b.dynamics.taper_length),
                    t,
                    cx,
                ))
            })
            .into_any_element()
    }

    fn color_section(
        &self,
        wheel: Option<Arc<RenderImage>>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let c = p.editor.color();
        let rgb = c.to_rgb();
        let half = color::square_half(WHEEL_SIDE);
        let centre = WHEEL_SIDE / 2.0;
        let ring_r = centre * (1.0 - color::RING / 2.0);
        let a = (c.h - 90.0).to_radians();
        let hue_pos = (centre + ring_r * a.cos(), centre + ring_r * a.sin());
        let sv_pos = (
            centre - half + c.s * 2.0 * half,
            centre - half + (1.0 - c.v) * 2.0 * half,
        );
        let marker = |pos: (f32, f32)| {
            div()
                .absolute()
                .left(px(pos.0 - 6.0))
                .top(px(pos.1 - 6.0))
                .size(px(12.0))
                .rounded_full()
                .border_2()
                .border_color(gpui::white())
                .shadow_sm()
        };
        let recent = p.editor.recent().as_slice().to_vec();
        let mut swatches = div().flex().flex_wrap().gap(space::PX4);
        for (i, sw) in recent.into_iter().enumerate() {
            let hex = sw.to_hex();
            let color = gpui::Rgba {
                r: f32::from(sw.r) / 255.0,
                g: f32::from(sw.g) / 255.0,
                b: f32::from(sw.b) / 255.0,
                a: 1.0,
            };
            let selector = format!("recent-{i}");
            swatches = swatches.child(
                div()
                    .id(("recent", i))
                    .debug_selector(move || selector.clone())
                    .role(Role::Button)
                    .aria_label(format!("Use colour {hex}"))
                    .tab_index(0)
                    .size(px(SWATCH))
                    .rounded(radius::XS)
                    .border_1()
                    .border_color(t.line2)
                    .bg(color)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.pane_mut() {
                            p.editor.set_rgb(sw);
                        }
                        this.changed(cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(space::PX10)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(eyebrow("Colour", t))
                    .child(
                        static_text("color-hex", rgb.to_hex())
                            .text_size(font::SMALL)
                            .text_color(t.muted),
                    ),
            )
            .child(
                div()
                    .id("wheel")
                    .debug_selector(|| "wheel".to_owned())
                    .role(Role::ColorWell)
                    .aria_label("Colour wheel")
                    .relative()
                    .size(px(WHEEL_SIDE))
                    .self_center()
                    .cursor_pointer()
                    .when_some(wheel, |d, image| d.child(img(image).size_full()))
                    .child(marker(hue_pos))
                    .child(marker(sv_pos))
                    .child(Self::bounds_probe("wheel", cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            if let Some(hue) = this.wheel_at(ev.position, None)
                                && let Some(p) = this.pane_mut()
                            {
                                p.drag = Some(Drag::Wheel(hue));
                            }
                            this.changed(cx);
                        }),
                    ),
            )
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child("Recent"),
            )
            .child(swatches)
            .into_any_element()
    }

    /// The layers panel: the current page's layer tree (groups and layers, top first), the
    /// layer toolbar and the opacity slider of the active layer or the selected group.
    fn layers_section(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let e = &p.editor;
        let d = e.drawing();
        let mut list = div()
            .id("layer-list")
            .role(Role::ListBox)
            .aria_label("Layers")
            .flex()
            .flex_col()
            .gap(space::PX2);
        for row in e.rows() {
            list = list.child(match row {
                StackRow::Layer { index, depth } => self.layer_row(index, depth, t, cx),
                StackRow::Group {
                    id,
                    depth,
                    collapsed,
                } => self.group_row(id, depth, collapsed, t, cx),
            });
        }
        let group = e.selected_group();
        let opacity = match group {
            Some(g) => d.group(g).map_or(1.0, |g| g.opacity),
            None => d.layers.get(e.active()).map_or(1.0, |l| l.opacity),
        };
        let slider_label = if group.is_some() {
            "Group opacity"
        } else {
            "Layer opacity"
        };
        div()
            .flex()
            .flex_col()
            .gap(space::PX8)
            .child(eyebrow("Layers", t))
            .child(list)
            .children(self.layer_confirm(t, cx))
            .child(self.layer_toolbar(cx))
            .child(self.slider(
                Slider::LayerOpacity,
                slider_label,
                format!("{:.0}%", opacity * 100.0),
                t,
                cx,
            ))
            .into_any_element()
    }

    fn layer_row(
        &self,
        i: usize,
        depth: usize,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let e = &p.editor;
        let d = e.drawing();
        let Some(layer) = d.layers.get(i) else {
            return div().into_any_element();
        };
        let n = d.layers.len();
        let is_active = i == e.active();
        let selected = e.selection().contains(&StackItem::Layer(i));
        let renaming = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::Layer(i))
            .map(|r| r.input.clone());
        let name = layer.name.clone();
        let visible = layer.visible;
        let shown = d.layer_effect(i).visible;
        let locked = layer.locked;
        let grouped = layer.group.is_some();
        let selector = format!("layer-{i}");
        div()
            .flex()
            .items_center()
            .gap(space::PX2)
            .h(row::TREE)
            .pl(indent(depth))
            .pr(space::PX4)
            .rounded(radius::ROW)
            .when(selected, |d| d.bg(t.accent_soft))
            .child(
                IconButton::new(
                    ("layer-visible", i),
                    if visible {
                        IconName::Visibility
                    } else {
                        IconName::VisibilityOff
                    },
                    if visible {
                        format!("Hide {name}")
                    } else {
                        format!("Show {name}")
                    },
                )
                .selected(visible)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| {
                        e.set_visible(i, !visible);
                        true
                    });
                })),
            )
            .child(self.layer_thumb(StackItem::Layer(i), format!("layer-thumb-{i}"), !shown, t))
            .when_some(renaming, |d, input| {
                d.child(div().flex_1().child(field(&input, "Layer name", t)))
            })
            .when(
                self.rename
                    .as_ref()
                    .is_none_or(|r| r.target != RenameTarget::Layer(i)),
                |d| {
                    let rename_name = name.clone();
                    d.child(
                        div()
                            .id(("layer", i))
                            .debug_selector(move || selector.clone())
                            .role(Role::ListBoxOption)
                            .aria_label(name.clone())
                            .aria_selected(selected)
                            .tab_index(0)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .cursor_pointer()
                            .text_size(font::UI)
                            .when(!shown, |d| d.text_color(t.faint))
                            .when(is_active, |d| d.font_weight(font::SEMIBOLD))
                            .child(name.clone())
                            .tooltip(gitaverse_ui_theme::widgets::tooltip(
                                "Double-click to rename; Ctrl or Shift click selects more",
                            ))
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if ev.click_count() >= 2 {
                                        this.start_rename(
                                            RenameTarget::Layer(i),
                                            &rename_name,
                                            window,
                                            cx,
                                        );
                                    } else {
                                        let mode = select_mode(ev.modifiers());
                                        this.select_layer(StackItem::Layer(i), mode, cx);
                                    }
                                },
                            )),
                    )
                },
            )
            .child(
                IconButton::new(
                    ("layer-lock", i),
                    IconName::Key,
                    if locked { "Unlock layer" } else { "Lock layer" },
                )
                .title(if locked {
                    "Locked: no strokes or fills (click to unlock)"
                } else {
                    "Lock layer"
                })
                .size(icon::SMALL)
                .selected(locked)
                .color(if locked { t.accent } else { t.faint })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| {
                        e.set_locked(i, !locked);
                        true
                    });
                })),
            )
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child(format!("{:.0}%", layer.opacity * 100.0)),
            )
            .when(i + 1 < n || grouped, |d| {
                d.child(
                    IconButton::new(("layer-up", i), IconName::North, "Move layer up")
                        .size(icon::SMALL)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_editor(cx, |e| e.move_layer_up(i));
                        })),
                )
            })
            .when(i > 0 || grouped, |d| {
                d.child(
                    IconButton::new(("layer-down", i), IconName::South, "Move layer down")
                        .size(icon::SMALL)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_editor(cx, |e| e.move_layer_down(i));
                        })),
                )
            })
            .when(n > 1, |d| {
                d.child(
                    IconButton::new(("layer-delete", i), IconName::Delete, "Delete layer")
                        .size(icon::SMALL)
                        .hover_color(t.del)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_editor(cx, |e| e.delete_layer(i));
                        })),
                )
            })
            .into_any_element()
    }

    fn group_row(
        &self,
        id: GroupId,
        depth: usize,
        collapsed: bool,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let e = &p.editor;
        let d = e.drawing();
        let Some(group) = d.group(id) else {
            return div().into_any_element();
        };
        let key = usize::try_from(id.0).unwrap_or(usize::MAX);
        let selected = e.selection().contains(&StackItem::Group(id));
        let count = d.group_range(id).map_or(0, |r| r.len());
        let name = group.name.clone();
        let visible = group.visible;
        // Hidden by itself or by a group around it.
        let shown = d
            .ancestors(Some(id))
            .iter()
            .all(|g| d.group(*g).is_none_or(|g| g.visible));
        let label = format!(
            "Group “{name}”, {count} layer{}, {}",
            if count == 1 { "" } else { "s" },
            if collapsed { "collapsed" } else { "expanded" }
        );
        let renaming = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::Group(id))
            .map(|r| r.input.clone());
        let selector = format!("group-{}", id.0);
        let rename_name = name.clone();
        div()
            .flex()
            .items_center()
            .gap(space::PX2)
            .h(row::TREE)
            .pl(indent(depth))
            .pr(space::PX4)
            .rounded(radius::ROW)
            .when(selected, |d| d.bg(t.accent_soft))
            .child(
                IconButton::new(
                    ("group-toggle", key),
                    if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ExpandMore
                    },
                    if collapsed {
                        "Expand group"
                    } else {
                        "Collapse group"
                    },
                )
                .size(icon::SMALL)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| {
                        e.toggle_collapsed(id);
                        false
                    });
                })),
            )
            .child(
                IconButton::new(
                    ("group-visible", key),
                    if visible {
                        IconName::Visibility
                    } else {
                        IconName::VisibilityOff
                    },
                    if visible {
                        format!("Hide group {name}")
                    } else {
                        format!("Show group {name}")
                    },
                )
                .selected(visible)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| {
                        e.set_group_visible(id, !visible);
                        true
                    });
                })),
            )
            .child(self.layer_thumb(
                StackItem::Group(id),
                format!("group-thumb-{}", id.0),
                !shown,
                t,
            ))
            .when_some(renaming, |d, input| {
                d.child(div().flex_1().child(field(&input, "Group name", t)))
            })
            .when(
                self.rename
                    .as_ref()
                    .is_none_or(|r| r.target != RenameTarget::Group(id)),
                |d| {
                    d.child(
                        div()
                            .id(("group", key))
                            .debug_selector(move || selector.clone())
                            .role(Role::Button)
                            .aria_label(label)
                            .aria_selected(selected)
                            .tab_index(0)
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::PX4)
                            .cursor_pointer()
                            .text_size(font::UI)
                            .font_weight(font::MEDIUM)
                            .when(!visible, |d| d.text_color(t.faint))
                            .child(
                                gitaverse_ui_theme::Icon::new(if collapsed {
                                    IconName::Folder
                                } else {
                                    IconName::FolderOpen
                                })
                                .size(icon::SMALL)
                                .color(t.muted),
                            )
                            .child(div().truncate().min_w_0().child(name.clone()))
                            .tooltip(gitaverse_ui_theme::widgets::tooltip(
                                "Double-click to rename; Ctrl or Shift click selects more",
                            ))
                            .on_click(cx.listener(
                                move |this, ev: &gpui::ClickEvent, window, cx| {
                                    if ev.click_count() >= 2 {
                                        this.start_rename(
                                            RenameTarget::Group(id),
                                            &rename_name,
                                            window,
                                            cx,
                                        );
                                    } else {
                                        let mode = select_mode(ev.modifiers());
                                        this.select_layer(StackItem::Group(id), mode, cx);
                                    }
                                },
                            )),
                    )
                },
            )
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child(format!("{:.0}%", group.opacity * 100.0)),
            )
            .child(
                IconButton::new(("group-up", key), IconName::North, "Move group up")
                    .size(icon::SMALL)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_editor(cx, |e| e.move_group_up(id));
                    })),
            )
            .child(
                IconButton::new(("group-down", key), IconName::South, "Move group down")
                    .size(icon::SMALL)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_editor(cx, |e| e.move_group_down(id));
                    })),
            )
            .into_any_element()
    }

    /// The layer toolbar: every layer and group operation as a button (pen-only use); a
    /// button that cannot act says why in its tooltip.
    fn layer_toolbar(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let e = &p.editor;
        let d = e.drawing();
        let active = e.active();
        let group = e.selected_group();
        let page = e.notebook().page(e.page()).map(|p| p.id);
        let items: Vec<StackItem> = e.selection().iter().copied().collect();
        let can_group = stack::can_group(d, &items).map_err(|r| r.to_string());
        let can_ungroup = group.ok_or_else(|| "Select a group to ungroup".to_owned());
        let can_merge = stack::can_merge_down(d, active).map_err(|r| r.to_string());
        let can_flatten = match group {
            Some(g) => stack::can_flatten_group(d, g).map_err(|r| r.to_string()),
            None => Err("Select a group to flatten".to_owned()),
        };
        let out_item = group.map_or(StackItem::Layer(active), StackItem::Group);
        let can_move_out = match out_item {
            StackItem::Group(g) => d.group(g).is_some_and(|g| g.parent.is_some()),
            StackItem::Layer(i) => d.layers.get(i).is_some_and(|l| l.group.is_some()),
        };
        let can_delete = match group {
            Some(g) => d.group_range(g).is_some_and(|r| r.len() < d.layers.len()),
            None => d.layers.len() > 1,
        };
        let tool = |id: &'static str,
                    label: &'static str,
                    name: &'static str,
                    icon: IconName,
                    refusal: Option<String>| {
            Button::new(id, label)
                .icon(icon)
                .small()
                .ghost()
                .aria_label(name)
                .title(refusal.clone().unwrap_or_else(|| name.to_owned()))
                .disabled(refusal.is_some())
        };
        div()
            .flex()
            .flex_wrap()
            .gap(space::PX4)
            .child(
                tool(
                    "layer-add",
                    "Add",
                    "Add layer (Ctrl+Shift+N)",
                    IconName::Add,
                    None,
                )
                .shortcut("Control+Shift+N")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run(crate::keys::Command::NewLayer, window, cx);
                })),
            )
            .child(
                tool(
                    "layer-duplicate",
                    "Duplicate",
                    "Duplicate",
                    IconName::ContentCopy,
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| match e.selected_group() {
                        Some(g) => e.duplicate_group(g),
                        None => e.duplicate_layer(e.active()),
                    });
                })),
            )
            .child(
                tool(
                    "layer-group",
                    "Group",
                    "Group layers (Ctrl+G)",
                    IconName::Folder,
                    can_group.err(),
                )
                .shortcut("Control+G")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run(crate::keys::Command::Group, window, cx);
                })),
            )
            .child(
                tool(
                    "layer-ungroup",
                    "Ungroup",
                    "Ungroup (Ctrl+Shift+G)",
                    IconName::FolderOpen,
                    can_ungroup.err(),
                )
                .shortcut("Control+Shift+G")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run(crate::keys::Command::Ungroup, window, cx);
                })),
            )
            .child(
                tool(
                    "layer-merge",
                    "Merge",
                    "Merge down (Ctrl+E)",
                    IconName::CallMerge,
                    can_merge.err(),
                )
                .shortcut("Control+E")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run(crate::keys::Command::MergeDown, window, cx);
                })),
            )
            .child(
                tool(
                    "layer-flatten",
                    "Flatten",
                    "Flatten group",
                    IconName::Inventory2,
                    can_flatten.as_ref().err().cloned(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (Some(g), Some(page)) = (group, page) else {
                        return;
                    };
                    match can_flatten {
                        Ok(0) => {
                            this.with_editor(cx, |e| e.flatten_group(g).is_ok());
                        }
                        Ok(_) => this.ask_delete(DeleteTarget::FlattenGroup(page, g), cx),
                        Err(_) => {}
                    }
                })),
            )
            .child(
                tool(
                    "layer-move-out",
                    "Move out",
                    "Move out of group",
                    IconName::Unarchive,
                    (!can_move_out).then(|| "Not in a group".to_owned()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_editor(cx, |e| e.move_out_of_group(out_item));
                })),
            )
            .child(
                tool(
                    "layer-delete-selected",
                    "Delete",
                    "Delete",
                    IconName::Delete,
                    (!can_delete).then(|| "A page keeps at least one layer".to_owned()),
                )
                .on_click(cx.listener(move |this, _, _, cx| match (group, page) {
                    (Some(g), Some(page)) => this.ask_delete(DeleteTarget::Group(page, g), cx),
                    _ => {
                        this.with_editor(cx, |e| e.delete_layer(e.active()));
                    }
                })),
            )
            .into_any_element()
    }

    /// The confirmation of deleting or flattening a group of the current page, while one
    /// waits.
    fn layer_confirm(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let Mode::Editor(p) = &self.mode else {
            return None;
        };
        let e = &p.editor;
        let d = e.drawing();
        let page = e.notebook().page(e.page()).map(|p| p.id)?;
        let (question, action) = match self.confirm_delete.as_ref()? {
            DeleteTarget::Group(pg, g) if *pg == page => {
                let group = d.group(*g)?;
                let n = d.group_range(*g).map_or(0, |r| r.len());
                (
                    format!(
                        "Delete group “{}” and its {n} layer{}?",
                        group.name,
                        if n == 1 { "" } else { "s" }
                    ),
                    "Delete",
                )
            }
            DeleteTarget::FlattenGroup(pg, g) if *pg == page => {
                let hidden = stack::can_flatten_group(d, *g).ok()?;
                (
                    format!(
                        "{hidden} hidden layer{} will be discarded.",
                        if hidden == 1 { "" } else { "s" }
                    ),
                    "Flatten",
                )
            }
            _ => return None,
        };
        Some(
            div()
                .id("confirm-layers")
                .role(Role::Group)
                .aria_label(question.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::PX6)
                .child(
                    div()
                        .text_size(font::SMALL)
                        .text_color(t.del)
                        .child(question),
                )
                .child(
                    Button::new("confirm-layers-yes", action)
                        .danger()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_delete(cx);
                            // The button goes away with the question: keep the keys
                            // (Ctrl+Z) on the sketchbook.
                            window.focus(&this.focus, cx);
                        })),
                )
                .child(
                    Button::new("confirm-layers-no", "Cancel")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_delete = None;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

/// The left padding of a layers-panel row at `depth` (12 px per level).
fn indent(depth: usize) -> Pixels {
    px(4.0 + 12.0 * depth as f32)
}

/// How a click with `m` held changes the layer selection.
fn select_mode(m: gpui::Modifiers) -> SelectMode {
    if m.shift {
        SelectMode::Range
    } else if m.control || m.platform {
        SelectMode::Toggle
    } else {
        SelectMode::Replace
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
    fn the_size_slider_is_logarithmic_and_inverts() {
        assert!((fraction_to_size(0.0) - MIN_BRUSH_SIZE).abs() < 1e-4);
        assert!((fraction_to_size(1.0) - MAX_BRUSH_SIZE).abs() < 1e-2);
        for size in [0.5, 3.0, 24.0, 200.0] {
            assert!((fraction_to_size(size_to_fraction(size)) - size).abs() / size < 1e-3);
        }
        // The middle of the track is a medium brush, not 250 px.
        assert!(fraction_to_size(0.5) < 20.0);
    }
}
