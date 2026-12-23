//! The smaller dialogs (TS `ConfirmDialog`, `ForcePushDialog`, `PushUpstreamDialog`,
//! `CheckoutDialog`, `BranchDialog`, `ShortcutsDialog`) and the pieces every dialog shares
//! (`CancelButton`, `CloseX`, `.modal-body`).

use std::sync::Arc;

use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::{AppState, AppStore, CheckoutMode};
use gitaverse_ui_theme::metrics::{font, line_height, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, IconButton, eyebrow_heading, field, kbd, labelled, static_text,
};
use gitaverse_ui_theme::{Icon, IconName, fonts, theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement,
    Pixels, SharedString, StatefulInteractiveElement as _, Styled, Window, div, linear_color_stop,
    linear_gradient, px, relative,
};

use super::worktrees::lost_box;
use super::{Modals, sync_input};
use gpui_component::scroll::ScrollableElement as _;

use crate::metrics::dialog;
use crate::widgets::{Select, SelectMsg, modal_actions, modal_text, modal_title, undo_hint};

/// The keyboard shortcut sheet (TS `KEY_GROUPS`): groups of keys and what they do. The last
/// group, Imagination's canvas keys, is a Rust addition read from the view model's map
/// (`gitaverse_ui_model::keyboard::imagination::SHORTCUTS`); so is Architecture's key, with the
/// side-panel keys (ui-spec.md section 2).
pub const KEY_GROUPS: [(&str, &[(&str, &str)]); 6] = [
    (
        "Navigate",
        &[
            ("J / K", "Next older / newer commit"),
            ("Shift J / K", "The same on its branch"),
            ("H / L", "Lane on the left / right"),
            ("Home / End", "Branch's newest / oldest commit"),
            ("Ctrl Home / End", "Newest / oldest commit"),
            ("Ctrl G", "Go to branch"),
            ("Wheel / Shift wheel", "Time / branches"),
            ("Ctrl F", "Search commits"),
            ("Enter", "Next commit found"),
            ("Shift Enter", "Previous commit found"),
            ("Ctrl P", "Command palette"),
            ("Ctrl 1–9", "Switch tab"),
        ],
    ),
    (
        "Stage & commit",
        &[
            ("S / U", "Stage / unstage file"),
            ("Ctrl Enter", "Commit"),
            ("Ctrl Shift Enter", "Stage all and commit"),
            ("Ctrl Z", "Undo last action"),
            ("Ctrl Shift Z", "Redo"),
        ],
    ),
    (
        "Branches",
        &[
            ("Ctrl B", "Create branch"),
            ("Click branch", "Go to its newest commit"),
            ("Dbl-click branch", "Checkout"),
            ("Drag branch → branch", "Merge / rebase / PR"),
            ("Right-click", "Commit & branch menu"),
        ],
    ),
    (
        "Interactive rebase",
        &[
            ("P R S F E D", "Pick, reword, squash, fixup, edit, drop"),
            ("Alt ↑ / ↓", "Move commit"),
            ("Enter", "Start rebase"),
        ],
    ),
    (
        "Layout",
        &[
            ("Ctrl J", "Toggle left panel"),
            ("Ctrl K", "Toggle right panel"),
            ("Ctrl L", "Toggle bottom pane"),
            ("Ctrl Shift A", "Architecture"),
            ("Ctrl /", "This sheet"),
        ],
    ),
    (
        "Imagination",
        &gitaverse_ui_model::keyboard::imagination::SHORTCUTS,
    ),
];

/// `.modal-body` of a given width: padded column, 14 px apart.
pub(super) fn modal_body(width: Pixels) -> Div {
    div()
        .w(width)
        .max_w_full()
        .p(gitaverse_ui_theme::metrics::overlay::MODAL_PADDING)
        .flex()
        .flex_col()
        .gap(dialog::GAP)
}

/// The Cancel button (TS `CancelButton`): closes the dialog.
pub(super) fn cancel_button(store: &Arc<AppStore>) -> Button {
    cancel_button_named(store, "Cancel")
}

/// The same button with another word on it ("Close" where nothing is left to cancel).
pub(super) fn cancel_button_named(store: &Arc<AppStore>, label: &'static str) -> Button {
    let store = Arc::clone(store);
    Button::new("dialog-cancel", label)
        .medium()
        .ghost()
        .on_click(move |_, _, _| store.close_modal())
}

/// The close button of a dialog header (TS `CloseX`): named `Close <label>`.
pub(super) fn close_x(store: &Arc<AppStore>, label: &str, muted: gpui::Rgba) -> IconButton {
    let store = Arc::clone(store);
    IconButton::new("dialog-close", IconName::Close, format!("Close {label}"))
        .size(dialog::CLOSE_ICON)
        .color(muted)
        .on_click(move |_, _, _| store.close_modal())
}

impl Modals {
    /// TS `ConfirmDialog`.
    pub(super) fn confirm_dialog(
        &self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &App,
    ) -> AnyElement {
        let Some(cf) = &s.confirm else {
            return div().into_any_element();
        };
        let t = *theme(cx);
        let run = Arc::clone(store);
        let button = Button::new("confirm-run", cf.label.clone())
            .medium()
            .on_click(move |_, _, _| run.run_confirm());
        let other = cf.alternative.as_ref().map(|a| {
            let run = Arc::clone(store);
            Button::new("confirm-other", a.label.clone())
                .medium()
                .on_click(move |_, _, _| run.run_confirm_alternative())
        });
        modal_body(dialog::CONFIRM)
            .child(modal_title(cf.title.clone()))
            .child(
                modal_text("confirm-text", cf.body.clone(), &t)
                    .debug_selector(|| "confirm-text".to_owned())
                    .child(cf.body.clone()),
            )
            .when(!cf.lost.is_empty(), |d| {
                d.child(lost_box("confirm-lost", cf.lost.clone(), &t))
            })
            .when(cf.undoable, |d| {
                d.child(undo_hint("Undoable with Ctrl+Z", &t))
            })
            .child(
                modal_actions()
                    .child(cancel_button(store).track_focus(&self.cancel_focus))
                    .children(other)
                    .child(if cf.danger {
                        button.danger()
                    } else {
                        button.primary()
                    }),
            )
            .into_any_element()
    }

    /// TS `ForcePushDialog`.
    pub(super) fn force_push_dialog(s: &AppState, store: &Arc<AppStore>, cx: &App) -> AnyElement {
        let t = *theme(cx);
        let lane = s.lanes.get(s.head);
        let name = lane.map_or("", |l| l.name.as_str());
        let remote = lane
            .and_then(|l| l.remote.as_deref())
            .map(short_sha)
            .unwrap_or_default();
        let mono = |text: String| {
            div()
                .font_family(fonts::MONO)
                .text_color(t.text)
                .child(text)
        };
        let push = Arc::clone(store);
        modal_body(dialog::FORCE_PUSH)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(
                        Icon::new(IconName::Warning)
                            .size(gitaverse_ui_theme::metrics::icon::DIALOG)
                            .color(t.warn),
                    )
                    .child(modal_title(format!("Force push {name} with lease?"))),
            )
            .child(
                modal_text(
                    "force-text",
                    format!(
                        "This replaces origin/{name} with your local branch. The 1 remote commit you don't have will no longer be on the branch."
                    ),
                    &t,
                )
                .flex()
                .flex_wrap()
                .gap(space::PX4)
                .child("This replaces")
                    .child(mono(format!("origin/{name}")))
                    .child(
                        "with your local branch. The 1 remote commit you don't have will no longer be on the branch.",
                    ),
            )
            .child(
                labelled(
                    "force-lease",
                    format!(
                        "With lease means the push only goes through if origin still points at {remote} — the commit you last fetched. If a teammate pushed since, nothing is overwritten."
                    ),
                )
                .px(space::PX12)
                .py(space::PX10)
                .rounded(radius::FIELD)
                .bg(t.surface)
                    .text_size(font::UI)
                    .line_height(relative(line_height::PROSE))
                    .text_color(t.muted)
                    .flex()
                    .flex_wrap()
                    .gap(space::PX4)
                    .child(
                        div()
                            .text_color(t.text)
                            .font_weight(font::SEMIBOLD)
                            .child("With lease"),
                    )
                    .child("means the push only goes through if origin still points at")
                    .child(mono(remote))
                    .child(
                        "— the commit you last fetched. If a teammate pushed since, nothing is overwritten.",
                    ),
            )
            .child(
                modal_actions().child(cancel_button(store)).child(
                    Button::new("force-push", "Force push with lease")
                        .medium()
                        .warn()
                        .on_click(move |_, _, _| push.force_push()),
                ),
            )
            .into_any_element()
    }

    /// TS `PushUpstreamDialog`.
    pub(super) fn push_upstream_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let remotes: Vec<SharedString> = match &s.repo {
            Some(repo) => repo
                .remotes
                .iter()
                .map(|r| r.remote.clone().into())
                .collect(),
            None => vec!["origin".into(), "upstream".into()],
        };
        let current = if s.repo.is_some() {
            s.push_remote.as_str()
        } else {
            "origin"
        };
        let selected = remotes
            .iter()
            .position(|r| r.as_ref() == current)
            .unwrap_or(0);
        let select_id: SharedString = "push-remote".into();
        let open = self.open_select.as_ref() == Some(&select_id);
        let view = cx.entity().downgrade();
        let pick = Arc::clone(store);
        let options = remotes.clone();
        let select = Select::new(select_id.clone(), "Remote", remotes, selected, open)
            .field()
            .width(dialog::REMOTE_COLUMN)
            .on_msg(move |msg, _, cx| {
                if let SelectMsg::Pick(i) = msg
                    && let Some(remote) = options.get(i)
                {
                    let remote = remote.to_string();
                    pick.update(|s| {
                        s.push_remote = remote;
                        true
                    });
                }
                let id = select_id.clone();
                view.update(cx, |this, cx| {
                    this.open_select = (msg == SelectMsg::Open).then_some(id);
                    cx.notify();
                })
                .ok();
            });
        let branch = self.forms.push_branch.clone();
        if let Some(input) = &branch {
            sync_input(input, &s.new_branch, window, cx);
        }
        let push = Arc::clone(store);
        modal_body(dialog::PUSH_UPSTREAM)
            .child(modal_title("Push to a new remote branch"))
            .child(
                static_text("upstream-note", "This branch has no upstream yet.")
                    .text_color(t.muted)
                    .text_size(font::BODY),
            )
            .child(
                div()
                    .flex()
                    .gap(space::PX8)
                    .child(select)
                    .children(branch.map(|input| {
                        div().flex_1().min_w_0().child(
                            field(&input, "Remote branch name", &t)
                                .font_family(fonts::MONO)
                                .font_weight(font::MEDIUM),
                        )
                    })),
            )
            .child(
                modal_actions().child(cancel_button(store)).child(
                    Button::new("push-upstream", "Push and set upstream")
                        .medium()
                        .primary()
                        .on_click(move |_, _, _| push.push_upstream()),
                ),
            )
            .into_any_element()
    }

    /// TS `CheckoutDialog`.
    pub(super) fn checkout_dialog(s: &AppState, store: &Arc<AppStore>, cx: &App) -> AnyElement {
        let t = *theme(cx);
        let name = s.co_target.map_or("", |i| s.lane_name(i));
        let stash = Arc::clone(store);
        let bring = Arc::clone(store);
        modal_body(dialog::CHECKOUT)
            .child(modal_title(format!("Checkout {name}")))
            .child({
                let text = format!(
                    "You have {} changed files. What should happen to them?",
                    s.wip.len()
                );
                modal_text("checkout-text", text.clone(), &t).child(text)
            })
            .child(
                modal_actions()
                    .child(cancel_button(store))
                    .child(
                        Button::new("checkout-stash", "Stash them")
                            .medium()
                            .on_click(move |_, _, _| stash.do_checkout(CheckoutMode::Stash)),
                    )
                    .child(
                        Button::new("checkout-bring", "Bring them along")
                            .medium()
                            .primary()
                            .on_click(move |_, _, _| bring.do_checkout(CheckoutMode::Bring)),
                    ),
            )
            .into_any_element()
    }

    /// TS `BranchDialog`.
    pub(super) fn branch_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let input = self.forms.branch.clone();
        if let Some(input) = &input {
            sync_input(input, &s.new_branch, window, cx);
        }
        let create = Arc::clone(store);
        let at = s.branch_at.as_deref().map(short_sha).unwrap_or_default();
        modal_body(dialog::BRANCH)
            .gap(dialog::GAP_TIGHT)
            .child(
                div()
                    .flex()
                    .gap(space::PX6)
                    .child(modal_title("Create branch at"))
                    .child(modal_title(at).font_family(fonts::MONO)),
            )
            .children(input.map(|input| {
                field(&input, "Branch name", &t)
                    .h(dialog::TALL_FIELD)
                    .border_color(t.accent)
                    .text_size(font::BODY)
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
            }))
            .child(
                modal_actions().child(cancel_button(store)).child(
                    Button::new("branch-create", "Create")
                        .medium()
                        .primary()
                        .on_click(move |_, _, _| create.create_branch()),
                ),
            )
            .into_any_element()
    }

    /// TS `ShortcutsDialog`. The title and its close button stay put while the groups scroll,
    /// with a scrollbar, when they do not fit the window.
    pub(super) fn shortcuts_dialog(
        &self,
        store: &Arc<AppStore>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let t = *theme(cx);
        let height = window.viewport_size().height
            - gitaverse_ui_theme::metrics::overlay::MODAL_MARGIN * 2.0;
        let groups = KEY_GROUPS.iter().enumerate().map(|(g, (title, rows))| {
            div()
                .id(sub_id("keys-group", g))
                .flex_1()
                .min_w(dialog::SHORTCUTS_GROUP_MIN)
                .flex()
                .flex_col()
                .gap(space::PX6)
                .child(eyebrow_heading("keys-title", title, &t))
                .children(rows.iter().enumerate().map(|(i, (k, d))| {
                    // Read as "Command palette, Ctrl+P".
                    labelled(sub_id("keys-row", i), format!("{d}, {k}"))
                        .flex()
                        .items_center()
                        .gap(space::PX10)
                        .text_size(font::UI)
                        // The description wraps and the keys keep their width, so a long
                        // row never runs into the next column.
                        .child(div().flex_1().min_w_0().child(*d))
                        .child(kbd(*k, &t).flex_none().whitespace_nowrap())
                }))
        });
        let list = div()
            .id("keys-list")
            .debug_selector(|| "keys-list".to_owned())
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.shortcuts_scroll)
            .pr(space::PX12)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(space::PX24)
                    .gap_y(dialog::SHORTCUTS_ROW_GAP)
                    .children(groups),
            );
        // While more of the list is below, its bottom edge fades out, so a long sheet does not
        // look cut off before it is scrolled (the scrollbar only shows while scrolling).
        let more_below = {
            let scroll = &self.shortcuts_scroll;
            scroll.offset().y > -scroll.max_offset().y + px(1.0)
        };
        let fade = more_below.then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(dialog::SHORTCUTS_FADE)
                .bg(linear_gradient(
                    180.0,
                    // The dialog's own colour, clear: fading from clear black would grey the band.
                    linear_color_stop(gpui::Rgba { a: 0.0, ..t.raised }, 0.0),
                    linear_color_stop(t.raised, 1.0),
                ))
        });
        // The scrollbar is drawn over the list's right edge, from its scroll handle.
        let list = div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(list)
            .children(fade)
            .vertical_scrollbar(&self.shortcuts_scroll);
        modal_body(dialog::SHORTCUTS)
            .max_h(height)
            .px(dialog::SHORTCUTS_PADDING_X)
            .gap(dialog::SHORTCUTS_GAP)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(modal_title("Keyboard shortcuts").flex_1())
                    .child(close_x(store, "keyboard shortcuts", t.muted)),
            )
            .child(list)
            .into_any_element()
    }
}

/// An element id under the dialog (`<prefix>-<key>`).
pub(super) fn sub_id(prefix: &str, key: impl std::fmt::Display) -> ElementId {
    ElementId::Name(format!("{prefix}-{key}").into())
}

/// Mono text in a colour (`font: 500 11px var(--mono)`).
pub(super) fn mono_label(text: impl Into<SharedString>, color: gpui::Rgba) -> Div {
    div()
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .text_color(color)
        .child(text.into())
}
