//! The demo rebase's conflict summary (TS `ConflictPanel`): the conflicted file with its state,
//! "Take main" and "Take fix/crlf-diff", the 3-pane merge tool and the external tool.

use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, BottomPane, ConflictChoice, ConflictId, MergeChoices, Selection,
    ToastOptions,
};
use gitaverse_ui_theme::metrics::{font, icon, line_height, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, card, eyebrow_heading, labelled, scroll_area,
};
use gitaverse_ui_theme::{Icon, IconName, StatusBadge, Theme, fonts};
use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, relative,
};

use crate::elements::{GhostButton, mixed_text};
use crate::sizes;

/// Both conflicts taken from one side: current (`main`) or incoming (`fix/crlf-diff`).
fn take(current: bool) -> MergeChoices {
    let choice = ConflictChoice {
        c: current,
        i: !current,
    };
    [(ConflictId::H1, choice), (ConflictId::H2, choice)]
        .into_iter()
        .collect()
}

/// "Take <b>branch</b>": a raised button whose branch name is bold.
fn take_button(
    id: &'static str,
    branch: &'static str,
    current: bool,
    store: &Arc<AppStore>,
    t: &Theme,
) -> impl IntoElement {
    let act = Arc::clone(store);
    let (height, padding, corner, size) =
        gitaverse_ui_theme::widgets::ButtonSize::Default.metrics();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(SharedString::from(format!("Take {branch}")))
        .flex()
        .items_center()
        .justify_center()
        .h(height)
        .px(padding)
        .rounded(corner)
        .border_1()
        .border_color(t.line2)
        .bg(t.raised)
        .text_color(t.text)
        .text_size(size)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.border_color(t.muted))
        .tab_index(0)
        .focus_ring(t)
        .child("Take ")
        .child(div().font_weight(font::BOLD).child(branch))
        .on_click(move |_, _, _| {
            act.update(|s| {
                s.mc = take(current);
                s.bottom = BottomPane::Merge;
                true
            });
        })
}

pub(super) fn render(s: &AppState, store: &Arc<AppStore>, t: &Theme) -> impl IntoElement {
    let resolved = s.rebase.as_ref().is_some_and(|r| r.resolved);
    let (open, meld) = (Arc::clone(store), Arc::clone(store));
    scroll_area("conflict-panel")
        .flex_1()
        .p(space::PX16)
        .gap(sizes::CONFLICT_GAP)
        .child(
            eyebrow_heading("conflicted-files", "Conflicted files", t)
                .debug_selector(|| "conflicted-files".to_owned()),
        )
        .child(
            card(t)
                .child(
                    labelled(
                        "conflict-file",
                        if resolved {
                            "src/diff/eol.ts, resolved"
                        } else {
                            "src/diff/eol.ts, 2 conflicts"
                        },
                    )
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(StatusBadge::new("conflict-eol", "!"))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .font_family(fonts::MONO)
                                .font_weight(font::MEDIUM)
                                .text_size(font::UI)
                                .child(div().text_color(t.faint).child("src/diff/"))
                                .child("eol.ts"),
                        )
                        .map(|d| {
                            if resolved {
                                d.child(
                                    div()
                                        .debug_selector(|| "conflict-resolved".to_owned())
                                        .flex()
                                        .items_center()
                                        .gap(space::PX3)
                                        .text_size(font::SMALL)
                                        .text_color(t.add)
                                        .child(
                                            Icon::new(IconName::CheckCircle)
                                                .size(icon::SMALL)
                                                .color(t.add),
                                        )
                                        .child("Resolved"),
                                )
                            } else {
                                d.child(
                                    div()
                                        .debug_selector(|| "conflict-open".to_owned())
                                        .text_size(font::SMALL)
                                        .text_color(t.del)
                                        .child("2 conflicts"),
                                )
                            }
                        }),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(space::PX6)
                        .child(take_button("take-main", "main", true, store, t))
                        .child(take_button("take-incoming", "fix/crlf-diff", false, store, t)),
                )
                .child(
                    Button::new("open-merge-tool", "Open 3-pane merge tool")
                        .primary()
                        .on_click(move |_, _, _| {
                            open.update(|s| {
                                s.bottom = BottomPane::Merge;
                                s.sel = Selection::Wip;
                                true
                            });
                        }),
                )
                .child(
                    GhostButton::new("open-in-meld", "Open in Meld", t.muted)
                        .size(gitaverse_ui_theme::widgets::ButtonSize::Default)
                        .on_click(move |_, _, _| {
                            meld.toast("Opened in Meld", ToastOptions::default());
                        }),
                ),
        )
        .child(
            labelled(
                "conflict-note",
                "Continue stays disabled until every conflicted file is marked resolved. Abort puts fix/crlf-diff back exactly where it was.",
            )
            .debug_selector(|| "conflict-note".to_owned())
            .w_full()
                .text_size(font::CODE)
                .line_height(relative(line_height::PROSE))
                .child(mixed_text(&[
                    (
                        "Continue stays disabled until every conflicted file is marked resolved. Abort puts ",
                        false,
                        t.muted,
                    ),
                    ("fix/crlf-diff", true, t.text),
                    (" back exactly where it was.", false, t.muted),
                ])),
        )
}
