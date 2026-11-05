//! "Export PNG": the drawing's visible layers flattened into a PNG file the user picks with the
//! platform's save dialog, at 1× or 2× the canvas size, on its paper or transparent.
//!
//! The image is drawn and encoded on GPUI's background executor ([`crate::export`]) and written
//! through the view's [`ImaginationFs`] (atomically, like a drawing).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, div, px,
};

use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, ChipButton, eyebrow, static_text};
use gitaverse_ui_theme::{IconName, Theme};

use super::{ImaginationView, Mode};
use crate::export::{ExportOptions, SCALES, export_png};
use crate::storage::ImaginationFs;

/// The export popover's width.
const POPOVER_WIDTH: f32 = 260.0;

impl ImaginationView {
    /// The export options while the popover is open.
    pub fn export_options(&self) -> Option<ExportOptions> {
        match &self.mode {
            Mode::Editor(p) => p.export,
            Mode::Gallery => None,
        }
    }

    /// Writes exports through `fs` instead of the sketchbook's (the demo's sketchbook is in
    /// memory, its exports go to disk).
    #[must_use]
    pub fn with_export_fs(mut self, fs: Arc<dyn ImaginationFs>) -> Self {
        self.export_fs = Some(fs);
        self
    }

    /// Opens or closes the export popover.
    pub fn toggle_export(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.export = match p.export {
                Some(_) => None,
                None => Some(ExportOptions::default()),
            };
        }
        self.changed(cx);
    }

    /// Sets the export's options (while the popover is open).
    pub fn set_export_options(&mut self, options: ExportOptions, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut().filter(|p| p.export.is_some()) {
            p.export = Some(options);
        }
        cx.notify();
    }

    /// Asks where to save with the platform's dialog, then exports there.
    pub fn export_with_dialog(&mut self, cx: &mut Context<'_, Self>) {
        let Some(name) = self.open_drawing().map(|r| format!("{}.png", r.name)) else {
            return;
        };
        let chosen = cx.prompt_for_new_path(&self.repo_root, Some(&name));
        cx.spawn(async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(e)) => {
                    this.update(cx, |view, cx| {
                        view.set_status(format!("Could not open the save dialog: {e}"), true);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            this.update(cx, |view, cx| view.export_to(path, cx)).ok();
        })
        .detach();
    }

    /// Exports the open drawing to `path` with the popover's options (or the defaults).
    pub fn export_to(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        let fs = self
            .export_fs
            .clone()
            .unwrap_or_else(|| Arc::clone(self.library.fs()));
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let options = pane.export.take().unwrap_or_default();
        let drawing = pane.editor.drawing().clone();
        let shown = path.display().to_string();
        cx.spawn(async move |this, cx| {
            let written = cx
                .background_spawn(async move {
                    let png = export_png(&drawing, options)
                        .ok_or_else(|| "The image could not be drawn".to_owned())?;
                    fs.write_atomic(path, png).await.map_err(|e| e.message)
                })
                .await;
            this.update(cx, |view, cx| {
                match written {
                    Ok(()) => view.set_status(format!("Exported {shown}"), false),
                    Err(e) => view.set_status(format!("Could not export {shown}: {e}"), true),
                }
                view.changed(cx);
            })
            .ok();
        })
        .detach();
        self.changed(cx);
    }

    /// The export popover over the canvas's top right corner, while it is open.
    pub(super) fn export_popover(
        &self,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let options = pane.export?;
        let d = pane.editor.drawing();
        let size = format!(
            "{} × {} px",
            d.width * options.scale,
            d.height * options.scale
        );
        let mut scales = div().flex().gap(space::PX4);
        for scale in SCALES {
            scales = scales.child(
                ChipButton::new(
                    gpui::SharedString::from(format!("export-scale-{scale}")),
                    format!("{scale}×"),
                )
                .on(options.scale == scale)
                .title(format!("Export at {scale}× the canvas size"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export_options(ExportOptions { scale, ..options }, cx);
                })),
            );
        }
        Some(
            div()
                .id("export-popover")
                .debug_selector(|| "export-popover".to_owned())
                .role(Role::Group)
                .aria_label("Export PNG")
                .absolute()
                .top(space::PX8)
                .right(space::PX8)
                .w(px(POPOVER_WIDTH))
                .flex()
                .flex_col()
                .gap(space::PX10)
                .p(space::PX12)
                .rounded(radius::MENU)
                .bg(t.raised)
                .border_1()
                .border_color(t.line2)
                .shadow(t.shadow())
                .child(eyebrow("Export PNG", t))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(font::SMALL)
                        .child(div().text_color(t.muted).child("Scale"))
                        .child(scales),
                )
                .child(
                    ChipButton::new("export-transparent", "Transparent background")
                        .on(options.transparent)
                        .title("Leave the paper out")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_export_options(
                                ExportOptions {
                                    transparent: !options.transparent,
                                    ..options
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    static_text("export-size", format!("Visible layers, {size}"))
                        .text_size(font::CAPTION)
                        .text_color(t.faint),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(space::PX6)
                        .child(
                            Button::new("export-cancel", "Cancel")
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_export(cx);
                                    window.focus(&this.focus, cx);
                                })),
                        )
                        .child(
                            Button::new("export-save", "Export…")
                                .icon(IconName::Download)
                                .primary()
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.export_with_dialog(cx);
                                    window.focus(&this.focus, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
