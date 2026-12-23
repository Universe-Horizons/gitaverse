//! The reset dialog (TS `ResetDialog`): soft, mixed or hard, with the commits that leave the
//! branch.

use std::sync::Arc;

use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::{AppState, AppStore, ResetMode};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, eyebrow_heading, labelled};
use gitaverse_ui_theme::{fonts, theme};
use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _,
};

use super::Modals;
use super::dialogs::{cancel_button, modal_body, sub_id};
use crate::metrics::dialog;
use crate::widgets::{Choice, modal_actions, modal_title, undo_hint};

/// The three modes with their names and explanations (TS `modes`); `wip` and `lost` count the
/// working files and the commits a hard reset discards.
pub fn reset_modes(wip: usize, lost: usize) -> [(ResetMode, &'static str, String); 3] {
    [
        (
            ResetMode::Soft,
            "Soft",
            "Moves the branch. Changes from removed commits stay staged.".to_owned(),
        ),
        (
            ResetMode::Mixed,
            "Mixed",
            "Moves the branch. Changes stay in your working copy, unstaged.".to_owned(),
        ),
        (
            ResetMode::Hard,
            "Hard",
            format!(
                "Moves the branch and discards {} sets of changes ({lost} commits, {wip} working files).",
                wip + lost
            ),
        ),
    ]
}

impl Modals {
    /// TS `ResetDialog`.
    pub(super) fn reset_dialog(s: &AppState, store: &Arc<AppStore>, cx: &App) -> AnyElement {
        let t = *theme(cx);
        let target = s.reset_target.as_deref().and_then(|id| s.commit(id));
        let lost = store.reset_lost(target);
        let choices = reset_modes(s.wip.len(), lost.len())
            .into_iter()
            .map(|(mode, name, sub)| {
                let on = s.reset_mode == mode;
                let store = Arc::clone(store);
                Choice::new(sub_id("reset-mode", mode.as_str()), name, sub, on)
                    .danger(mode == ResetMode::Hard)
                    .on_pick(move |_, _| {
                        store.update(|s| {
                            s.reset_mode = mode;
                            true
                        });
                    })
            });
        let reset = Arc::clone(store);
        let label = format!("{} reset", s.reset_mode.label());
        let button = Button::new("reset-run", label)
            .medium()
            .on_click(move |_, _, _| reset.do_reset());
        modal_body(dialog::RESET)
            .gap(dialog::GAP_TIGHT)
            .child(modal_title(format!("Reset {} to", s.lane_name(s.head))))
            .child(
                div()
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::CODE)
                    .text_color(t.muted)
                    .child(
                        target
                            .map(|c| format!("{} · {}", short_sha(&c.id), c.summary()))
                            .unwrap_or_default(),
                    ),
            )
            .child(
                div()
                    .id("reset-modes")
                    .role(Role::RadioGroup)
                    .aria_label("Reset mode")
                    .flex()
                    .flex_col()
                    .gap(dialog::GAP_TIGHT)
                    .children(choices),
            )
            .when(!lost.is_empty(), |d| {
                d.child(
                    div()
                        .id("reset-lost")
                        .debug_selector(|| "reset-lost".to_owned())
                        .flex()
                        .flex_col()
                        .gap(space::PX4)
                        .px(space::PX12)
                        .py(space::PX10)
                        .rounded(radius::FIELD)
                        .bg(t.surface)
                        .child(eyebrow_heading(
                            "reset-lost-head",
                            "Commits leaving the branch",
                            &t,
                        ))
                        .children(lost.iter().map(|c| {
                            labelled(
                                SharedString::from(format!("lost-{}", c.id)),
                                format!("{} {}", short_sha(&c.id), c.summary()),
                            )
                            .flex()
                            .gap(space::PX4)
                            .text_size(font::CODE)
                            .child(
                                div()
                                    .font_family(fonts::MONO)
                                    .text_color(t.faint)
                                    .child(short_sha(&c.id)),
                            )
                            .child(c.summary().to_owned())
                        })),
                )
            })
            .child(undo_hint("Every mode is undoable with Ctrl+Z", &t))
            .child(modal_actions().child(cancel_button(store)).child(
                if s.reset_mode == ResetMode::Hard {
                    button.danger()
                } else {
                    button.primary()
                },
            ))
            .into_any_element()
    }
}
