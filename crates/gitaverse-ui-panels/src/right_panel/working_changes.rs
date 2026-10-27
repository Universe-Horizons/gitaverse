//! The working changes and the commit form (TS `WorkingChanges`, `WipRow`): unstaged and
//! staged files with stage, unstage and discard; the pre-commit hook's running and failed
//! states; the summary with its 72-column counter and guide, the description, Amend, Skip
//! hooks and the signing note; and Commit / Commit & push.

use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, FileArea, FileChange, FileSource, StageState, WipFile,
};
use gitaverse_ui_theme::metrics::{control, font, line_height, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, bare_input, eyebrow, heading, labelled, static_text,
    tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StatusBadge, Theme, fonts, path_label, theme};
use gpui::{
    AnyElement, App, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    Rgba, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, relative,
};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{InputState, Textarea, TextareaState};

use crate::details::{
    CLEAN_HINT, CLEAN_TITLE, DESCRIPTION_PLACEHOLDER, HOOK_LOG, SummaryTone, amend_notice,
    commit_label, guide_fraction, is_published, staged, summary_counter, summary_len, summary_tone,
    unstaged, wip_file_selected,
};
use crate::elements::{VirtualRows, focusable_item};
use crate::sizes;

/// One line of the working-changes list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WipItem {
    /// "Working copy is clean."
    Clean,
    /// A group header with its count.
    Head {
        /// The staged group (else unstaged).
        staged: bool,
        /// Files in the group.
        count: usize,
    },
    /// A file of a group.
    File {
        /// The file.
        f: WipFile,
        /// In the staged group.
        staged: bool,
        /// The selected file.
        selected: bool,
    },
}

/// The list items of `s`'s working changes.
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
    out.extend(u.into_iter().map(|f| WipItem::File {
        f: f.clone(),
        staged: false,
        selected: wip_file_selected(s, f, false),
    }));
    out.push(WipItem::Head {
        staged: true,
        count: st.len(),
    });
    out.extend(st.into_iter().map(|f| WipItem::File {
        f: f.clone(),
        staged: true,
        selected: wip_file_selected(s, f, true),
    }));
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

/// The focus key of a working-changes item: only files are focusable.
fn focus_key(item: &WipItem) -> Option<String> {
    match item {
        WipItem::File { f, staged, .. } => Some(format!("wip:{staged}:{}", f.p)),
        WipItem::Clean | WipItem::Head { .. } => None,
    }
}

/// The commit form's two text inputs (the view owns them).
pub(super) struct CommitFormInputs<'a> {
    /// The summary line (TS `summary` input).
    pub summary: &'a Entity<InputState>,
    /// The description (TS `textarea`).
    pub desc: &'a Entity<TextareaState>,
}

pub(super) fn render(
    s: &Arc<AppState>,
    store: &Arc<AppStore>,
    rows: &mut VirtualRows<WipItem>,
    inputs: &CommitFormInputs<'_>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let (summary, desc) = (inputs.summary, inputs.desc);
    rows.set(items(s), focus_key, cx);
    let items = rows.items();
    let focus = rows.focus_handles();
    let list_store = Arc::clone(store);
    let files = list(rows.state(), move |ix, _, cx| {
        let t = *theme(cx);
        match items.get(ix) {
            Some(WipItem::Clean) => clean_note(&t),
            Some(WipItem::Head { staged, count }) => group_head(*staged, *count, &list_store, &t),
            Some(WipItem::File {
                f,
                staged,
                selected,
            }) => {
                let handle = focus.get(ix).and_then(Option::as_ref);
                wip_row(f, *staged, *selected, handle, &list_store, &t)
            }
            None => div().into_any_element(),
        }
    })
    .size_full();
    let head_name = s.lane_name(s.head).to_owned();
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
                .pt(space::PX14)
                .px(space::PX16)
                .pb(space::PX10)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(
                    div()
                        .debug_selector(|| "working-changes".to_owned())
                        .child(eyebrow("Working changes", t)),
                )
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::LABEL)
                        .text_color(t.faint)
                        .child(format!("on {head_name}")),
                ),
        )
        .child(
            div()
                .id("wip-files")
                .role(Role::List)
                .aria_label("Working changes")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .px(space::PX8)
                .child(files),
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

/// The element id of a working-copy row.
pub(crate) fn wip_row_id(path: &str, staged_side: bool) -> String {
    format!(
        "wip-{}-{path}",
        if staged_side { "staged" } else { "unstaged" }
    )
}

fn wip_row(
    f: &WipFile,
    staged_side: bool,
    selected: bool,
    focus: Option<&FocusHandle>,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let id = wip_row_id(&f.p, staged_side);
    let debug = id.clone();
    let open = Arc::clone(store);
    let change = FileChange {
        p: f.p.clone(),
        s: f.s,
    };
    let area = if staged_side {
        FileArea::Staged
    } else {
        FileArea::Unstaged
    };
    let tools: Vec<AnyElement> = if staged_side {
        let act = Arc::clone(store);
        let p = f.p.clone();
        vec![
            IconButton::new(
                SharedString::from(format!("unstage-{}", f.p)),
                IconName::Remove,
                format!("Unstage {}", f.p),
            )
            .title("Unstage (U)")
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                act.set_stage(&p, StageState::Unstaged);
            })
            .into_any_element(),
        ]
    } else {
        let (discard, stage) = (Arc::clone(store), Arc::clone(store));
        let (p1, p2) = (f.p.clone(), f.p.clone());
        vec![
            IconButton::new(
                SharedString::from(format!("discard-{}", f.p)),
                IconName::Undo,
                format!("Discard changes to {}", f.p),
            )
            .title("Discard changes")
            .hover_color(t.del)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                discard.discard(&p1);
            })
            .into_any_element(),
            IconButton::new(
                SharedString::from(format!("stage-{}", f.p)),
                IconName::Add,
                format!("Stage {}", f.p),
            )
            .title("Stage (S)")
            .hover_color(t.add)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                stage.set_stage(&p2, StageState::Staged);
            })
            .into_any_element(),
        ]
    };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(f.p.clone())
        // Tells the staged and unstaged rows of one file apart.
        .aria_description(if staged_side { "Staged" } else { "Unstaged" })
        .aria_selected(selected)
        .w_full()
        .flex()
        .items_center()
        .gap(space::PX8)
        .h(row::FILE)
        .pl(space::PX8)
        .pr(space::PX6)
        .rounded(radius::ROW)
        .cursor_pointer()
        .when(selected, |d| d.bg(t.accent_soft))
        .when(!selected, |d| d.hover(|st| st.bg(t.surface)))
        .map(|d| focusable_item(d, focus))
        .focus_ring(t)
        .child(StatusBadge::for_status(
            format!("{}-{}", if staged_side { "s" } else { "u" }, f.p),
            f.s,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::UI)
                .child(path_label(f.p.clone(), t)),
        )
        .when(f.st == StageState::Partial, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("partial-{}", f.p)))
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::BADGE)
                    .text_color(t.accent)
                    .tooltip(tooltip("Partially staged"))
                    .child("partial"),
            )
        })
        .children(tools)
        .on_click(move |_, _, _| open.select_file(&change, FileSource::Wip, Some(area)))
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
                                .child("Ctrl ↵"),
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
                _ => None,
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
        // A partially staged file shows on both sides.
        let both = s.wip.iter().filter(|f| f.st == StageState::Partial).count();
        let files = list
            .iter()
            .filter(|i| matches!(i, WipItem::File { .. }))
            .count();
        assert_eq!(files, s.wip.len() + both);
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
