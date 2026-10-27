//! The create-PR dialog (TS `PullRequestDialog`): source and target branch, title, description,
//! draft.

use std::sync::Arc;

use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::graph::lane_commits;
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, line_height, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, field, focus_ring_shadows, input_focused, labelled,
};
use gitaverse_ui_theme::{Icon, IconName, fonts, palette as colors, theme};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Toggled, Window, div, prelude::FluentBuilder as _,
    relative,
};
use gpui_component::input::Textarea;

use super::dialogs::{cancel_button, modal_body, sub_id};
use super::{Modals, sync_input};
use crate::metrics::dialog;
use crate::widgets::{CheckBox, modal_title};

/// The description a new pull request starts with (TS `useState`).
pub const PR_BODY: &str = "## What\n## Why\n## How to test";

/// The title a pull request from `src` gets when none is typed (TS `defaultTitle`): the last
/// path segment of the branch, dashes as spaces, the first letter upper-cased.
pub fn default_pr_title(src: &str) -> String {
    let last = src.rsplit('/').next().unwrap_or_default().replace('-', " ");
    let mut chars = last.chars();
    match chars.next() {
        // TS `/^\w/`: a word character (ASCII letter, digit or underscore).
        Some(c) if c.is_ascii_alphanumeric() || c == '_' => {
            c.to_ascii_uppercase().to_string() + chars.as_str()
        }
        _ => last,
    }
}

/// The lanes offered as target (TS: every lane but the source and the release lane).
pub fn pr_targets(s: &AppState) -> Vec<usize> {
    (0..s.lanes.len())
        .filter(|&i| i != s.pr_form.src && i != lane::RELEASE)
        .collect()
}

impl Modals {
    /// TS `PullRequestDialog`.
    pub(super) fn pull_request_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let f = &s.pr_form;
        let src = s.lane_name(f.src).to_owned();
        let dst = s.lane_name(f.dst).to_owned();
        let shown_title = if f.title.is_empty() {
            default_pr_title(&src)
        } else {
            f.title.clone()
        };
        if let Some(input) = &self.forms.pr_title {
            sync_input(input, &shown_title, window, cx);
        }
        let pill = |text: String| {
            div()
                .px(space::PX8)
                .py(space::PX4)
                .rounded(radius::ROW)
                .bg(t.surface)
                .child(text)
        };
        let swap = Arc::clone(store);
        let targets = pr_targets(s).into_iter().map(|i| {
            let on = i == f.dst;
            let store = Arc::clone(store);
            let name = s.lane_name(i).to_owned();
            let debug = format!("pr-target-{name}");
            div()
                .id(sub_id("pr-target", &name))
                .debug_selector(move || debug)
                .role(Role::RadioButton)
                .aria_label(name.clone())
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .flex()
                .items_center()
                .h(dialog::CHIP_HEIGHT)
                .px(space::PX8)
                .rounded(dialog::CHIP_RADIUS)
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .bg(if on {
                    t.accent_soft
                } else {
                    colors::TRANSPARENT
                })
                .text_color(t.text)
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::LABEL)
                .cursor_pointer()
                .tab_index(0)
                .focus_ring(&t)
                .child(name)
                .on_click(move |_, _, _| {
                    store.update(|s| {
                        s.pr_form.dst = i;
                        true
                    });
                })
        });
        let conflict = (f.src == lane::CRLF).then(|| {
            labelled("pr-conflict", "Conflicts with main in src/diff/eol.ts")
                .debug_selector(|| "pr-conflict".to_owned())
                .flex()
                .items_center()
                .gap(space::PX6)
                .px(space::PX10)
                .py(space::PX8)
                .rounded(radius::FIELD)
                .bg(t.warn_bg)
                .text_color(t.warn)
                .text_size(font::CODE)
                .child(
                    Icon::new(IconName::Warning)
                        .size(dialog::UNDO_ICON)
                        .color(t.warn),
                )
                .child("Conflicts with main in src/diff/eol.ts")
        });
        let draft = Arc::clone(store);
        let create = Arc::clone(store);
        let draft_on = f.draft;
        modal_body(dialog::PULL_REQUEST)
            .child(modal_title("Create pull request"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::UI)
                    .child(pill(src))
                    .child(
                        IconButton::new(
                            "pr-swap",
                            IconName::ArrowForward,
                            "Swap source and target",
                        )
                        .title("Swap")
                        .size(dialog::CLOSE_ICON)
                        .color(t.muted)
                        .on_click(move |_, _, _| {
                            swap.update(|s| {
                                let f = &mut s.pr_form;
                                std::mem::swap(&mut f.src, &mut f.dst);
                                true
                            });
                        }),
                    )
                    .child(pill(dst))
                    .child(
                        div()
                            .font_family(fonts::SANS)
                            .text_size(font::CODE)
                            .text_color(t.muted)
                            .child(format!("{} commits", lane_commits(&s.commits, f.src).len())),
                    ),
            )
            .child(
                div()
                    .id("pr-targets")
                    .role(Role::RadioGroup)
                    .aria_label("Target branch")
                    .flex()
                    .flex_wrap()
                    .gap(space::PX6)
                    .children(targets),
            )
            .children(conflict)
            .children(self.forms.pr_title.as_ref().map(|input| {
                field(input, "Title", &t)
                    .h(dialog::TALL_FIELD)
                    .text_size(font::BODY)
                    .font_weight(font::MEDIUM)
            }))
            .children(self.forms.pr_body.as_ref().map(|body| {
                // The borderless textarea's box shows the focus ring (TS
                // `textarea:focus-visible`).
                let ring = input_focused(body, window, cx).then(|| focus_ring_shadows(&t));
                div()
                    .when_some(ring, Styled::shadow)
                    .h(dialog::DESCRIPTION_HEIGHT)
                    .p(space::PX10)
                    .rounded(radius::FIELD)
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.surface)
                    .text_size(font::UI)
                    .line_height(relative(line_height::TOAST))
                    .child(
                        Textarea::new(body)
                            .aria_label("Description")
                            .appearance(false)
                            .size_full(),
                    )
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::PX8)
                    .text_size(font::CODE)
                    .text_color(t.muted)
                    .children(["+ Reviewers", "+ Assignees", "+ Labels"].map(|label| {
                        div()
                            .px(space::PX8)
                            .py(space::PX4)
                            .rounded(radius::ROW)
                            .border_1()
                            .border_dashed()
                            .border_color(t.line2)
                            .child(label)
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(div().flex_1().text_size(font::UI).child(
                        CheckBox::new("pr-draft", "Open as draft", draft_on).on_toggle(
                            move |_, _| {
                                draft.update(|s| {
                                    s.pr_form.draft = !s.pr_form.draft;
                                    true
                                });
                            },
                        ),
                    ))
                    .child(cancel_button(store))
                    .child(
                        Button::new("pr-create", "Create pull request")
                            .medium()
                            .primary()
                            .on_click(move |_, _, _| create.create_pull_request()),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_title_comes_from_the_branch_name() {
        assert_eq!(default_pr_title("fix/crlf-diff"), "Crlf diff");
        assert_eq!(default_pr_title("feature/graph-minimap"), "Graph minimap");
        assert_eq!(default_pr_title("main"), "Main");
        assert_eq!(default_pr_title("feature/-x"), " x");
        assert_eq!(default_pr_title(""), "");
        assert_eq!(default_pr_title("ünïcode"), "ünïcode");
    }

    #[test]
    fn targets_skip_the_source_and_the_release_lane() {
        let mut s = gitaverse_ui_model::initial_state(false);
        s.pr_form.src = lane::CRLF;
        assert_eq!(
            pr_targets(&s),
            [lane::MAIN, lane::DEVELOP, lane::MINIMAP, lane::OAUTH]
        );
    }
}
