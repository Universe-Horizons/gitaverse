//! The gallery: the repository's drawings as thumbnail cards, loose ones first, then one
//! section per idea; create, open, rename, move between ideas and delete.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    px,
};

use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, IconButton, empty_state, eyebrow, field, heading, labelled, pane_head,
    scroll_area, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, theme};

use super::{DeleteTarget, GitBadge, ImaginationView, RenameTarget, THUMB_WIDTH};
use crate::model::CanvasPreset;
use crate::storage::DrawingRef;

/// The new-drawing dialog's width.
const NEW_DIALOG_WIDTH: f32 = 460.0;

/// The width of a gallery card (the decoded thumbnail width).
#[expect(clippy::cast_precision_loss, reason = "240 is exact in f32")]
const CARD_WIDTH: f32 = THUMB_WIDTH as f32;
/// The height of a card's picture (16:10).
const THUMB_HEIGHT: f32 = CARD_WIDTH * 10.0 / 16.0;

fn id(prefix: &str, key: &str) -> SharedString {
    SharedString::from(format!("{prefix}-{key}"))
}

impl ImaginationView {
    pub(super) fn render_gallery(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let t = *theme(cx);
        self.ensure_new_inputs(window, cx);
        let dialog = self.new_dialog_view(&t, cx);
        let empty = self.catalog.drawings.is_empty() && self.catalog.ideas.is_empty();
        let mut body = scroll_area("imagination-gallery")
            .flex_1()
            .p(space::PX16)
            .gap(space::PX20);
        if empty {
            body = body.child(
                empty_state(&t)
                    .child(Icon::new(IconName::Edit).size(icon::DIALOG).color(t.faint))
                    .child(static_text(
                        "gallery-empty",
                        "No drawings yet. Start one with New drawing.",
                    )),
            );
        } else {
            let loose = self.catalog.drawings.clone();
            if !loose.is_empty() {
                body = body.child(self.section(None, &loose, &t, cx));
            }
            for idea in self.catalog.ideas.clone() {
                body = body.child(self.section(Some(&idea.name), &idea.drawings, &t, cx));
            }
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                pane_head(&t)
                    .child(
                        heading("gallery-title", "Imagination", 1)
                            .text_size(font::TITLE)
                            .font_weight(font::SEMIBOLD)
                            .child("Imagination"),
                    )
                    .child(
                        div()
                            .text_color(t.muted)
                            .text_size(font::UI)
                            .child(self.repo_name.clone()),
                    )
                    .child(div().flex_1())
                    .when_some(self.status.clone(), |d, (msg, error)| {
                        d.child(
                            static_text("gallery-status", msg)
                                .text_size(font::SMALL)
                                .text_color(if error { t.del } else { t.muted }),
                        )
                    })
                    .child(
                        Button::new("new-idea", "New idea")
                            .icon(IconName::Folder)
                            .on_click(cx.listener(|this, _, window, cx| this.new_idea(window, cx))),
                    )
                    .child(
                        Button::new("new-drawing", "New drawing")
                            .icon(IconName::Add)
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_new_dialog(None, cx);
                            })),
                    ),
            )
            .child(body)
            .children(dialog)
    }

    /// The new-drawing dialog over the gallery: the canvas size, from a preset or typed.
    fn new_dialog_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let d = self.new_dialog.as_ref()?;
        let size = d.size();
        let preset = self.new_dialog_preset();
        let mut presets = div().flex().flex_wrap().gap(space::PX6);
        for (k, p) in CanvasPreset::ALL.into_iter().enumerate() {
            presets = presets.child(
                ChipButton::new(("new-preset", k), p.label())
                    .on(preset == Some(p))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_new_dialog_size(p.size(), cx);
                    })),
            );
        }
        let inputs = d
            .inputs
            .as_ref()
            .map(|i| (i.width.clone(), i.height.clone()));
        let custom = div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .child(
                div()
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .child("Custom"),
            )
            .when_some(inputs, |row, (w, h)| {
                row.child(div().w(px(96.0)).child(field(&w, "Width", t)))
                    .child(div().text_color(t.faint).child("×"))
                    .child(div().w(px(96.0)).child(field(&h, "Height", t)))
            })
            .child(div().text_size(font::SMALL).text_color(t.muted).child("px"))
            .child(
                IconButton::new("new-swap", IconName::Sync, "Swap orientation")
                    .title("Swap width and height")
                    .on_click(cx.listener(|this, _, _, cx| this.swap_new_dialog(cx))),
            );
        let (memory, error) = match &size {
            Ok(s) => {
                let mib = (s.memory_bytes() + (1 << 19)) >> 20;
                (
                    Some(format!("≈ {mib} MiB of canvas memory while drawing")),
                    None,
                )
            }
            Err(e) => (None, Some(e.clone())),
        };
        let valid = size.is_ok();
        Some(
            div()
                .id("new-backdrop")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gitaverse_ui_theme::palette::MODAL_BACKDROP)
                .child(
                    div()
                        .id("new-dialog")
                        .debug_selector(|| "new-dialog".to_owned())
                        .role(Role::Group)
                        .aria_label("New drawing")
                        .w(px(NEW_DIALOG_WIDTH))
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap(space::PX12)
                        .p(space::PX16)
                        .rounded(radius::MENU)
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.line2)
                        .shadow(t.shadow())
                        .child(
                            heading("new-title", "New drawing", 2)
                                .text_size(font::BODY)
                                .font_weight(font::SEMIBOLD)
                                .child("New drawing"),
                        )
                        .child(eyebrow("Size", t))
                        .child(presets)
                        .child(custom)
                        .when_some(memory, |d, m| {
                            d.child(
                                static_text("new-memory", m)
                                    .text_size(font::CAPTION)
                                    .text_color(t.faint),
                            )
                        })
                        .when_some(error, |d, e| {
                            d.child(
                                static_text("new-error", e)
                                    .text_size(font::CAPTION)
                                    .text_color(t.del),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(space::PX6)
                                .child(
                                    Button::new("new-cancel", "Cancel")
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_new_dialog(cx);
                                            window.focus(&this.focus, cx);
                                        })),
                                )
                                .child(
                                    Button::new("new-create", "Create")
                                        .icon(IconName::Add)
                                        .small()
                                        .when(valid, Button::primary)
                                        .disabled(!valid)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_new_dialog(window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn section(
        &self,
        idea: Option<&str>,
        drawings: &[DrawingRef],
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let key = idea.unwrap_or("");
        let renaming_idea = idea.is_some_and(|name| {
            self.rename
                .as_ref()
                .is_some_and(|r| r.target == RenameTarget::Idea(name.to_owned()))
        });
        let confirming = idea
            .is_some_and(|name| self.confirm_delete == Some(DeleteTarget::Idea(name.to_owned())));
        let head = match idea {
            None => div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(eyebrow("Drawings", t)),
            Some(name) => {
                let owned = name.to_owned();
                let (rename_name, new_in, delete) = (owned.clone(), owned.clone(), owned.clone());
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(
                        Icon::new(IconName::Folder)
                            .size(icon::DEFAULT)
                            .color(t.accent),
                    )
                    .when_some(
                        self.rename
                            .as_ref()
                            .filter(|_| renaming_idea)
                            .map(|r| r.input.clone()),
                        |d, input| {
                            d.child(div().w(px(CARD_WIDTH)).child(field(&input, "Idea name", t)))
                        },
                    )
                    .when(!renaming_idea, |d| {
                        d.child(
                            heading(id("idea-title", name), name.to_owned(), 2)
                                .font_weight(font::SEMIBOLD)
                                .text_size(font::BODY)
                                .child(name.to_owned()),
                        )
                    })
                    .child(
                        div()
                            .text_color(t.faint)
                            .text_size(font::SMALL)
                            .child(format!(
                                "{} drawing{}",
                                drawings.len(),
                                if drawings.len() == 1 { "" } else { "s" }
                            )),
                    )
                    .child(
                        IconButton::new(
                            id("idea-new", name),
                            IconName::Add,
                            "New drawing in this idea",
                        )
                        .title("New drawing in this idea")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_new_dialog(Some(new_in.clone()), cx);
                        })),
                    )
                    .child(
                        IconButton::new(id("idea-rename", name), IconName::Edit, "Rename idea")
                            .title("Rename")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_rename(
                                    RenameTarget::Idea(rename_name.clone()),
                                    &rename_name,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        IconButton::new(id("idea-delete", name), IconName::Delete, "Delete idea")
                            .title("Delete idea and its drawings")
                            .hover_color(t.del)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_delete(DeleteTarget::Idea(delete.clone()), cx);
                            })),
                    )
                    .when(confirming, |d| {
                        d.child(Self::confirm_row(
                            id("confirm-idea", key),
                            "Delete the idea and its drawings?",
                            t,
                            cx,
                        ))
                    })
            }
        };
        let mut grid = div().flex().flex_wrap().gap(space::PX12);
        if drawings.is_empty() {
            grid = grid.child(
                div()
                    .text_color(t.faint)
                    .text_size(font::SMALL)
                    .child("No drawings in this idea yet."),
            );
        }
        for r in drawings {
            grid = grid.child(self.card(r, t, cx));
        }
        div()
            .id(id("section", key))
            .flex()
            .flex_col()
            .gap(space::PX10)
            .child(head)
            .child(grid)
            .into_any_element()
    }

    fn confirm_row(
        row_id: SharedString,
        question: &str,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .id(row_id)
            .flex()
            .items_center()
            .gap(space::PX6)
            .child(
                div()
                    .text_size(font::SMALL)
                    .text_color(t.del)
                    .child(question.to_owned()),
            )
            .child(
                Button::new("confirm-delete", "Delete")
                    .danger()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx))),
            )
            .child(
                Button::new("cancel-delete", "Cancel")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn card(&self, r: &DrawingRef, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let key = r.key();
        let renaming = self
            .rename
            .as_ref()
            .filter(|x| x.target == RenameTarget::Drawing(r.clone()))
            .map(|x| x.input.clone());
        let moving = self.moving.as_ref() == Some(r);
        let confirming = self.confirm_delete == Some(DeleteTarget::Drawing(r.clone()));
        let picture: AnyElement = match self.thumbs.get(&key) {
            Some(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => Icon::new(IconName::Edit)
                .size(icon::DIALOG)
                .color(t.faint)
                .into_any_element(),
        };
        let (open_r, rename_r, move_r, delete_r) = (r.clone(), r.clone(), r.clone(), r.clone());
        let open_selector = format!("open-{key}");
        let name = r.name.clone();
        div()
            .id(id("card", &key))
            .flex()
            .flex_col()
            .w(px(CARD_WIDTH))
            .rounded(radius::CARD)
            .border_1()
            .border_color(t.line2)
            .bg(t.surface)
            .overflow_hidden()
            .child(
                div()
                    .id(id("open", &key))
                    .debug_selector(move || open_selector.clone())
                    .role(Role::Button)
                    .aria_label(format!("Open {name}"))
                    .tab_index(0)
                    .cursor_pointer()
                    .h(px(THUMB_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(t.panel)
                    .hover(|s| s.opacity(0.9))
                    .child(picture)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open(&open_r, window, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX4)
                    .px(space::PX10)
                    .py(space::PX6)
                    .when_some(renaming, |d, input| {
                        d.child(div().flex_1().child(field(&input, "Drawing name", t)))
                    })
                    .when(
                        self.rename
                            .as_ref()
                            .is_none_or(|x| x.target != RenameTarget::Drawing(r.clone())),
                        |d| {
                            d.child(
                                static_text(id("card-name", &key), r.name.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(font::UI)
                                    .font_weight(font::MEDIUM),
                            )
                        },
                    )
                    .child(
                        IconButton::new(id("rename", &key), IconName::Edit, "Rename drawing")
                            .title("Rename")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let current = rename_r.name.clone();
                                this.start_rename(
                                    RenameTarget::Drawing(rename_r.clone()),
                                    &current,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        IconButton::new(id("move", &key), IconName::Reorder, "Move to an idea")
                            .title("Move to an idea")
                            .selected(moving)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.moving = if this.moving.as_ref() == Some(&move_r) {
                                    None
                                } else {
                                    Some(move_r.clone())
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        IconButton::new(id("delete", &key), IconName::Delete, "Delete drawing")
                            .title("Delete")
                            .hover_color(t.del)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_delete(DeleteTarget::Drawing(delete_r.clone()), cx);
                            })),
                    ),
            )
            .when_some(self.badge(r), |d, badge| {
                d.child(Self::git_row(&key, badge, t))
            })
            .when(moving, |d| d.child(self.move_chips(r, t, cx)))
            .when(confirming, |d| {
                d.child(
                    div()
                        .px(space::PX10)
                        .pb(space::PX8)
                        .child(Self::confirm_row(
                            id("confirm", &key),
                            "Delete this drawing?",
                            t,
                            cx,
                        )),
                )
            })
            .into_any_element()
    }

    /// "Changed in N commits" and the uncommitted badge of a card.
    fn git_row(key: &str, badge: GitBadge, t: &Theme) -> AnyElement {
        let commits = match badge.commits {
            0 => "Not committed yet".to_owned(),
            1 => "Changed in 1 commit".to_owned(),
            n => format!("Changed in {n} commits"),
        };
        let commits_selector = format!("card-commits-{key}");
        let badge_selector = format!("card-uncommitted-{key}");
        div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .px(space::PX10)
            .pb(space::PX8)
            .child(
                static_text(id("card-commits", key), commits)
                    .debug_selector(move || commits_selector.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(font::CAPTION)
                    .text_color(t.muted),
            )
            .when(badge.uncommitted, |d| {
                d.child(
                    labelled(id("card-uncommitted", key), "Uncommitted changes")
                        .debug_selector(move || badge_selector.clone())
                        .flex_none()
                        .px(space::PX6)
                        .rounded(radius::PILL)
                        .bg(t.warn_bg)
                        .text_color(t.warn)
                        .text_size(font::CAPTION)
                        .font_weight(font::MEDIUM)
                        .child("Uncommitted"),
                )
            })
            .into_any_element()
    }

    fn move_chips(&self, r: &DrawingRef, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(space::PX4)
            .px(space::PX10)
            .pb(space::PX8)
            .child(
                div()
                    .w_full()
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child("Move to"),
            );
        let key = r.key();
        let loose = r.clone();
        row = row.child(
            ChipButton::new(id("move-to-loose", &key), "No idea")
                .on(r.idea.is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.move_drawing(&loose, None, cx))),
        );
        for idea in &self.catalog.ideas {
            let target = idea.name.clone();
            let from = r.clone();
            row = row.child(
                ChipButton::new(
                    id("move-to", &format!("{key}-{}", idea.name)),
                    idea.name.clone(),
                )
                .icon(IconName::Folder)
                .on(r.idea.as_deref() == Some(idea.name.as_str()))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.move_drawing(&from, Some(&target), cx)),
                ),
            );
        }
        row.into_any_element()
    }
}
