//! The editor: top bar, tool rail and the canvas (painting and pointer input).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "view and frame sizes are small positive values"
)]

use std::sync::Arc;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, HitboxBehavior,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, RenderImage, Role, ScrollDelta,
    ScrollWheelEvent, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas,
    div, px,
};
use tiny_skia::Pixmap;

use gitaverse_ui_theme::metrics::{control, font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, IconButton, labelled, pane_head, separator_vertical, static_text, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, theme};

use super::{Drag, ImaginationView, Mode};
use crate::editor::{StrokeRefused, Tool};
use crate::keys::Command;
use crate::model::{BrushKind, Rgb8};
use crate::viewport::{FrameStyle, to_render_image};

/// The width of the tool rail.
const RAIL_WIDTH: f32 = 52.0;
/// The size of a tool icon in the rail (logical pixels).
const TOOL_ICON: f32 = 22.0;

pub(super) fn rgb8(c: gpui::Rgba) -> Rgb8 {
    let to8 = |f: f32| (f * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgb8::new(to8(c.r), to8(c.g), to8(c.b))
}

pub(super) fn rgba8(c: gpui::Rgba) -> [u8; 4] {
    let to8 = |f: f32| (f * 255.0).round().clamp(0.0, 255.0) as u8;
    [to8(c.r), to8(c.g), to8(c.b), to8(c.a)]
}

/// A pixmap as a GPUI image with straight alpha (BGRA).
pub(super) fn straight_image(p: &Pixmap) -> Option<Arc<RenderImage>> {
    let mut out = Vec::with_capacity(p.data().len());
    for c in p.pixels() {
        let c = c.demultiply();
        out.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    let buffer = image::RgbaImage::from_raw(p.width(), p.height(), out)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// The tool rail's icon of a brush.
pub(super) const fn brush_icon(brush: BrushKind) -> IconName {
    match brush {
        BrushKind::Pencil => IconName::BrushPencil,
        BrushKind::Ink => IconName::BrushInk,
        BrushKind::Marker => IconName::BrushMarker,
        BrushKind::Airbrush => IconName::BrushAirbrush,
        BrushKind::Eraser => IconName::BrushEraser,
    }
}

fn local(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f32, f32) {
    (
        f32::from(pos.x - bounds.origin.x),
        f32::from(pos.y - bounds.origin.y),
    )
}

impl ImaginationView {
    pub(super) fn render_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let t = *theme(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(self.top_bar(&t, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.tool_rail(&t, cx))
                    .child(self.canvas_area(&t, cx))
                    .child(if self.history_open() {
                        self.history_panel(&t, cx)
                    } else {
                        self.side_panel(&t, window, cx)
                    }),
            )
    }

    fn top_bar(&mut self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let status = self.status.clone();
        let pen = self.pen.as_ref().map(crate::pressure::PenInput::status);
        let saving = self.saving.is_some();
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let e = &pane.editor;
        let title = match &pane.reference.idea {
            Some(idea) => format!("{idea} / {}", pane.reference.name),
            None => pane.reference.name.clone(),
        };
        let zoom = format!("{:.0}%", e.view.zoom * 100.0);
        let rotation = format!("{:.0}°", e.view.rotation_degrees());
        let dirty = e.is_dirty();
        let (can_undo, can_redo, symmetry) = (e.can_undo(), e.can_redo(), e.symmetry());
        let (history, exporting) = (pane.history.is_some(), pane.export.is_some());
        let save_state = if saving {
            "Saving…"
        } else if dirty {
            "Unsaved changes"
        } else {
            "Saved"
        };
        pane_head(t)
            .child(
                IconButton::new("back", IconName::ChevronLeft, "Back to the gallery")
                    .title("Back to the gallery (Esc)")
                    .size(icon::TOOLBAR)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::Escape, window, cx)),
                    ),
            )
            .child(
                labelled("drawing-title", title.clone())
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::BODY)
                    .child(title),
            )
            .child(separator_vertical(t))
            .child(
                IconButton::new("undo", IconName::Undo, "Undo")
                    .title("Undo (Ctrl+Z)")
                    .shortcut("Control+Z")
                    .color(if can_undo { t.text } else { t.faint })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::Undo, window, cx)),
                    ),
            )
            .child(
                IconButton::new("redo", IconName::Redo, "Redo")
                    .title("Redo (Ctrl+Shift+Z)")
                    .shortcut("Control+Shift+Z")
                    .color(if can_redo { t.text } else { t.faint })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::Redo, window, cx)),
                    ),
            )
            .child(separator_vertical(t))
            .child(
                ChipButton::new("symmetry", "Symmetry")
                    .icon(IconName::Difference)
                    .on(symmetry)
                    .title("Y-axis symmetry ruler (Y)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::Symmetry, window, cx)),
                    ),
            )
            .child(
                Button::new("fit", "Fit")
                    .icon(IconName::FilterCenterFocus)
                    .small()
                    .title("Fit to screen (F)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::Fit, window, cx)),
                    ),
            )
            .child(
                IconButton::new("zoom-out", IconName::Remove, "Zoom out")
                    .title("Zoom out (Ctrl+-)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::ZoomOut, window, cx)),
                    ),
            )
            .child(
                static_text("zoom", zoom)
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .min_w(px(38.0))
                    .text_center(),
            )
            .child(
                IconButton::new("zoom-in", IconName::Add, "Zoom in")
                    .title("Zoom in (Ctrl+=)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::ZoomIn, window, cx)),
                    ),
            )
            .child(
                static_text("rotation", rotation)
                    .text_size(font::SMALL)
                    .text_color(t.muted),
            )
            .child(
                IconButton::new("reset-rotation", IconName::RestartAlt, "Reset rotation")
                    .title("Reset rotation (0) — Shift+Space+drag rotates")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(Command::ResetRotation, window, cx);
                    })),
            )
            .child(separator_vertical(t))
            .child(
                ChipButton::new("history", "History")
                    .icon(IconName::History)
                    .on(history)
                    .title("The drawing's git history (H)")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Command::History, window, cx)),
                    ),
            )
            .child(
                ChipButton::new("export", "Export PNG")
                    .icon(IconName::Download)
                    .on(exporting)
                    .title("Export the drawing as a PNG image")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_export(cx))),
            )
            .child(div().flex_1())
            .when_some(pen, |d, pen| {
                d.child(
                    static_text("pen-status", pen)
                        .text_size(font::CAPTION)
                        .text_color(t.faint)
                        .truncate()
                        .min_w_0(),
                )
            })
            .child(
                static_text(
                    "save-status",
                    status
                        .filter(|(_, error)| *error)
                        .map_or_else(|| save_state.to_owned(), |(msg, _)| msg),
                )
                .text_size(font::SMALL)
                .text_color(if self.status.as_ref().is_some_and(|s| s.1) {
                    t.del
                } else {
                    t.muted
                }),
            )
            .into_any_element()
    }

    fn tool_rail(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let tool = pane.editor.tool();
        let alt = pane.alt;
        let mut rail = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(space::PX4)
            .w(px(RAIL_WIDTH))
            .py(space::PX8)
            .border_r_1()
            .border_color(t.line)
            .bg(t.panel);
        let icon_of = |name: IconName, selected: bool| {
            Icon::new(name)
                .size(px(TOOL_ICON))
                .color(if selected { t.accent } else { t.text })
                .into_any_element()
        };
        let shortcuts = ["P", "N", "M", "A", "E"];
        for (i, brush) in BrushKind::ALL.into_iter().enumerate() {
            let selected = tool == Tool::Brush(brush) && !alt;
            let label = format!("{} ({})", brush.label(), shortcuts[i]);
            rail = rail.child(Self::rail_button(
                SharedString::from(format!("tool-{}", brush.as_str())),
                label,
                selected,
                icon_of(brush_icon(brush), selected),
                Command::Select(brush),
                t,
                cx,
            ));
        }
        rail = rail.child(div().h(space::PX1).w(px(RAIL_WIDTH - 16.0)).bg(t.line));
        let filling = tool == Tool::Fill && !alt;
        rail = rail.child(Self::rail_button(
            SharedString::from("tool-fill"),
            "Paint bucket (G)".to_owned(),
            filling,
            icon_of(IconName::PaintBucket, filling),
            Command::Fill,
            t,
            cx,
        ));
        let picking = tool == Tool::Eyedropper || alt;
        rail = rail.child(Self::rail_button(
            SharedString::from("tool-eyedropper"),
            "Eyedropper (I, or hold Alt)".to_owned(),
            picking,
            icon_of(IconName::MyLocation, picking),
            Command::Eyedropper,
            t,
            cx,
        ));
        rail.into_any_element()
    }

    fn rail_button(
        id: SharedString,
        label: String,
        selected: bool,
        content: AnyElement,
        command: Command,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let selector = id.to_string();
        div()
            .id(id)
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_toggled(if selected {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(0)
            .flex()
            .items_center()
            .justify_center()
            .w(px(RAIL_WIDTH - 10.0))
            .h(control::COMMIT_BUTTON_HEIGHT)
            .rounded(radius::CONTROL)
            .cursor_pointer()
            .when(selected, |d| {
                d.bg(t.accent_soft).border_1().border_color(t.accent)
            })
            .when(!selected, |d| d.hover(|s| s.bg(t.surface)))
            .child(content)
            .tooltip(tooltip(label))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
            .into_any_element()
    }

    fn canvas_area(&mut self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        if let Some(compare) = self.compare_view(t) {
            return div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(compare)
                .children(self.export_popover(t, cx))
                .into_any_element();
        }
        let export = self.export_popover(t, cx);
        let entity = cx.entity();
        let style = FrameStyle {
            workspace: rgb8(t.bg),
            outline: rgba8(t.line2),
            ruler: rgba8(t.accent),
        };
        let ring = t.text;
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let outline = match (pane.cursor, pane.editor.tool(), pane.space || pane.alt) {
            (Some(c), Tool::Brush(b), false) => {
                let d = (pane.editor.brush_settings(b).size * pane.editor.view.zoom).max(3.0);
                Some((c, d))
            }
            _ => None,
        };
        div()
            .id("imagination-canvas")
            .debug_selector(|| "imagination-canvas".to_owned())
            .role(Role::Canvas)
            .aria_label("Drawing canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
                        let scale = window.scale_factor();
                        let (image, old) = entity.update(cx, |v, _| v.frame(bounds, scale, style));
                        if let Some(old) = old
                            && let Err(e) = window.drop_image(old)
                        {
                            tracing::debug!(error = %e, "ui.imagination.dropImageFailed");
                        }
                        if let Some(image) = image
                            && let Err(e) = window.paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                image,
                                0,
                                false,
                            )
                        {
                            tracing::debug!(error = %e, "ui.imagination.paintFailed");
                        }
                        register_pointer(&entity, &hitbox, bounds, window);
                    },
                )
                .size_full(),
            )
            .when_some(outline, |d, (c, size)| {
                d.child(
                    div()
                        .absolute()
                        .left(c.x - px(size / 2.0))
                        .top(c.y - px(size / 2.0))
                        .size(px(size))
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::Rgba { a: 0.6, ..ring }),
                )
            })
            .children(export)
            .into_any_element()
    }

    /// The frame to paint, re-composited only when something changed; also returns the
    /// previous frame image so the caller can free its texture.
    fn frame(
        &mut self,
        bounds: Bounds<Pixels>,
        scale: f32,
        style: FrameStyle,
    ) -> (Option<Arc<RenderImage>>, Option<Arc<RenderImage>>) {
        let Some(pane) = self.pane_mut() else {
            return (None, None);
        };
        pane.canvas_bounds = Some(bounds);
        let view = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if !pane.sized {
            pane.editor.view.view = view;
            pane.editor.view.fit();
            pane.sized = true;
            pane.frame_dirty = true;
        } else if pane.editor.view.view != view {
            pane.editor.view.set_view(view);
            pane.frame_dirty = true;
        }
        let size = (
            (view.0 * scale).round() as u32,
            (view.1 * scale).round() as u32,
        );
        if size.0 == 0 || size.1 == 0 {
            return (None, None);
        }
        if size != pane.frame_size {
            pane.frame_size = size;
            pane.frame_dirty = true;
        }
        if !pane.frame_dirty && pane.image.is_some() {
            return (pane.image.clone(), None);
        }
        pane.editor.ensure_cache();
        let active = pane.editor.active();
        let symmetry = pane.editor.symmetry();
        let Some(frame) = pane.viewport.render(
            pane.editor.cache(),
            pane.editor.drawing(),
            active,
            &pane.editor.view,
            scale,
            size,
            style,
            symmetry,
        ) else {
            return (pane.image.clone(), None);
        };
        let image = to_render_image(frame);
        pane.frame_dirty = false;
        let old = match image.clone() {
            Some(img) => pane.image.replace(img),
            None => None,
        };
        (image.or_else(|| pane.image.clone()), old)
    }

    // ------------------------------------------------------------ pointer input

    pub(super) fn canvas_down(
        &mut self,
        ev: &MouseDownEvent,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        window.focus(&self.focus, cx);
        let scale = window.scale_factor();
        let now = Instant::now();
        let window_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
        let p = local(ev.position, bounds);
        let Self { mode, pen, .. } = self;
        let Mode::Editor(pane) = mode else {
            return;
        };
        // The pen's eraser end takes the eraser (macOS); the rail shows it after `changed`.
        if let Some(pen) = pen.as_mut() {
            pen.sync_eraser_end(&mut pane.editor);
        }
        let mut status = None;
        let mut filled = false;
        match ev.button {
            MouseButton::Middle => pane.drag = Some(Drag::Pan(ev.position)),
            MouseButton::Left if pane.space => {
                pane.drag = Some(if pane.shift || ev.modifiers.shift {
                    let c = (pane.editor.view.view.0 * 0.5, pane.editor.view.view.1 * 0.5);
                    Drag::Rotate((p.1 - c.1).atan2(p.0 - c.0))
                } else {
                    Drag::Pan(ev.position)
                });
            }
            MouseButton::Left if pane.editor.tool() == Tool::Eyedropper || ev.modifiers.alt => {
                let q = pane.editor.view.to_canvas(p);
                pane.editor.pick_color(q);
                pane.drag = Some(Drag::Eyedrop);
            }
            MouseButton::Left if pane.editor.tool() == Tool::Fill => {
                let q = pane.editor.view.to_canvas(p);
                match pane.editor.fill_at(q) {
                    Ok(true) => filled = true,
                    Ok(false) => {}
                    Err(_) => status = Some("The active layer is hidden: show it to fill on it"),
                }
            }
            MouseButton::Left => {
                let pen = pen.get_or_insert_with(crate::pressure::PenInput::simulated);
                pen.begin_stroke(window_pos, now);
                let sample = pen.sample(window_pos, scale, now);
                let q = pane.editor.view.to_canvas(p);
                match pane.editor.begin_stroke(q, sample, now) {
                    Ok(()) => pane.drag = Some(Drag::Draw),
                    Err(StrokeRefused::LayerHidden) => {
                        status = Some("The active layer is hidden: show it to draw on it");
                    }
                    Err(StrokeRefused::NotABrush) => {}
                }
            }
            _ => {}
        }
        if let Some(msg) = status {
            self.set_status(msg, true);
        }
        if filled {
            self.edited(cx);
        } else {
            self.changed(cx);
        }
    }

    pub(super) fn pointer_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let scale = window.scale_factor();
        let now = Instant::now();
        let window_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
        let Self { mode, pen, .. } = self;
        let Mode::Editor(pane) = mode else {
            return;
        };
        let Some(bounds) = pane.canvas_bounds else {
            return;
        };
        let p = local(ev.position, bounds);
        let inside = bounds.contains(&ev.position);
        let cursor = inside.then(|| ev.position - bounds.origin);
        let moved_cursor = pane.cursor != cursor;
        pane.cursor = cursor;
        let mut frame = false;
        let mut finished = false;
        let drag = pane.drag;
        // A hovering pen turned round switches between its tip and the eraser (macOS).
        let switched = drag.is_none()
            && pen
                .as_mut()
                .is_some_and(|pen| pen.sync_eraser_end(&mut pane.editor));
        match drag {
            Some(Drag::Draw) => {
                if ev.pressed_button == Some(MouseButton::Left) {
                    let pen = pen.get_or_insert_with(crate::pressure::PenInput::simulated);
                    let sample = pen.sample(window_pos, scale, now);
                    let q = pane.editor.view.to_canvas(p);
                    pane.editor.extend_stroke(q, sample, now);
                } else {
                    // The button went up outside the window.
                    pane.editor.end_stroke();
                    pane.drag = None;
                    finished = true;
                }
                frame = true;
            }
            Some(Drag::Pan(last)) => {
                let d = ev.position - last;
                pane.editor.view.pan_by(f32::from(d.x), f32::from(d.y));
                pane.drag = Some(Drag::Pan(ev.position));
                frame = true;
            }
            Some(Drag::Rotate(last)) => {
                let c = (pane.editor.view.view.0 * 0.5, pane.editor.view.view.1 * 0.5);
                let angle = (p.1 - c.1).atan2(p.0 - c.0);
                pane.editor.view.rotate_about(c, angle - last);
                pane.drag = Some(Drag::Rotate(angle));
                frame = true;
            }
            Some(Drag::Eyedrop) => {
                let q = pane.editor.view.to_canvas(p);
                pane.editor.pick_color(q);
            }
            Some(Drag::Wheel(hue)) => {
                self.wheel_at(ev.position, Some(hue));
            }
            Some(Drag::Slider(s)) if self.slider_at(s, ev.position) => {
                self.edited(cx);
                return;
            }
            Some(Drag::Slider(_)) | None => {}
        }
        if finished {
            self.edited(cx);
        } else if frame {
            self.changed(cx);
        } else if switched || moved_cursor || self.pane_mut().is_some_and(|p| p.drag.is_some()) {
            cx.notify();
        }
    }

    pub(super) fn pointer_up(
        &mut self,
        _ev: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        match pane.drag.take() {
            Some(Drag::Draw) => {
                pane.editor.end_stroke();
                self.edited(cx);
            }
            Some(_) => self.changed(cx),
            None => {}
        }
    }

    pub(super) fn canvas_scroll(
        &mut self,
        ev: &ScrollWheelEvent,
        bounds: Bounds<Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let anchor = local(ev.position, bounds);
        let ctrl = ev.modifiers.control || ev.modifiers.platform;
        match ev.delta {
            ScrollDelta::Lines(l) => {
                if ev.modifiers.shift && !ctrl {
                    pane.editor
                        .view
                        .rotate_about(anchor, l.y.to_radians() * 15.0);
                } else {
                    pane.editor.view.zoom_about(anchor, 1.15f32.powf(l.y));
                }
            }
            ScrollDelta::Pixels(d) => {
                let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                if ctrl {
                    pane.editor.view.zoom_about(anchor, (dy / 200.0).exp());
                } else {
                    pane.editor.view.pan_by(dx, dy);
                }
            }
        }
        self.changed(cx);
    }
}

/// Registers the window-level pointer listeners of the canvas for this frame: presses and
/// wheel turns over the canvas, and every move and release (strokes, pans and slider drags
/// continue outside the canvas).
fn register_pointer(
    entity: &gpui::Entity<ImaginationView>,
    hitbox: &gpui::Hitbox,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(
        move |ev: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble && h.is_hovered(window) {
                e.update(cx, |v, cx| v.canvas_down(ev, bounds, window, cx));
            }
        },
    );
    let e = entity.clone();
    window.on_mouse_event(
        move |ev: &MouseMoveEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble {
                e.update(cx, |v, cx| v.pointer_move(ev, window, cx));
            }
        },
    );
    let e = entity.clone();
    window.on_mouse_event(
        move |ev: &MouseUpEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble {
                e.update(cx, |v, cx| v.pointer_up(ev, window, cx));
            }
        },
    );
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(
        move |ev: &ScrollWheelEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble && h.is_hovered(window) {
                e.update(cx, |v, cx| v.canvas_scroll(ev, bounds, cx));
            }
        },
    );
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
    fn every_brush_has_its_own_icon() {
        let icons: std::collections::BTreeSet<IconName> =
            BrushKind::ALL.into_iter().map(brush_icon).collect();
        assert_eq!(icons.len(), BrushKind::ALL.len());
    }

    #[test]
    fn theme_colours_convert() {
        let c = gpui::Rgba {
            r: 1.0,
            g: 0.5,
            b: 0.0,
            a: 0.25,
        };
        assert_eq!(rgb8(c), Rgb8::new(255, 128, 0));
        assert_eq!(rgba8(c), [255, 128, 0, 64]);
    }
}
