//! The page strip: the open drawing's pages as thumbnail cards between the tool rail and the
//! canvas, with every page operation as a button (pen-only use): show, add, duplicate,
//! rename (double-click), move up or down and delete (confirmed; Ctrl+Z brings it back).
//!
//! The current page's thumbnail is drawn from the layer cache a moment after the last edit;
//! the other pages' are drawn without it on GPUI's background executor, again whenever a
//! page's revision moves on ([`crate::editor::Editor::page_revision`]).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive values"
)]

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, div, img, px,
};

use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{Button, IconButton, eyebrow, field, scroll_area};
use gitaverse_ui_theme::{Icon, IconName, Theme};

use super::canvas::straight_image;
use super::{DeleteTarget, ImaginationView, Mode, RenameTarget};
use crate::model::PageId;

/// The page strip's width.
pub(super) const STRIP_WIDTH: f32 = 136.0;
/// A page card's thumbnail box.
const THUMB_BOX: (f32, f32) = (112.0, 84.0);
/// The current page's thumbnail waits this long after the last edit.
pub(super) const PAGE_THUMB_DELAY: Duration = Duration::from_millis(500);

/// The pixel size of a thumbnail of a `width` × `height` canvas: it fits the card's box at
/// 2× (sharp on a high-density screen).
pub(crate) fn thumb_size(width: u32, height: u32) -> (u32, u32) {
    let (bw, bh) = (THUMB_BOX.0 * 2.0, THUMB_BOX.1 * 2.0);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (bw / w).min(bh / h);
    (
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    )
}

impl ImaginationView {
    /// Draws the page thumbnails that are out of date: the current page from the layer cache
    /// a moment after the last edit, the others in the background.
    pub(crate) fn sync_page_thumbs(&mut self, cx: &mut Context<'_, Self>) {
        let mut retired = Vec::new();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        // Forget the pages that are gone.
        let ids: Vec<PageId> = e.notebook().pages.iter().map(|p| p.id).collect();
        pane.page_thumbs.retain(|id, (_, image)| {
            let keep = ids.contains(id);
            if !keep {
                retired.push(image.clone());
            }
            keep
        });
        let current = e.page();
        let stale: Vec<(PageId, u64, crate::model::Drawing)> = e
            .notebook()
            .pages
            .iter()
            .enumerate()
            .filter(|&(i, p)| {
                i != current
                    && pane
                        .page_thumbs
                        .get(&p.id)
                        .is_none_or(|(rev, _)| *rev != e.page_revision(i))
            })
            .map(|(i, p)| (p.id, e.page_revision(i), p.drawing.clone()))
            .collect();
        let current_stale = e.notebook().page(current).is_some_and(|p| {
            pane.page_thumbs
                .get(&p.id)
                .is_none_or(|(rev, _)| *rev != e.page_revision(current))
        });
        if current_stale {
            // At once for a page never drawn, else after the edits settle.
            let first = e
                .notebook()
                .page(current)
                .is_none_or(|p| !pane.page_thumbs.contains_key(&p.id));
            pane.page_thumb_timer = Some(cx.spawn(async move |this, cx| {
                if !first {
                    cx.background_executor().timer(PAGE_THUMB_DELAY).await;
                }
                this.update(cx, Self::draw_current_thumb).ok();
            }));
        }
        if !stale.is_empty() {
            pane.page_thumb_task = Some(cx.spawn(async move |this, cx| {
                for (id, rev, drawing) in stale {
                    let image = cx
                        .background_spawn(async move {
                            let (w, h) = thumb_size(drawing.width, drawing.height);
                            let pixmap = crate::export::thumbnail(&drawing, w.max(h))?;
                            straight_image(&pixmap)
                        })
                        .await;
                    let Some(image) = image else { continue };
                    let alive = this.update(cx, |view, cx| {
                        let mut old = None;
                        if let Some(p) = view.pane_mut() {
                            old = p.page_thumbs.insert(id, (rev, image));
                        }
                        view.retired.extend(old.map(|(_, i)| i));
                        cx.notify();
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            }));
        }
        self.retired.extend(retired);
    }

    /// Draws the current page's thumbnail from the layer cache.
    fn draw_current_thumb(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        pane.page_thumb_timer = None;
        let e = &mut pane.editor;
        if e.is_drawing() {
            // Not while a stroke is being drawn: after the next edit.
            return;
        }
        e.ensure_cache();
        let index = e.page();
        let Some(id) = e.notebook().page(index).map(|p| p.id) else {
            return;
        };
        let rev = e.page_revision(index);
        let d = e.drawing();
        let (w, h) = thumb_size(d.width, d.height);
        let Some(image) = e
            .cache()
            .flatten_scaled(d, w, h)
            .and_then(|p| straight_image(&p))
        else {
            return;
        };
        let old = pane.page_thumbs.insert(id, (rev, image));
        self.retired.extend(old.map(|(_, i)| i));
        cx.notify();
    }

    /// Asks to confirm deleting page `index` (the only page cannot be deleted).
    pub fn ask_delete_page(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let id = self
            .editor()
            .filter(|e| e.page_count() > 1)
            .and_then(|e| e.notebook().page(index))
            .map(|p| p.id);
        if let Some(id) = id {
            self.ask_delete(DeleteTarget::Page(id), cx);
        }
    }

    /// The page strip, when it is shown.
    pub(super) fn page_strip(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        if !self.prefs.pages_strip {
            return None;
        }
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let e = &pane.editor;
        let n = e.page_count();
        let current = e.page();
        let mut list = div()
            .id("page-list")
            .debug_selector(|| "page-list".to_owned())
            .role(Role::List)
            .aria_label("Pages")
            .flex()
            .flex_col()
            .gap(space::PX8);
        for (i, page) in e.notebook().pages.iter().enumerate() {
            let is_current = i == current;
            let id = page.id;
            let name = page.name.clone();
            let label = format!(
                "Page {}: {}{}",
                i + 1,
                name,
                if is_current { ", current" } else { "" }
            );
            let picture: AnyElement = match pane.page_thumbs.get(&id) {
                Some((_, image)) => img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => Icon::new(IconName::HourglassTop)
                    .size(icon::DEFAULT)
                    .color(t.faint)
                    .into_any_element(),
            };
            let renaming = self
                .rename
                .as_ref()
                .filter(|r| r.target == RenameTarget::Page(id))
                .map(|r| r.input.clone());
            let confirming = self.confirm_delete == Some(DeleteTarget::Page(id));
            let selector = format!("page-{i}");
            let rename_name = name.clone();
            let card = div()
                .id(("page-card", i))
                .debug_selector(move || selector.clone())
                .role(Role::ListItem)
                .aria_label(label)
                .aria_selected(is_current)
                .tab_index(0)
                .flex()
                .flex_col()
                .gap(space::PX4)
                .p(space::PX4)
                .rounded(radius::ROW)
                .border_1()
                .border_color(if is_current { t.accent } else { t.line })
                .when(is_current, |d| d.bg(t.accent_soft))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(THUMB_BOX.0))
                        .h(px(THUMB_BOX.1))
                        .rounded(radius::XS)
                        .overflow_hidden()
                        .bg(t.surface)
                        .child(picture),
                )
                .when_some(renaming, |d, input| d.child(field(&input, "Page name", t)))
                .when(
                    self.rename
                        .as_ref()
                        .is_none_or(|r| r.target != RenameTarget::Page(id)),
                    |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(font::SMALL)
                                .when(is_current, |d| d.font_weight(font::SEMIBOLD))
                                .child(name.clone()),
                        )
                    },
                )
                .child(
                    div()
                        .text_size(font::CAPTION)
                        .text_color(t.faint)
                        .child(format!("{} / {n}", i + 1)),
                )
                .tooltip(gitaverse_ui_theme::widgets::tooltip(
                    "Double-click to rename",
                ))
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                    if ev.click_count() >= 2 {
                        this.start_rename(RenameTarget::Page(id), &rename_name, window, cx);
                    } else {
                        this.set_page(i, cx);
                    }
                }));
            list = list.child(card);
            if is_current {
                list = list.child(Self::page_actions(i, n, t, cx));
            }
            if confirming {
                list = list.child(Self::page_confirm(&name, t, cx));
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(STRIP_WIDTH))
                .min_h_0()
                .border_r_1()
                .border_color(t.line)
                .bg(t.panel)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(space::PX8)
                        .pt(space::PX10)
                        .pb(space::PX6)
                        .child(eyebrow("Pages", t))
                        .child(
                            IconButton::new("page-add", IconName::Add, "Add page")
                                .title("Add page (Ctrl+Enter)")
                                .shortcut("Control+Enter")
                                .on_click(cx.listener(|this, _, _, cx| this.add_page(cx))),
                        ),
                )
                .child(
                    scroll_area("imagination-pages")
                        .flex_1()
                        .px(space::PX8)
                        .pb(space::PX8)
                        .child(list),
                )
                .into_any_element(),
        )
    }

    /// The current page's buttons: duplicate, move up, move down, delete.
    fn page_actions(i: usize, n: usize, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(space::PX2)
            .child(
                IconButton::new("page-duplicate", IconName::ContentCopy, "Duplicate page")
                    .title("Duplicate page")
                    .size(icon::SMALL)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_editor(cx, |e| e.duplicate_page(i).is_some());
                    })),
            )
            .child(
                IconButton::new("page-up", IconName::North, "Move page up")
                    .title("Move page up")
                    .size(icon::SMALL)
                    .color(if i > 0 { t.text } else { t.faint })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_editor(cx, |e| i > 0 && e.move_page(i, i - 1));
                    })),
            )
            .child(
                IconButton::new("page-down", IconName::South, "Move page down")
                    .title("Move page down")
                    .size(icon::SMALL)
                    .color(if i + 1 < n { t.text } else { t.faint })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_editor(cx, |e| i + 1 < n && e.move_page(i, i + 1));
                    })),
            )
            .child(
                IconButton::new("page-delete", IconName::Delete, "Delete page")
                    .title(if n > 1 {
                        "Delete page"
                    } else {
                        "The only page cannot be deleted"
                    })
                    .size(icon::SMALL)
                    .color(if n > 1 { t.text } else { t.faint })
                    .hover_color(t.del)
                    .on_click(cx.listener(move |this, _, _, cx| this.ask_delete_page(i, cx))),
            )
            .into_any_element()
    }

    fn page_confirm(name: &str, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let question = format!("Delete page “{name}”? Its layers go too (Ctrl+Z brings it back).");
        div()
            .id("confirm-page")
            .role(Role::Group)
            .aria_label(SharedString::from(question.clone()))
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.del)
                    .child(question),
            )
            .child(
                div()
                    .flex()
                    .gap(space::PX4)
                    .child(
                        Button::new("confirm-delete-page", "Delete")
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
                        Button::new("cancel-delete-page", "Cancel")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_delete = None;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_fit_the_card_box_at_twice_its_size() {
        assert_eq!(thumb_size(2560, 1600), (224, 140));
        assert_eq!(thumb_size(2480, 3508), (119, 168));
        assert_eq!(thumb_size(2048, 2048), (168, 168));
        assert_eq!(thumb_size(0, 0), (168, 168));
    }
}
