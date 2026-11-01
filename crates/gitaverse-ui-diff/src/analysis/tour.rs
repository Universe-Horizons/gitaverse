//! Board D, "Review tour": chapters on the left (skim chapters collapsed until opened, skip
//! chapters listed only, the automatic "Not covered by the tour" last), the current step on the
//! right: its hunk with the lines it is about highlighted and the note pinned below them, the
//! question for the reviewer, "Step N of M", and Previous and Next as the main controls.
//!
//! While the board has focus, `[` and `]` (also `p` and `n`) step back and forth and stop
//! there; there is no Alt+Left or Alt+Right, which belong to the system and screen readers.

use std::sync::Arc;

use gitaverse_ui_model::analysis::{
    Analysis, Entry, ReadMode, TourPos, chapter_title, tour_flat, tour_progress, tour_step,
};
use gitaverse_ui_model::{AppState, AppStore, DiffLine, Hunk, LineKind};
use gitaverse_ui_theme::metrics::{font, line_height, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, Progress, heading, labelled, scroll_area,
};
use gitaverse_ui_theme::{IconName, Theme, fonts};
use gpui::{
    AnyElement, Div, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement, Role, SharedString, StatefulInteractiveElement as _, Styled, div,
    prelude::FluentBuilder as _, px,
};

use super::ledger::evidence_button;
use crate::rows::hunks_of;

/// The width of the chapter list.
const CHAPTERS_WIDTH: gpui::Pixels = px(240.0);
/// The width of a line-number gutter.
const GUTTER: gpui::Pixels = px(40.0);

/// The keys of the focused tour: `Some(true)` next, `Some(false)` previous.
pub fn tour_key(key: &str) -> Option<bool> {
    match key {
        "]" | "n" => Some(true),
        "[" | "p" => Some(false),
        _ => None,
    }
}

#[expect(
    clippy::many_single_char_names,
    reason = "the views' names: s state, t theme, a analysis, n chapters"
)]
fn chapter_list(a: &Analysis, s: &AppState, store: &Arc<AppStore>, t: &Theme) -> impl IntoElement {
    let pos = s.analysis.tour_pos;
    let n = a.tour.chapters.len();
    let mut out: Vec<AnyElement> = Vec::new();
    for ci in 0..=n {
        let title = chapter_title(&a.tour, ci);
        let (mode, steps) = match a.tour.chapters.get(ci) {
            Some(c) => (c.mode, c.steps.len()),
            None if a.tour.uncovered.is_empty() => continue,
            None => (ReadMode::Read, a.tour.uncovered.len()),
        };
        let open = mode == ReadMode::Read || s.analysis.opened_chapters.contains(&ci);
        let mode_label = match (ci == n, mode) {
            (true, _) => "automatic",
            (false, m) => m.as_str(),
        };
        let head_name = format!("{title}, {mode_label}, {steps} steps");
        let head = if mode == ReadMode::Skim {
            let store = Arc::clone(store);
            div()
                .id(SharedString::from(format!("chapter-{ci}")))
                .role(Role::Button)
                .aria_label(head_name.clone())
                .aria_expanded(open)
                .tab_index(0)
                .focus_ring(t)
                .cursor_pointer()
                .on_click(move |_, _, _| store.toggle_chapter(ci))
        } else {
            heading(
                SharedString::from(format!("chapter-{ci}")),
                head_name.clone(),
                4,
            )
        };
        out.push(
            head.flex()
                .items_center()
                .gap(space::PX6)
                .px(space::PX10)
                .pt(space::PX10)
                .pb(space::PX4)
                .text_size(font::SMALL)
                .font_weight(font::SEMIBOLD)
                .text_color(t.muted)
                .child(title)
                .child(
                    div()
                        .text_size(font::CAPTION)
                        .text_color(t.faint)
                        .child(mode_label),
                )
                .into_any_element(),
        );
        if mode == ReadMode::Skip || !open {
            continue;
        }
        for step in 0..steps {
            let here = TourPos { chapter: ci, step };
            let Some(st) = tour_step(a, here) else {
                continue;
            };
            let file = a
                .catalogue
                .get(&st.hunk)
                .map(|e| e.path().rsplit('/').next().unwrap_or("").to_owned())
                .unwrap_or_default();
            let label = if st.note.is_empty() {
                file.clone()
            } else {
                format!("{file}: {}", st.note)
            };
            let current = here == pos;
            let store = Arc::clone(store);
            out.push(
                div()
                    .id(SharedString::from(format!("tour-step-{ci}-{step}")))
                    .role(Role::Button)
                    .aria_label(format!("Step: {label}"))
                    .aria_selected(current)
                    .tab_index(0)
                    .focus_ring(t)
                    .cursor_pointer()
                    .px(space::PX10)
                    .py(space::PX4)
                    .mx(space::PX4)
                    .rounded(radius::ROW)
                    .text_size(font::SMALL)
                    .truncate()
                    .when(current, |d| d.bg(t.accent_soft).text_color(t.text))
                    .when(!current, |d| {
                        d.text_color(t.muted).hover(|s| s.bg(t.surface))
                    })
                    .on_click(move |_, _, _| store.tour_goto(here))
                    .child(label)
                    .into_any_element(),
            );
        }
    }
    scroll_area("tour-chapters")
        .flex_none()
        .w(CHAPTERS_WIDTH)
        .h_full()
        .border_r_1()
        .border_color(t.line)
        .bg(t.panel)
        .child(
            div()
                .id("tour-chapter-list")
                .role(Role::Navigation)
                .aria_label("Tour chapters")
                .flex()
                .flex_col()
                .pb(space::PX12)
                .children(out),
        )
}

/// The diff hunk of the step: the hunk with the catalogue's index when its lines meet the
/// step's, else the first that contains the step's first line.
fn step_hunk(s: &AppState, path: &str, index: usize, start: u32, old: bool) -> Option<Hunk> {
    let f = s.sel_file.as_ref().filter(|f| f.p == path)?;
    let hunks = hunks_of(s, f);
    let has = |h: &Hunk| {
        h.lines.iter().any(|l| {
            let n = if old { l.old } else { l.new };
            n == Some(start)
        })
    };
    hunks
        .get(index)
        .filter(|h| has(h))
        .or_else(|| hunks.iter().find(|h| has(h)))
        .cloned()
}

fn line_row(l: &DiffLine, i: usize, hot: bool, t: &Theme) -> Div {
    let num = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let (sign, bg, fg) = match l.kind {
        LineKind::Add => ("+", t.add_bg, t.add),
        LineKind::Del => ("-", t.del_bg, t.del),
        LineKind::Context => (" ", t.code, t.faint),
    };
    let _ = i;
    div()
        .flex()
        .w_full()
        .bg(bg)
        .when(hot, |d| d.border_l_2().border_color(t.accent))
        .when(!hot, |d| d.border_l_2().border_color(bg))
        .child(
            div()
                .flex_none()
                .w(GUTTER)
                .text_color(t.faint)
                .child(num(l.old)),
        )
        .child(
            div()
                .flex_none()
                .w(GUTTER)
                .text_color(t.faint)
                .child(num(l.new)),
        )
        .child(div().flex_none().w(space::PX12).text_color(fg).child(sign))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_nowrap()
                .child(l.text.clone()),
        )
}

fn step_view(a: &Analysis, s: &AppState, store: &Arc<AppStore>, t: &Theme) -> impl IntoElement {
    let pos = s.analysis.tour_pos;
    let flat = tour_flat(&a.tour);
    let pos = if flat.contains(&pos) {
        pos
    } else {
        flat.first().copied().unwrap_or_default()
    };
    let (at, total) = tour_progress(&a.tour, pos);
    let Some(step) = tour_step(a, pos) else {
        return div()
            .flex_1()
            .p(space::PX16)
            .child(labelled("tour-empty", "The tour has no steps.").child("The tour has no steps."))
            .into_any_element();
    };
    let (path, index, old) = match a.catalogue.get(&step.hunk) {
        Some(Entry::Hunk {
            path,
            index,
            pure_deletion,
            ..
        }) => (Arc::clone(path), *index as usize, *pure_deletion),
        _ => (Arc::from(""), 0, false),
    };
    let hunk = step_hunk(s, &path, index, step.line_start, old)
        .or_else(|| step_hunk(s, &path, index, step.line_end, old));
    let in_range = |l: &DiffLine| {
        let n = if old { l.old } else { l.new };
        n.is_some_and(|n| n >= step.line_start && n <= step.line_end)
    };
    let note_name = format!(
        "Note on lines {} to {}: {}",
        step.line_start, step.line_end, step.note
    );
    let note = labelled("tour-note", note_name)
        .debug_selector(|| "tour-note".to_owned())
        .mx(space::PX12)
        .my(space::PX6)
        .px(space::PX10)
        .py(space::PX6)
        .rounded(radius::FIELD)
        .border_1()
        .border_color(t.accent)
        .bg(t.surface)
        .font_family(fonts::SANS)
        .text_size(font::UI)
        .child(
            div()
                .text_size(font::CAPTION)
                .text_color(t.muted)
                .child(format!("Lines {}–{}", step.line_start, step.line_end)),
        )
        .child(step.note.to_string());
    let code: AnyElement = match hunk {
        Some(h) => {
            let last_hot = h.lines.iter().rposition(&in_range);
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut note = Some(note);
            for (i, l) in h.lines.iter().enumerate() {
                rows.push(line_row(l, i, in_range(l), t).into_any_element());
                if Some(i) == last_hot
                    && let Some(n) = note.take()
                {
                    rows.push(n.into_any_element());
                }
            }
            let mut block = div()
                .id("tour-hunk")
                .debug_selector(|| "tour-hunk".to_owned())
                .role(Role::Region)
                .aria_label(format!("Hunk of {path}"))
                .flex()
                .flex_col()
                .bg(t.code)
                .font_family(fonts::MONO)
                .text_size(font::CODE)
                .line_height(line_height::CODE)
                .child(
                    div()
                        .px(space::PX12)
                        .py(space::PX4)
                        .bg(t.surface)
                        .text_color(t.muted)
                        .child(h.h.clone()),
                )
                .children(rows);
            if let Some(n) = note {
                block = block.child(n);
            }
            block.into_any_element()
        }
        None => div()
            .flex()
            .flex_col()
            .child(
                labelled("tour-loading", format!("Loading the hunk of {path}…"))
                    .px(space::PX12)
                    .py(space::PX10)
                    .text_color(t.muted)
                    .child(format!("Loading the hunk of {path}…")),
            )
            .child(note)
            .into_any_element(),
    };
    let prev = {
        let store = Arc::clone(store);
        Button::new("tour-prev", "Previous")
            .icon(IconName::ChevronLeft)
            .disabled(at <= 1)
            .shortcut("[")
            .on_click(move |_, _, _| store.tour_prev())
    };
    let next = {
        let store = Arc::clone(store);
        Button::new("tour-next", "Next")
            .primary()
            .icon(IconName::ChevronRight)
            .disabled(at >= total)
            .shortcut("]")
            .on_click(move |_, _, _| store.tour_next())
    };
    let progress_label = format!("Step {at} of {total}");
    #[expect(
        clippy::cast_precision_loss,
        reason = "a tour has at most a few hundred steps"
    )]
    let percent = if total == 0 {
        0.0
    } else {
        at as f32 * 100.0 / total as f32
    };
    let file_line = format!(
        "{} · {} lines {}–{}",
        path,
        if old { "old" } else { "new" },
        step.line_start,
        step.line_end
    );
    scroll_area("tour-step")
        .flex_1()
        .min_w_0()
        .h_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX10)
                .px(space::PX12)
                .py(space::PX8)
                .child(
                    Progress::new("tour-progress", Some(percent), px(120.0))
                        .label(progress_label.clone()),
                )
                .child(
                    labelled("tour-progress-text", progress_label.clone())
                        .text_size(font::SMALL)
                        .child(progress_label),
                )
                .child(div().flex_1())
                .child(prev)
                .child(next),
        )
        .child(
            labelled("tour-file", file_line.clone())
                .px(space::PX12)
                .pb(space::PX6)
                .font_family(fonts::MONO)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(file_line),
        )
        .child(code)
        .when(!step.question.is_empty(), |d| {
            let q = format!("Question for you: {}", step.question);
            d.child(
                labelled("tour-question", q.clone())
                    .m(space::PX12)
                    .text_size(font::UI)
                    .font_weight(font::MEDIUM)
                    .child(q),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(space::PX4)
                .px(space::PX12)
                .pb(space::PX12)
                .children(
                    step.evidence
                        .iter()
                        .map(|id| evidence_button("tour", id, a, store, t)),
                ),
        )
        .into_any_element()
}

/// Board D.
pub(super) fn tour(
    s: &AppState,
    a: &Arc<Analysis>,
    store: &Arc<AppStore>,
    focus: &FocusHandle,
    t: &Theme,
) -> impl IntoElement {
    let keys = Arc::clone(store);
    div()
        .id("tour")
        .debug_selector(|| "tour".to_owned())
        .role(Role::Region)
        .aria_label("Review tour")
        .track_focus(focus)
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            if e.keystroke.modifiers.modified() {
                return;
            }
            match tour_key(&e.keystroke.key) {
                Some(true) => keys.tour_next(),
                Some(false) => keys.tour_prev(),
                None => return,
            }
            cx.stop_propagation();
        })
        .flex()
        .flex_1()
        .min_h_0()
        .child(chapter_list(a, s, store, t))
        .child(step_view(a, s, store, t))
}
