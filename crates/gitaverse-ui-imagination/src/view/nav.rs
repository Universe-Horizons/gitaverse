//! Pen-only navigation in the editor: the navigation puck over the canvas's bottom-right
//! corner, and the side panel's section for the hand, zoom and rotate tools.
//!
//! The puck ([`crate::navigation::Puck`]) is one round control: its centre pans, the top and
//! bottom of its ring zoom with a vertical drag, its left and right sides rotate with a twist,
//! and the Fit and 100% buttons under it reset the zoom. It is semi-transparent and can be
//! hidden from the View menu; the choice is kept in the settings.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "widget sizes are small positive values"
)]

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, px,
};

use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{ChipButton, eyebrow, static_text, tooltip};
use gitaverse_ui_theme::{Icon, IconName, Theme};

use super::{ImaginationView, Mode};
use crate::editor::Tool;
use crate::keys::Command;
use crate::navigation::{PUCK_BUTTONS, PUCK_CENTRE, PUCK_MARGIN, PUCK_RADIUS};

/// The puck's accessible name: what each part does.
const PUCK_LABEL: &str = "Navigation puck: drag the centre to pan, the top or bottom of the \
                          ring to zoom, its left or right side to rotate";

/// The name of a tool, as the rail and the side panel say it.
pub(super) fn tool_label(tool: Tool) -> &'static str {
    match tool {
        Tool::Brush(b) => b.label(),
        Tool::Eyedropper => "Eyedropper",
        Tool::Fill => "Paint bucket",
        Tool::Hand => "Hand",
        Tool::Zoom => "Zoom",
        Tool::Rotate => "Rotate",
    }
}

impl ImaginationView {
    /// A pill button of the puck or the navigation section: at least 28 px high for a pen.
    fn nav_pill(
        id: &'static str,
        label: &'static str,
        title: &'static str,
        command: Command,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::Button)
            .aria_label(title)
            .tab_index(0)
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .px(space::PX6)
            .rounded(radius::CONTROL)
            .border_1()
            .border_color(t.line2)
            .bg(t.raised)
            .text_size(font::SMALL)
            .text_color(t.text)
            .cursor_pointer()
            .hover(|s| s.bg(t.surface))
            .child(label)
            .tooltip(tooltip(title))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
            .into_any_element()
    }

    /// The navigation puck and its Fit and 100% buttons, over the canvas's bottom-right corner.
    pub(super) fn puck(t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let r = PUCK_RADIUS;
        let centre = r * PUCK_CENTRE;
        let veil = |c: gpui::Rgba, a: f32| gpui::Rgba { a, ..c };
        let mark = |icon: IconName| Icon::new(icon).size(px(16.0)).color(t.muted);
        let ring = div()
            .id("nav-puck")
            .debug_selector(|| "nav-puck".to_owned())
            .role(Role::Group)
            .aria_label(PUCK_LABEL)
            .occlude()
            .relative()
            .size(px(2.0 * r))
            .rounded_full()
            .bg(veil(t.panel, 0.72))
            .border_1()
            .border_color(veil(t.line2, 0.9))
            .shadow(t.shadow())
            .cursor_pointer()
            .opacity(0.85)
            .hover(|s| s.opacity(1.0))
            // Zoom marks on the top and bottom of the ring, twist marks on its sides.
            .child(
                div()
                    .absolute()
                    .top(px(4.0))
                    .left(px(r - 8.0))
                    .child(mark(IconName::Add)),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(4.0))
                    .left(px(r - 8.0))
                    .child(mark(IconName::Remove)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(3.0))
                    .top(px(r - 8.0))
                    .child(mark(IconName::NavRotate)),
            )
            .child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .top(px(r - 8.0))
                    .child(mark(IconName::NavRotate)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(r - centre))
                    .top(px(r - centre))
                    .size(px(2.0 * centre))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(veil(t.raised, 0.92))
                    .border_1()
                    .border_color(t.line2)
                    .child(Icon::new(IconName::NavPan).size(px(18.0)).color(t.text)),
            )
            .tooltip(tooltip(
                "Drag the centre to pan · the top or bottom to zoom · the sides to rotate",
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| this.puck_down(ev, window, cx)),
            );
        div()
            .absolute()
            .right(px(PUCK_MARGIN))
            .bottom(px(PUCK_MARGIN))
            .w(px(2.0 * r))
            .flex()
            .flex_col()
            .child(ring)
            .child(
                div()
                    .id("nav-puck-buttons")
                    .occlude()
                    .flex()
                    .items_end()
                    .gap(space::PX4)
                    .h(px(PUCK_BUTTONS))
                    .child(Self::nav_pill(
                        "puck-fit",
                        "Fit",
                        "Fit the drawing to the screen (F)",
                        Command::Fit,
                        t,
                        cx,
                    ))
                    .child(Self::nav_pill(
                        "puck-actual",
                        "100%",
                        "Zoom to 100% (1)",
                        Command::ActualSize,
                        t,
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// The side panel's section while a navigation tool is in the hand: what it does, its
    /// options, and the way back to the tool before it.
    pub(super) fn nav_section(&self, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let Mode::Editor(p) = &self.mode else {
            return div().into_any_element();
        };
        let tool = p.editor.tool();
        let back = p.editor.previous_tool();
        let zoom_out = p.zoom_out;
        let (title, help) = match tool {
            Tool::Zoom => (
                "Zoom tool",
                "Tap to zoom in around the pen (with Alt or \"Tap zooms out\": out). Drag up or \
                 right to zoom in, down or left to zoom out. Double-tap the tool to fit.",
            ),
            Tool::Rotate => (
                "Rotate tool",
                "Drag around the centre of the canvas to turn it. It rests on 0°, 90°, 180° and \
                 270°; hold Shift for 15° steps. Tap to go back to 0°.",
            ),
            _ => (
                "Hand tool",
                "Drag to move the canvas. The pen's lower button pans with any tool, its upper \
                 button zooms.",
            ),
        };
        let mut section = div()
            .flex()
            .flex_col()
            .gap(space::PX10)
            .child(eyebrow(title, t))
            .child(
                static_text("nav-help", help)
                    .text_size(font::CAPTION)
                    .text_color(t.faint),
            );
        if tool == Tool::Zoom {
            let mut taps = div().flex().items_center().gap(space::PX6);
            for (out, label, id) in [
                (false, "Tap zooms in", "zoom-tap-in"),
                (true, "Tap zooms out", "zoom-tap-out"),
            ] {
                taps = taps.child(
                    ChipButton::new(id, label)
                        .on(zoom_out == out)
                        .title(if out {
                            "A tap zooms out"
                        } else {
                            "A tap zooms in"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.pane_mut() {
                                p.zoom_out = out;
                            }
                            this.changed(cx);
                        })),
                );
            }
            section = section.child(taps).child(
                div()
                    .flex()
                    .gap(space::PX6)
                    .child(Self::nav_pill(
                        "nav-fit",
                        "Fit",
                        "Fit the drawing to the screen (F)",
                        Command::Fit,
                        t,
                        cx,
                    ))
                    .child(Self::nav_pill(
                        "nav-actual",
                        "100%",
                        "Zoom to 100% (1)",
                        Command::ActualSize,
                        t,
                        cx,
                    )),
            );
        }
        if tool == Tool::Rotate {
            section = section.child(div().flex().child(Self::nav_pill(
                "nav-reset-rotation",
                "Reset to 0°",
                "Reset the rotation to 0° (0)",
                Command::ResetRotation,
                t,
                cx,
            )));
        }
        let back_label = format!("Back to {}", tool_label(back));
        section
            .child(
                div()
                    .id("nav-back")
                    .debug_selector(|| "nav-back".to_owned())
                    .role(Role::Button)
                    .aria_label(back_label.clone())
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(space::PX6)
                    .h(px(32.0))
                    .rounded(radius::CONTROL)
                    .bg(t.accent_soft)
                    .border_1()
                    .border_color(t.accent)
                    .text_size(font::CODE)
                    .cursor_pointer()
                    .child(Icon::new(rail_icon(back)).size(px(16.0)).color(t.text))
                    .child(back_label)
                    .tooltip(tooltip("One tap brings back the tool you drew with"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.pane_mut() {
                            p.editor.set_tool(back);
                        }
                        this.changed(cx);
                    })),
            )
            .into_any_element()
    }
}

/// The rail's icon of a tool.
fn rail_icon(tool: Tool) -> IconName {
    match tool {
        Tool::Brush(b) => super::canvas::brush_icon(b),
        Tool::Eyedropper => IconName::MyLocation,
        Tool::Fill => IconName::PaintBucket,
        Tool::Hand => IconName::NavPan,
        Tool::Zoom => IconName::NavZoom,
        Tool::Rotate => IconName::NavRotate,
    }
}
