//! The editor: top bar, tool rail and the canvas (painting and pointer input), with the page
//! bar under it.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "view and frame sizes are small positive values"
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Context, Corners, CursorStyle, DispatchPhase, HitboxBehavior,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NavigationDirection, ParentElement as _, PinchEvent, Pixels, Point, RenderImage,
    Role, ScrollDelta, ScrollWheelEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, canvas, div, px,
};
use tiny_skia::Pixmap;

use gitaverse_ui_theme::metrics::{control, font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    ChipButton, IconButton, labelled, pane_head, separator_vertical, static_text, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, theme};

use super::{Drag, ImaginationView, Mode, Press, Spring};
use crate::editor::{StrokeRefused, Tool};
use crate::keys::Command;
use crate::model::{BrushKind, Rgb8};
use crate::navigation::{self, PuckPart};
use crate::transform::ViewTransform;
use crate::viewport::FrameStyle;

/// The width of the tool rail.
const RAIL_WIDTH: f32 = 52.0;
/// How long the zoom stays put before the zoomed-in tiles are drawn at it.
const ZOOM_SETTLE: Duration = Duration::from_millis(300);
/// The size of a tool icon in the rail (logical pixels).
const TOOL_ICON: f32 = 22.0;
/// Below this diameter (view pixels) the hover outline gets a crosshair.
const CROSSHAIR_BELOW: f32 = 8.0;
/// The side of a top-bar navigation button: a target a pen hits easily.
pub(super) const BAR_TARGET: f32 = 30.0;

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
        self.track_page_turn(cx);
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
                    .child(self.canvas_column(&t, window, cx))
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
        let popover = pane.popover;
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
            .child(Self::bar_button(
                "fit",
                IconName::FilterCenterFocus,
                "Fit to screen",
                "Fit the drawing to the screen (F, or double-tap the zoom tool)",
                Command::Fit,
                t,
                cx,
            ))
            .child(Self::bar_button(
                "zoom-out",
                IconName::Remove,
                "Zoom out",
                "Zoom out (Ctrl+-)",
                Command::ZoomOut,
                t,
                cx,
            ))
            .child(
                div()
                    .id("zoom")
                    .debug_selector(|| "zoom".to_owned())
                    .role(Role::Button)
                    .aria_label(format!("Zoom {zoom}: choose a zoom"))
                    .tab_index(0)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(BAR_TARGET))
                    .min_w(px(58.0))
                    .px(space::PX6)
                    .rounded(radius::CONTROL)
                    .border_1()
                    .border_color(t.line)
                    .text_size(font::CODE)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.surface))
                    .child(zoom.clone())
                    .child(Self::bounds_probe("zoom", cx))
                    .tooltip(tooltip("Zoom: Fit, 50%, 100% or 200%"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(super::Popover::Zoom, cx);
                    })),
            )
            .child(Self::bar_button(
                "zoom-in",
                IconName::Add,
                "Zoom in",
                "Zoom in (Ctrl+=)",
                Command::ZoomIn,
                t,
                cx,
            ))
            .child(
                static_text("rotation", format!("Rotation {rotation}"))
                    .text_size(font::CODE)
                    .text_color(t.muted)
                    .ml(space::PX4),
            )
            .child(
                div()
                    .id("reset-rotation")
                    .debug_selector(|| "reset-rotation".to_owned())
                    .role(Role::Button)
                    .aria_label("Reset rotation to 0°")
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .gap(space::PX4)
                    .h(px(BAR_TARGET))
                    .px(space::PX8)
                    .rounded(radius::CONTROL)
                    .border_1()
                    .border_color(t.line)
                    .text_size(font::CODE)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.surface))
                    .child(Icon::new(IconName::RestartAlt).size(px(16.0)).color(t.text))
                    .child("0°")
                    .tooltip(tooltip(
                        "Reset the rotation to 0° (0, or tap with the rotate tool)",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(Command::ResetRotation, window, cx);
                    })),
            )
            .child(separator_vertical(t))
            .child(
                ChipButton::new("pen-settings", "Pen")
                    .icon(IconName::Tune)
                    .on(popover == Some(super::Popover::Pen))
                    .title("Pen pressure: soft or firm, minimum width, preview")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(super::Popover::Pen, cx);
                    })),
            )
            .child(
                ChipButton::new("view-menu", "View")
                    .icon(IconName::Visibility)
                    .on(popover == Some(super::Popover::View))
                    .title("View options: the navigation puck, the page-turn animation, the page spread")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_popover(super::Popover::View, cx);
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
        let picking = tool == Tool::Eyedropper || (alt && !tool.is_navigation());
        rail = rail.child(Self::rail_button(
            SharedString::from("tool-eyedropper"),
            "Eyedropper (I, or hold Alt)".to_owned(),
            picking,
            icon_of(IconName::MyLocation, picking),
            Command::Eyedropper,
            t,
            cx,
        ));
        rail = rail.child(div().h(space::PX1).w(px(RAIL_WIDTH - 16.0)).bg(t.line));
        for (nav, id, label, icon) in [
            (
                Tool::Hand,
                "tool-hand",
                "Hand: drag to pan (V)",
                IconName::NavPan,
            ),
            (
                Tool::Zoom,
                "tool-zoom",
                "Zoom: tap to zoom in, drag up or right; double-tap fits (Z)",
                IconName::NavZoom,
            ),
            (
                Tool::Rotate,
                "tool-rotate",
                "Rotate: drag around the centre, tap resets (R)",
                IconName::NavRotate,
            ),
        ] {
            let selected = tool == nav;
            rail = rail.child(Self::rail_nav_button(
                nav,
                id,
                label,
                selected,
                icon_of(icon, selected),
                t,
                cx,
            ));
        }
        rail.into_any_element()
    }

    /// A navigation tool's rail button: a tap chooses the tool (again: back to the tool before
    /// it), a hold or a drag onto the canvas uses it until the pen lifts.
    fn rail_nav_button(
        tool: Tool,
        id: &'static str,
        label: &'static str,
        selected: bool,
        content: AnyElement,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let command = match tool {
            Tool::Zoom => Command::ZoomTool,
            Tool::Rotate => Command::RotateTool,
            _ => Command::Hand,
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::Button)
            .aria_label(label)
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.rail_nav_down(tool, ev, window, cx);
                }),
            )
            // The pen and the mouse go through the press above; Enter and Space here.
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.is_keyboard() {
                    this.run(command, window, cx);
                }
            }))
            .into_any_element()
    }

    /// A top-bar button for the pen: a [`BAR_TARGET`]-sided target with an icon, an accessible
    /// name and a tooltip.
    fn bar_button(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        title: &'static str,
        command: Command,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .debug_selector(move || format!("icon-button-{id}"))
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(BAR_TARGET))
            .rounded(radius::CONTROL)
            .cursor_pointer()
            .hover(|s| s.bg(t.surface))
            .child(Icon::new(icon).size(px(20.0)).color(t.text))
            .tooltip(tooltip(title))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
            .into_any_element()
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

    pub(super) fn canvas_area(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        if let Some(compare) = self.compare_view(t, cx) {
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
        let outline = self.hover_outline();
        let history = match &self.mode {
            Mode::Editor(pane) => (pane.editor.can_undo(), pane.editor.can_redo()),
            Mode::Gallery => (false, false),
        };
        let puck = self
            .prefs
            .puck
            .then(|| Self::puck(self.prefs.puck_at, history, t, cx));
        let popover = self.canvas_popover(t, window, cx);
        // The pages beside this one: over the canvas, under the page turn (the old page slides
        // away over them) and under the puck and the popovers.
        let spread = self.page_spread(t, cx);
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let turn = pane.turn.as_ref().map(Self::turn_overlay);
        let tool = pane.editor.tool();
        let cursor_style = match (pane.drag, tool) {
            (Some(Drag::Pan(_)), _) => CursorStyle::ClosedHand,
            (None, Tool::Hand) => CursorStyle::OpenHand,
            _ if pane.space => CursorStyle::OpenHand,
            _ => CursorStyle::Crosshair,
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
                        window.set_cursor_style(cursor_style, &hitbox);
                        let scale = window.scale_factor();
                        let (image, old, resized) = entity.update(cx, |v, cx| {
                            let sizing = |v: &Self| match &v.mode {
                                Mode::Editor(p) => Some((p.sized, p.editor.view.view)),
                                Mode::Gallery => None,
                            };
                            let before = sizing(v);
                            let (image, old) = v.frame(bounds, scale, style);
                            v.schedule_settle(cx);
                            (image, old, sizing(v) != before)
                        });
                        if resized {
                            // The page spread was laid out before the first sizing or for the old
                            // pane size: render again (a notify while painting is dropped), so it
                            // shows, and no card lands on the page.
                            let entity = entity.clone();
                            window
                                .on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
                        }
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
            .children(spread)
            .children(turn)
            .when_some(outline, |d, (c, size)| {
                let line = gpui::Rgba { a: 0.7, ..ring };
                // The brush's outline at its real size; a crosshair marks a tiny brush.
                let size = size.max(1.0);
                d.child(
                    div()
                        .absolute()
                        .left(c.x - px(size / 2.0))
                        .top(c.y - px(size / 2.0))
                        .size(px(size))
                        .rounded_full()
                        .border_1()
                        .border_color(line),
                )
                .when(size < CROSSHAIR_BELOW, |d| {
                    let arm = 6.0;
                    d.child(
                        div()
                            .absolute()
                            .left(c.x - px(arm + size / 2.0 + 2.0))
                            .top(c.y)
                            .w(px(2.0 * arm + size + 4.0))
                            .h(px(1.0))
                            .bg(line),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(c.x)
                            .top(c.y - px(arm + size / 2.0 + 2.0))
                            .w(px(1.0))
                            .h(px(2.0 * arm + size + 4.0))
                            .bg(line),
                    )
                })
            })
            .children(puck)
            .children(popover)
            .children(export)
            .into_any_element()
    }

    /// The hover outline of the brush: where the pen is over the canvas (view pixels) and the
    /// brush's diameter there at the current zoom, at the pressure of the stroke being drawn
    /// or, while hovering, at full pressure. `None` without a brush in the hand, off the canvas
    /// or while panning.
    pub fn hover_outline(&self) -> Option<(Point<Pixels>, f32)> {
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let cursor = pane.cursor?;
        if pane.space || pane.alt || !matches!(pane.editor.tool(), Tool::Brush(_)) {
            return None;
        }
        if pane.drag.is_some_and(|d| d != Drag::Draw) {
            return None;
        }
        // Hovering over a page of the spread the pen taps, it does not draw; a stroke dragged
        // over one is still live and keeps its ring.
        let at = (f32::from(cursor.x), f32::from(cursor.y));
        if pane.drag.is_none() && self.spread_slots().iter().any(|s| s.hit.contains(at)) {
            return None;
        }
        let editor = &pane.editor;
        // While drawing, the stroke's pressure (already through the curve); while hovering,
        // full pressure (`brush_diameter` applies the curve).
        let diameter = match editor.live_pressure() {
            Some(pressure) => {
                let brush = editor.current_brush();
                let settings = editor.brush_settings(brush);
                crate::raster::BrushParams::new(brush, settings.size)
                    .with_dynamics(settings.dynamics)
                    .radius(pressure)
                    * 2.0
            }
            None => editor.brush_diameter(1.0),
        };
        Some((cursor, diameter * editor.view.zoom))
    }

    /// Once the zoom has stayed put for [`ZOOM_SETTLE`], tells the viewport and draws again, so
    /// the zoomed-in tiles are drawn at the zoom itself, pixel for pixel, rather than scaled
    /// from the nearest power of √2 (see `Viewport::settle`). A zoom that moves again before
    /// then starts the wait over.
    fn schedule_settle(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        if !pane.viewport.wants_settle() {
            pane.settle_task = None;
            return;
        }
        let bits = pane.viewport.zoom_bits();
        if pane.settle_task.as_ref().is_some_and(|(b, _)| *b == bits) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ZOOM_SETTLE).await;
            this.update(cx, |view, cx| {
                if let Some(pane) = view.pane_mut() {
                    pane.viewport.settle(bits);
                    pane.settle_task = None;
                    pane.frame_dirty = true;
                    cx.notify();
                }
            })
            .ok();
        });
        pane.settle_task = Some((bits, task));
    }

    /// The frame to paint, re-composited only when something changed; also returns the
    /// previous frame image so the caller can free its texture.
    fn frame(
        &mut self,
        bounds: Bounds<Pixels>,
        scale: f32,
        style: FrameStyle,
    ) -> (Option<Arc<RenderImage>>, Option<Arc<RenderImage>>) {
        let spread_on = self.prefs.page_spread;
        let Some(pane) = self.pane_mut() else {
            return (None, None);
        };
        pane.canvas_bounds = Some(bounds);
        let view = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if !pane.sized {
            pane.editor.view.view = view;
            match pane.restore_view.take() {
                // A reopened tab keeps its view (F-020).
                Some((zoom, rotation, pan)) => {
                    pane.editor.view.zoom = zoom;
                    pane.editor.view.rotation = rotation;
                    pane.editor.view.pan = pan;
                }
                None => pane
                    .editor
                    .view
                    .fit_with_side_room(super::spread::fit_room(spread_on, view.0)),
            }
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
        if pane
            .viewport
            .render(
                pane.editor.cache(),
                pane.editor.drawing(),
                active,
                &pane.editor.view,
                scale,
                size,
                style,
                symmetry,
            )
            .is_none()
        {
            return (pane.image.clone(), None);
        }
        let image = pane.viewport.image();
        pane.frame_dirty = false;
        let old = match image.clone() {
            Some(img) => pane.image.replace(img),
            None => None,
        };
        // The page turn still shows the old frame: it is freed when the turn ends.
        let old = old.filter(|o| {
            !pane
                .turn
                .as_ref()
                .is_some_and(|turn| Arc::ptr_eq(&turn.image, o))
        });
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
        // A popover closes when the canvas is touched.
        pane.popover = None;
        let mut status = None;
        let mut edited = false;
        // A barrel button pressed while the tip draws, or a second tip press whose release was
        // lost: the stroke so far is kept (never dropped by the next stroke), and the press
        // takes over.
        if matches!(
            ev.button,
            MouseButton::Middle | MouseButton::Right | MouseButton::Left
        ) && pane.drag == Some(Drag::Draw)
        {
            if ev.button == MouseButton::Left && pane.editor.is_drawing() {
                tracing::info!(
                    reason = "second press",
                    "ui.imagination.strokeFinishedEarly"
                );
            }
            pane.editor.end_stroke();
            if let Some(pen) = pen.as_mut() {
                pen.end_stroke();
            }
            pane.drag = None;
            pane.drag_button = None;
            edited = true;
        }
        let tool = pane.editor.tool();
        let mut drag = None;
        match ev.button {
            // The lower barrel button (or the middle button) pans, hovering or touching.
            MouseButton::Middle => drag = Some(Drag::Pan(ev.position)),
            // The upper barrel button (or the right button): scrubby zoom around the press.
            MouseButton::Right => {
                drag = Some(Drag::Zoom {
                    anchor: p,
                    last: ev.position,
                });
            }
            // Back and Forward (a mouse's side buttons, or a swipe AppKit reports as one, such
            // as a palm on a touch tablet) do nothing while the tip draws.
            MouseButton::Navigate(_) if pane.drag == Some(Drag::Draw) => {}
            MouseButton::Navigate(NavigationDirection::Back) => {
                edited |= pane.editor.undo();
            }
            MouseButton::Navigate(NavigationDirection::Forward) => {
                edited |= pane.editor.redo();
            }
            MouseButton::Left if pane.space => {
                drag = Some(if pane.shift || ev.modifiers.shift {
                    rotate_drag(&pane.editor.view, p)
                } else {
                    Drag::Pan(ev.position)
                });
            }
            MouseButton::Left if tool.is_navigation() => {
                drag = Some(match tool {
                    Tool::Zoom => Drag::Zoom {
                        anchor: p,
                        last: ev.position,
                    },
                    Tool::Rotate => rotate_drag(&pane.editor.view, p),
                    _ => Drag::Pan(ev.position),
                });
                pane.press = Some(Press {
                    at: ev.position,
                    reach: 0.0,
                    zoom: pane.editor.view.zoom,
                    alt: ev.modifiers.alt,
                });
            }
            MouseButton::Left if tool == Tool::Eyedropper || ev.modifiers.alt => {
                let q = pane.editor.view.to_canvas(p);
                pane.editor.pick_color(q);
                drag = Some(Drag::Eyedrop);
            }
            MouseButton::Left if tool == Tool::Fill => {
                let q = pane.editor.view.to_canvas(p);
                match pane.editor.fill_at(q) {
                    Ok(true) => edited = true,
                    Ok(false) => {}
                    Err(StrokeRefused::LayerLocked) => status = Some("The layer is locked"),
                    Err(_) => status = Some("The active layer is hidden: show it to fill on it"),
                }
            }
            MouseButton::Left => {
                let pen = pen.get_or_insert_with(crate::pressure::PenInput::simulated);
                // The brush says whether the stroke shows how the hand presses to draw (the
                // eraser's does not), for "Fit to my hand".
                match tool {
                    Tool::Brush(brush) => pen.begin_brush_stroke(brush, window_pos, now),
                    _ => pen.begin_stroke(window_pos, now),
                }
                let sample = pen.sample(window_pos, scale, now);
                // The event's own time when the side channel has it (`now` is when it was
                // handled, which bunches events dispatched together).
                let when = pen.event_time().unwrap_or(now);
                let q = pane.editor.view.to_canvas(p);
                let refused = pane.editor.begin_stroke(q, sample, when).err();
                if refused.is_some() {
                    // No stroke: the source must not think one is being drawn.
                    pen.cancel_stroke();
                }
                match refused {
                    None => drag = Some(Drag::Draw),
                    Some(StrokeRefused::LayerHidden) => {
                        status = Some("The active layer is hidden: show it to draw on it");
                    }
                    Some(StrokeRefused::LayerLocked) => status = Some("The layer is locked"),
                    Some(StrokeRefused::NotABrush) => {}
                }
            }
        }
        if drag.is_some() {
            pane.drag = drag;
            pane.drag_button = Some(ev.button);
        }
        if let Some(msg) = status {
            self.set_status(msg, true);
        }
        if edited {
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
        let Self {
            mode, pen, prefs, ..
        } = self;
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
        // A navigation tool held on its rail button and dragged onto the canvas: it works
        // from there until the pen lifts.
        if let Some(spring) = pane.spring.as_mut()
            && pane.drag.is_none()
            && inside
            && ev.pressed_button == Some(MouseButton::Left)
        {
            spring.used = true;
            pane.drag = Some(match spring.tool {
                Tool::Zoom => Drag::Zoom {
                    anchor: p,
                    last: ev.position,
                },
                Tool::Rotate => rotate_drag(&pane.editor.view, p),
                _ => Drag::Pan(ev.position),
            });
            pane.drag_button = Some(MouseButton::Left);
        }
        if let Some(press) = pane.press.as_mut() {
            let d = ev.position - press.at;
            press.reach = press.reach.max(f32::from(d.x).hypot(f32::from(d.y)));
        }
        let mut frame = false;
        let mut finished = false;
        let drag = pane.drag;
        // A hovering pen turned round switches between its tip and the eraser (macOS).
        let switched = drag.is_none()
            && pen
                .as_mut()
                .is_some_and(|pen| pen.sync_eraser_end(&mut pane.editor));
        let steps = pane.shift || ev.modifiers.shift;
        match drag {
            Some(Drag::Draw) if !pane.editor.is_drawing() => {
                // The editor no longer has the stroke (Escape): the drag is over, and the
                // stroke that was dropped is not one that measures the hand.
                pane.drag = None;
                pane.drag_button = None;
                if let Some(pen) = pen.as_mut() {
                    pen.cancel_stroke();
                }
                frame = true;
            }
            Some(Drag::Draw) => {
                if ev.pressed_button == Some(MouseButton::Left) {
                    let pen = pen.get_or_insert_with(crate::pressure::PenInput::simulated);
                    let sample = pen.sample(window_pos, scale, now);
                    let when = pen.event_time().unwrap_or(now);
                    let q = pane.editor.view.to_canvas(p);
                    pane.editor.extend_stroke(q, sample, when);
                    // The press matched no pressure; the first sample with some came now.
                    if let Some(first) = pen.take_first_pressure() {
                        pane.editor.correct_first_pressure(first);
                    }
                } else {
                    // The button went up outside the window.
                    pane.editor.end_stroke();
                    if let Some(pen) = pen.as_mut() {
                        pen.end_stroke();
                    }
                    pane.drag = None;
                    pane.drag_button = None;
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
            Some(Drag::Rotate { last, raw }) => {
                let v = &mut pane.editor.view;
                let c = (v.view.0 * 0.5, v.view.1 * 0.5);
                let angle = navigation::angle_around(c, p);
                let raw = raw + navigation::angle_delta(last, angle);
                rotate_to(v, raw, steps);
                pane.drag = Some(Drag::Rotate { last: angle, raw });
                frame = true;
            }
            Some(Drag::Zoom { anchor, last }) => {
                let d = ev.position - last;
                let factor = navigation::scrub_factor(f32::from(d.x), f32::from(d.y));
                pane.editor.view.zoom_about(anchor, factor);
                pane.drag = Some(Drag::Zoom {
                    anchor,
                    last: ev.position,
                });
                frame = true;
            }
            Some(Drag::PuckZoom(last)) => {
                let v = &mut pane.editor.view;
                let c = (v.view.0 * 0.5, v.view.1 * 0.5);
                v.zoom_about(
                    c,
                    navigation::vertical_zoom_factor(f32::from(ev.position.y - last.y)),
                );
                pane.drag = Some(Drag::PuckZoom(ev.position));
                frame = true;
            }
            Some(Drag::PuckTwist { centre, last, raw }) => {
                let v = &mut pane.editor.view;
                let angle = navigation::angle_around(centre, p);
                let raw = raw + navigation::angle_delta(last, angle);
                rotate_to(v, raw, steps);
                pane.drag = Some(Drag::PuckTwist {
                    centre,
                    last: angle,
                    raw,
                });
                frame = true;
            }
            Some(Drag::PuckMove { grab }) => {
                // The layout keeps the puck inside the canvas; the place is clamped the same.
                let origin = (p.0 - grab.0, p.1 - grab.1);
                prefs.puck_at = navigation::PuckPlace::from_origin(origin, pane.editor.view.view);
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
            Some(Drag::Slider(_)) => self.changed(cx),
            None => {}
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
        ev: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let scale = window.scale_factor();
        let Self { mode, pen, .. } = self;
        let Mode::Editor(pane) = mode else {
            return;
        };
        // A press on a navigation tool's rail button ends with the pen: when the pen went on
        // to drag on the canvas, the tool before it comes back; a tap keeps the tool (or, when
        // it was already in the hand, goes back to the tool before it).
        let mut changed = false;
        if ev.button == MouseButton::Left
            && let Some(spring) = pane.spring.take()
        {
            if spring.used {
                pane.editor.set_tool(spring.before);
            } else if spring.before == spring.tool {
                pane.editor.toggle_navigation(spring.tool);
            }
            changed = true;
        }
        // A drag ends when the button that started it goes up (a barrel button released while
        // the tip stays down ends its pan or zoom, not the other way round).
        if pane.drag.is_some() && pane.drag_button.is_some_and(|b| b != ev.button) {
            if changed {
                self.changed(cx);
            }
            return;
        }
        pane.drag_button = None;
        // A tap with a navigation tool: zoom in (out with Alt or the toggle) around the tapped
        // point, or reset the rotation.
        let press = pane.press.take();
        let drag = pane.drag.take();
        if let Some(press) = press
            && navigation::is_tap(press.reach)
        {
            let v = &mut pane.editor.view;
            match drag {
                Some(Drag::Zoom { anchor, .. }) => {
                    // Undo the drag's tiny scrub, then one step.
                    v.zoom_about(anchor, press.zoom / v.zoom.max(1e-3));
                    let out = press.alt || pane.zoom_out;
                    let step = if out {
                        1.0 / navigation::TAP_ZOOM
                    } else {
                        navigation::TAP_ZOOM
                    };
                    v.zoom_about(anchor, step);
                }
                Some(Drag::Rotate { .. }) => v.reset_rotation(),
                _ => {}
            }
        }
        match drag {
            Some(Drag::Draw) => {
                // Where the pen lifted, when the last move did not get there.
                if let Some(bounds) = pane.canvas_bounds {
                    let q = pane.editor.view.to_canvas(local(ev.position, bounds));
                    if pane
                        .editor
                        .last_raw_point()
                        .is_some_and(|r| (r.0 - q.0).hypot(r.1 - q.1) > 1e-3)
                    {
                        let now = Instant::now();
                        let window_pos = (f32::from(ev.position.x), f32::from(ev.position.y));
                        let pen = pen.get_or_insert_with(crate::pressure::PenInput::simulated);
                        let sample = pen.sample(window_pos, scale, now);
                        let when = pen.event_time().unwrap_or(now);
                        pane.editor.extend_stroke(q, sample, when);
                        if let Some(first) = pen.take_first_pressure() {
                            pane.editor.correct_first_pressure(first);
                        }
                    }
                }
                pane.editor.end_stroke();
                if let Some(pen) = pen.as_mut() {
                    pen.end_stroke();
                }
                self.edited(cx);
            }
            Some(Drag::PuckMove { .. }) => {
                self.schedule_prefs_save(cx);
                cx.notify();
            }
            Some(_) => self.changed(cx),
            None if changed => self.changed(cx),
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
            // A mouse wheel: zoom around the pointer (Shift: rotate).
            ScrollDelta::Lines(l) => {
                if ev.modifiers.shift && !ctrl {
                    pane.editor
                        .view
                        .rotate_about(anchor, l.y.to_radians() * 15.0);
                } else {
                    pane.editor.view.zoom_about(anchor, 1.15f32.powf(l.y));
                }
            }
            // A trackpad: two fingers pan; Ctrl or Cmd zooms around the pointer.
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

    /// A trackpad pinch: zoom around the gesture's centre.
    pub(super) fn canvas_pinch(
        &mut self,
        ev: &PinchEvent,
        bounds: Bounds<Pixels>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let anchor = local(ev.position, bounds);
        let factor = (1.0 + ev.delta).clamp(0.5, 2.0);
        if factor.is_finite() && (factor - 1.0).abs() > f32::EPSILON {
            pane.editor.view.zoom_about(anchor, factor);
            self.changed(cx);
        }
    }

    /// A press on a navigation tool's rail button (see [`Spring`]): the tool is in the hand at
    /// once, so the pen can go straight on to drag on the canvas with it; a double tap on the
    /// zoom tool fits the drawing to the screen.
    pub(super) fn rail_nav_down(
        &mut self,
        tool: Tool,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        window.focus(&self.focus, cx);
        let spread_on = self.prefs.page_spread;
        let Some(pane) = self.pane_mut() else {
            return;
        };
        if tool == Tool::Zoom && ev.click_count >= 2 {
            pane.editor.set_tool(Tool::Zoom);
            let width = pane.editor.view.view.0;
            pane.editor
                .view
                .fit_with_side_room(super::spread::fit_room(spread_on, width));
            pane.spring = None;
            self.changed(cx);
            return;
        }
        let before = pane.editor.tool();
        pane.spring = Some(Spring {
            tool,
            before,
            used: false,
        });
        if before != tool {
            pane.editor.set_tool(tool);
        }
        self.changed(cx);
    }

    /// A press on the navigation puck: its centre pans, the top and bottom of its ring zoom,
    /// the left and right twist, its grip moves it (a double tap on the grip puts it back in
    /// the corner).
    pub(super) fn puck_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        window.focus(&self.focus, cx);
        let place = self.prefs.puck_at;
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let Some(bounds) = pane.canvas_bounds else {
            return;
        };
        let p = local(ev.position, bounds);
        let view = pane.editor.view.view;
        let puck = navigation::Puck::placed(view, place);
        let drag = match puck.hit(p) {
            Some(PuckPart::Centre) => Drag::Pan(ev.position),
            Some(PuckPart::ZoomRing) => Drag::PuckZoom(ev.position),
            Some(PuckPart::TwistRing) => Drag::PuckTwist {
                centre: puck.centre,
                last: navigation::angle_around(puck.centre, p),
                raw: pane.editor.view.rotation,
            },
            Some(PuckPart::Grip) if ev.click_count >= 2 => {
                pane.popover = None;
                cx.stop_propagation();
                self.reset_puck_place(cx);
                return;
            }
            Some(PuckPart::Grip) => {
                let origin = place.origin(view);
                Drag::PuckMove {
                    grab: (p.0 - origin.0, p.1 - origin.1),
                }
            }
            None => return,
        };
        pane.popover = None;
        pane.drag = Some(drag);
        pane.drag_button = Some(MouseButton::Left);
        cx.stop_propagation();
        self.changed(cx);
    }
}

/// A rotation drag starting at `p` (view pixels), around the view centre.
fn rotate_drag(view: &ViewTransform, p: (f32, f32)) -> Drag {
    let c = (view.view.0 * 0.5, view.view.1 * 0.5);
    Drag::Rotate {
        last: navigation::angle_around(c, p),
        raw: view.rotation,
    }
}

/// Rotates the view around its centre to the unsnapped rotation `raw`, snapped to 15° steps
/// with Shift and lightly onto right angles otherwise.
fn rotate_to(view: &mut ViewTransform, raw: f32, steps: bool) {
    let target = navigation::snap_rotation(raw, steps);
    let c = (view.view.0 * 0.5, view.view.1 * 0.5);
    let by = navigation::angle_delta(view.rotation, target);
    view.rotate_about(c, by);
    view.rotation = target;
}

/// Registers the window-level pointer listeners of the canvas for this frame: presses, wheel
/// turns and pinches over the canvas, and every move and release (strokes, pans and slider
/// drags continue outside the canvas).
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
            // Not `is_hovered`: the page spread's cards block presses but not the wheel.
            if phase == DispatchPhase::Bubble && h.should_handle_scroll(window) {
                e.update(cx, |v, cx| v.canvas_scroll(ev, bounds, cx));
            }
        },
    );
    let (e, h) = (entity.clone(), hitbox.clone());
    window.on_mouse_event(
        move |ev: &PinchEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble && h.should_handle_scroll(window) {
                e.update(cx, |v, cx| v.canvas_pinch(ev, bounds, cx));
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
