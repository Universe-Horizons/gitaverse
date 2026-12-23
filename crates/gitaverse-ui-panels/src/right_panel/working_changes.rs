//! The working changes and the commit form (TS `WorkingChanges`, `WipRow`): unstaged and
//! staged files with stage, unstage and discard; the pre-commit hook's running and failed
//! states; the summary with its 72-column counter and guide, the description, Amend, Skip
//! hooks and the signing note; and Commit / Commit & push.
//!
//! The files are two changed-files trees (Rust addition, board A of the change map:
//! [`crate::changed_files`]), Unstaged and Staged, each under its group head with Stage all or
//! Unstage all, below one composition bar whose scope picks the files it splits and one
//! filter for both trees.

use std::sync::Arc;

use gitaverse_ui_model::file_tree::TreeSide;
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{control, font, line_height, radius, row, space};
use gitaverse_ui_theme::widgets::key_label;
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, bare_input, eyebrow, filter_box, heading, labelled,
    static_text, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts};
use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Rgba, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
    relative,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputState, Textarea, TextareaState};

use crate::changed_files::ChangedFiles;
use crate::composition_bar::{BarMemo, composition_bar, wip_sides};
use crate::details::{
    CLEAN_HINT, CLEAN_TITLE, DESCRIPTION_PLACEHOLDER, HOOK_LOG, SummaryTone, amend_notice,
    commit_label, guide_fraction, is_published, staged, summary_counter, summary_len, summary_tone,
    unstaged,
};
use crate::sizes;

/// One line of the working-changes list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WipItem {
    /// "Working copy is clean."
    Clean,
    /// A group header with its count (its files are a changed-files tree below it).
    Head {
        /// The staged group (else unstaged).
        staged: bool,
        /// Files in the group.
        count: usize,
    },
}

/// The sections of `s`'s working changes: the clean note when there is nothing, then the
/// Unstaged and the Staged group heads.
pub(crate) fn items(s: &AppState) -> Vec<WipItem> {
    let (u, st) = (unstaged(&s.wip), staged(&s.wip));
    let mut out = Vec::new();
    if s.wip.is_empty() {
        out.push(WipItem::Clean);
    }
    out.push(WipItem::Head {
        staged: false,
        count: u.len(),
    });
    out.push(WipItem::Head {
        staged: true,
        count: st.len(),
    });
    out
}

/// The colours of the counter and of the guide for a summary tone.
fn tone_colors(tone: SummaryTone, t: &Theme) -> (Rgba, Rgba) {
    match tone {
        SummaryTone::Fine => (t.faint, t.accent),
        SummaryTone::Long => (t.warn, t.warn),
        SummaryTone::TooLong => (t.del, t.del),
    }
}

/// The commit form's two text inputs (the view owns them).
pub(super) struct CommitFormInputs<'a> {
    /// The summary line (TS `summary` input).
    pub summary: &'a Entity<InputState>,
    /// The description (TS `textarea`).
    pub desc: &'a Entity<TextareaState>,
}

/// The working copy's trees, their bar's memo and their filter (the view owns them).
pub(super) struct WipTrees<'a> {
    /// The unstaged files.
    pub unstaged: &'a Entity<ChangedFiles>,
    /// The staged files.
    pub staged: &'a Entity<ChangedFiles>,
    /// The composition bar.
    pub bar: &'a mut BarMemo,
    /// The filter of both trees.
    pub filter: &'a Entity<InputState>,
}

/// The rows a tree keeps when the two trees do not fit.
const MIN_TREE_ROWS: usize = 4;

/// The accessible name of the working copy's files filter.
pub(crate) const WIP_FILTER_LABEL: &str = "Filter working changes";

pub(super) fn render(
    s: &Arc<AppState>,
    store: &Arc<AppStore>,
    trees: &mut WipTrees<'_>,
    inputs: &CommitFormInputs<'_>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let (summary, desc) = (inputs.summary, inputs.desc);
    let head_name = s.lane_name(s.head).to_owned();
    let bar = trees
        .bar
        .get(s, wip_sides(s.tree_ui.wip_scope))
        .map(|bar| composition_bar(bar, TreeSide::Unstaged, s, store, t));
    // Each tree takes the height of its rows while both fit, and they shrink in proportion
    // when they do not.
    let mut height = |tree: &Entity<ChangedFiles>| {
        let rows = tree.update(cx, |tree, _| tree.row_count(s)).max(1);
        let px = |n: usize| row::FILE * f32::from(u16::try_from(n).unwrap_or(u16::MAX));
        (px(rows), px(rows.min(MIN_TREE_ROWS)))
    };
    let ((unstaged_height, unstaged_min), (staged_height, staged_min)) =
        (height(trees.unstaged), height(trees.staged));
    let sections = items(s).into_iter().map(|item| match item {
        WipItem::Clean => clean_note(t),
        WipItem::Head { staged, count } => div()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .flex_basis(
                if staged {
                    staged_height
                } else {
                    unstaged_height
                } + head_height(staged),
            )
            // The head and up to four rows always show (a small tree keeps all its rows).
            .min_h(head_height(staged) + if staged { staged_min } else { unstaged_min })
            .child(group_head(staged, count, store, t))
            .child(div().flex().flex_col().flex_1().min_h_0().child(if staged {
                trees.staged.clone()
            } else {
                trees.unstaged.clone()
            }))
            .into_any_element(),
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            // Read as "Working changes on develop", the heading of the mode.
            heading("wip-head", format!("Working changes on {head_name}"), 2)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX8)
                .h(sizes::HEAD_ROW)
                .mt(sizes::HEAD_TOP)
                .mb(space::PX6)
                .pl(space::PX16)
                .pr(sizes::HIDE_BUTTON_ROOM)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "working-changes".to_owned())
                        .child(eyebrow("Working changes", t)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::LABEL)
                        .text_color(t.faint)
                        .child(format!("on {head_name}")),
                ),
        )
        .when(!s.wip.is_empty(), |d| {
            d.children(bar).child(
                div().px(space::PX16).pb(space::PX6).flex_none().child(
                    filter_box(IconName::FilterList, t)
                        .debug_selector(|| "wip-files-filter".to_owned())
                        .child(bare_input(trees.filter, WIP_FILTER_LABEL, t, window, cx)),
                ),
            )
        })
        .child(
            div()
                .id("wip-files")
                .overflow_hidden()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .children(sections),
        )
        .child(commit_form(s, store, summary, desc, t, window, cx))
}

fn clean_note(t: &Theme) -> AnyElement {
    div()
        .id("clean-note")
        .w_full()
        .py(sizes::CLEAN_NOTE_MARGIN)
        .px(space::PX8)
        .child(
            div()
                .debug_selector(|| "working-copy-clean".to_owned())
                .p(space::PX20)
                .border_1()
                .border_dashed()
                .border_color(t.line2)
                .rounded(radius::MENU)
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .text_size(font::UI)
                .text_color(t.muted)
                .line_height(relative(sizes::NOTE_LINE_HEIGHT))
                .child(static_text("clean-title", CLEAN_TITLE))
                .child(static_text("clean-hint", CLEAN_HINT)),
        )
        .into_any_element()
}

/// The height of a group head (the staged one has space above it).
fn head_height(staged_group: bool) -> gpui::Pixels {
    if staged_group {
        row::GROUP_HEAD + space::PX10
    } else {
        row::GROUP_HEAD
    }
}

fn group_head(staged_group: bool, count: usize, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
    let act = Arc::clone(store);
    let (title, button, id) = if staged_group {
        ("Staged", "Unstage all", "unstage-all")
    } else {
        ("Unstaged", "Stage all", "stage-all")
    };
    div()
        .w_full()
        .when(staged_group, |d| d.pt(space::PX10))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .h(row::GROUP_HEAD)
                .px(space::PX8)
                .child(
                    // Read as "Unstaged 5", a heading above its files.
                    heading(format!("group-{id}"), format!("{title} {count}"), 3)
                        .flex()
                        .items_center()
                        .gap(space::PX8)
                        .child(
                            div()
                                .text_size(font::CODE)
                                .font_weight(font::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .font_family(fonts::MONO)
                                .text_size(font::LABEL)
                                .text_color(t.faint)
                                .child(count.to_string()),
                        ),
                )
                .child(div().flex_1())
                .child(
                    Button::new(id, button)
                        .small()
                        .ghost()
                        .on_click(move |_, _, _| {
                            if staged_group {
                                act.unstage_all();
                            } else {
                                act.stage_all();
                            }
                        }),
                ),
        )
        .into_any_element()
}

fn commit_form(
    s: &AppState,
    store: &Arc<AppStore>,
    summary: &Entity<InputState>,
    desc: &Entity<TextareaState>,
    t: &Theme,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let len = summary_len(&s.summary);
    let (counter_color, guide_color) = tone_colors(summary_tone(len), t);
    let hook = s.hook.unwrap_or_default();
    let published = is_published(s);
    let (dismiss, retry, no_verify, amend, skip, commit, push) = (
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
    );
    let counter = summary_counter(&s.summary);
    let label = commit_label(s);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(space::PX10)
        .pt(space::PX12)
        .px(space::PX14)
        .pb(space::PX14)
        .border_t_1()
        .border_color(t.line)
        .bg(t.panel)
        .when(hook.running, |d| {
            d.child(
                div()
                    .id("hook-running")
                    .debug_selector(|| "hook-running".to_owned())
                    .role(Role::Status)
                    .aria_label("Running pre-commit hook · lint-staged")
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .py(space::PX8)
                    .px(space::PX10)
                    .rounded(radius::FIELD)
                    .bg(t.surface)
                    .text_size(font::CODE)
                    .text_color(t.muted)
                    .child(Icon::new(IconName::HourglassTop).color(t.accent))
                    .child("Running pre-commit hook · lint-staged"),
            )
        })
        .when(hook.failed, |d| {
            d.child(
                div()
                    .id("hook-failed")
                    .debug_selector(|| "hook-failed".to_owned())
                    .role(Role::Alert)
                    .aria_label("pre-commit hook failed (exit 1)")
                    .flex()
                    .flex_col()
                    .gap(space::PX8)
                    .p(space::PX10)
                    .rounded(radius::FIELD)
                    .bg(t.del_bg)
                    .border_1()
                    .border_color(t.del)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::PX6)
                            .text_size(font::UI)
                            .font_weight(font::SEMIBOLD)
                            .text_color(t.del)
                            .child(Icon::new(IconName::Error).color(t.del))
                            .child("pre-commit hook failed (exit 1)")
                            .child(div().flex_1())
                            .child(
                                IconButton::new("hook-dismiss", IconName::Close, "Dismiss")
                                    .size(gitaverse_ui_theme::metrics::icon::DEFAULT)
                                    .color(t.muted)
                                    .on_click(move |_, _, _| {
                                        dismiss.update(|s| {
                                            s.hook = None;
                                            true
                                        });
                                    }),
                            ),
                    )
                    .child(
                        labelled("hook-log", HOOK_LOG)
                            .p(space::PX8)
                            .rounded(radius::ROW)
                            .bg(t.bg)
                            .font_family(fonts::MONO)
                            .text_size(font::LABEL)
                            .line_height(relative(line_height::PROSE))
                            .text_color(t.text)
                            .children(HOOK_LOG.lines().map(|l| div().child(l.to_owned()))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(space::PX6)
                            .child(
                                Button::new("hook-retry", "Retry")
                                    .primary()
                                    .on_click(move |_, _, _| retry.retry_hook()),
                            )
                            .child(
                                Button::new("hook-no-verify", "Commit with --no-verify")
                                    .ghost()
                                    .on_click(move |_, _, _| no_verify.commit_without_hooks()),
                            ),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .border_1()
                .border_color(t.line2)
                .rounded(radius::BOX)
                .bg(t.surface)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::PX8)
                        .px(space::PX10)
                        .child(
                            gpui::Styled::h(
                                bare_input(summary, "Commit summary", t, window, cx),
                                sizes::SUMMARY_HEIGHT,
                            )
                            .text_size(font::BODY)
                            .font_weight(font::MEDIUM),
                        )
                        .child({
                            let debug = counter.clone();
                            div()
                                .debug_selector(move || format!("summary-counter:{debug}"))
                                .flex_none()
                                .font_family(fonts::MONO)
                                .font_weight(font::MEDIUM)
                                .text_size(font::CAPTION)
                                .text_color(counter_color)
                                .child(counter)
                        }),
                )
                .child(
                    div().h(sizes::GUIDE_HEIGHT).bg(t.line).child(
                        div()
                            .h(sizes::GUIDE_HEIGHT)
                            .w(relative(guide_fraction(len)))
                            .bg(guide_color),
                    ),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            Textarea::new(desc)
                                .aria_label("Commit description")
                                .appearance(false)
                                .h(sizes::DESCRIPTION_HEIGHT)
                                .py(space::PX8)
                                .px(space::PX10)
                                .text_size(font::UI)
                                .text_color(t.text),
                        )
                        // The placeholder, wrapped to the box's width (TS `<textarea
                        // placeholder>`; Kit draws a placeholder on one line). It takes no
                        // pointer events, so clicks reach the text area under it.
                        .when(s.desc.is_empty(), |d| {
                            d.child(
                                static_text("desc-placeholder", DESCRIPTION_PLACEHOLDER)
                                    .debug_selector(|| "desc-placeholder".to_owned())
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .py(space::PX8)
                                    .px(space::PX10)
                                    .text_size(font::UI)
                                    .line_height(relative(sizes::DESCRIPTION_LINE_HEIGHT))
                                    .text_color(t.muted)
                                    .whitespace_normal(),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_y(space::PX6)
                .gap_x(space::PX14)
                .text_size(font::CODE)
                .text_color(t.muted)
                .child(
                    Checkbox::new("amend")
                        .label("Amend last commit")
                        .checked(s.amend)
                        .debug_selector(|| "amend".to_owned())
                        .on_click(move |_, _, _| amend.toggle_amend()),
                )
                .child(
                    Checkbox::new("skip-hooks")
                        .label("Skip hooks (--no-verify)")
                        .checked(s.skip_hooks)
                        .debug_selector(|| "skip-hooks".to_owned())
                        .on_click(move |_, _, _| {
                            skip.update(|s| {
                                s.skip_hooks = !s.skip_hooks;
                                true
                            });
                        }),
                )
                .when(s.repo.is_none(), |d| {
                    d.child(
                        labelled("signing", "Signed · ed25519")
                            .aria_description("Signing with SSH key ~/.ssh/id_ed25519")
                            .flex()
                            .items_center()
                            .gap(space::PX4)
                            .whitespace_nowrap()
                            .tooltip(tooltip("Signing with SSH key ~/.ssh/id_ed25519"))
                            .child(
                                Icon::new(IconName::Key)
                                    .size(gitaverse_ui_theme::metrics::icon::SMALL)
                                    .color(t.add),
                            )
                            .child("Signed · ed25519"),
                    )
                }),
        )
        .when(s.amend, |d| {
            let text = amend_notice(published);
            d.child(
                labelled("amend-notice", text)
                    .debug_selector(move || format!("amend-notice:{text}"))
                    .text_size(font::SMALL)
                    .py(space::PX6)
                    .px(space::PX9)
                    .rounded(radius::ROW)
                    .bg(if published { t.warn_bg } else { t.add_bg })
                    .text_color(if published { t.warn } else { t.add })
                    .child(text),
            )
        })
        .child(
            div()
                .flex()
                .child({
                    let debug = label.clone();
                    div()
                        .id("commit")
                        .debug_selector(move || format!("commit:{debug}"))
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .aria_keyshortcuts("Control+Enter")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .justify_center()
                        .gap(space::PX8)
                        .h(control::COMMIT_BUTTON_HEIGHT)
                        .rounded_l(radius::FIELD)
                        .bg(t.accent)
                        .text_color(t.ink)
                        .text_size(font::BODY)
                        .font_weight(font::SEMIBOLD)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_ring(t)
                        .child(label)
                        .child(
                            div()
                                .font_family(fonts::MONO)
                                .font_weight(font::MEDIUM)
                                .text_size(font::CAPTION)
                                .opacity(sizes::HINT_OPACITY)
                                .child(key_label("Ctrl ↵")),
                        )
                        .on_click(move |_, _, _| commit.commit(false))
                })
                .child(
                    div()
                        .id("commit-push")
                        .debug_selector(|| "commit-push".to_owned())
                        .role(Role::Button)
                        .aria_label("Commit and push")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::PX4)
                        .h(control::COMMIT_BUTTON_HEIGHT)
                        .px(space::PX12)
                        .rounded_r(radius::FIELD)
                        .border_l_1()
                        .border_color(t.ink)
                        .bg(t.accent)
                        .text_color(t.ink)
                        .text_size(font::CODE)
                        .font_weight(font::SEMIBOLD)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_ring(t)
                        .tooltip(tooltip("Commit and push"))
                        .child(Icon::new(IconName::North).color(t.ink))
                        .child("& push")
                        .on_click(move |_, _, _| push.commit(true)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::initial_state;

    use super::*;

    #[test]
    fn the_list_has_the_unstaged_then_the_staged_group() {
        let s = initial_state(false);
        let list = items(&s);
        let heads: Vec<_> = list
            .iter()
            .filter_map(|i| match i {
                WipItem::Head { staged, count } => Some((*staged, *count)),
                WipItem::Clean => None,
            })
            .collect();
        assert_eq!(
            heads,
            [
                (false, unstaged(&s.wip).len()),
                (true, staged(&s.wip).len())
            ]
        );
        assert!(!list.contains(&WipItem::Clean));
        // A partially staged file counts on both sides.
        let both = s
            .wip
            .iter()
            .filter(|f| f.st == gitaverse_ui_model::StageState::Partial)
            .count();
        assert_eq!(heads[0].1 + heads[1].1, s.wip.len() + both);
    }

    #[test]
    fn a_clean_working_copy_says_so_above_empty_groups() {
        let mut s = initial_state(false);
        s.wip.clear();
        assert_eq!(
            items(&s),
            [
                WipItem::Clean,
                WipItem::Head {
                    staged: false,
                    count: 0
                },
                WipItem::Head {
                    staged: true,
                    count: 0
                }
            ]
        );
    }
}
