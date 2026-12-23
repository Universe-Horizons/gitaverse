//! The demo's pull request #42 (TS `PullRequestPanel`): state, title and branches, Checkout,
//! Open its worktree, Squash and merge; checks; reviewers; the conversation and a reply box.

use std::sync::Arc;

use gitaverse_ui_model::demo::{lane, pr42};
use gitaverse_ui_model::{AppState, AppStore, RightPanelMode, ToastOptions};
use gitaverse_ui_theme::metrics::{font, icon, line_height, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, IconButton, eyebrow_heading, field, labelled, scroll_area, static_text,
};
use gitaverse_ui_theme::{Avatar, Icon, IconName, Theme, css_color, fonts};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div, relative,
};
use gpui_component::input::InputState;

use crate::sizes;

/// The toast after posting a comment.
pub(crate) const COMMENT_POSTED: &str = "Comment posted to #42";

fn block(t: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(space::PX12)
        .p(space::PX16)
        .border_b_1()
        .border_color(t.line)
}

pub(super) fn render(
    s: &AppState,
    store: &Arc<AppStore>,
    reply: &Entity<InputState>,
    t: &Theme,
) -> impl IntoElement {
    let pr = pr42();
    let src = s.lanes.get(pr.lane);
    let dst = s.lanes.get(lane::DEVELOP);
    let lane_color = |l: Option<&gitaverse_ui_model::Lane>| {
        l.and_then(|l| css_color(&l.color, t)).unwrap_or(t.muted)
    };
    let (close, checkout, worktree, merge, comment) = (
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
    );
    let reply_state = reply.clone();

    let elsewhere = src
        .and_then(|l| s.worktree_of_branch(&l.name))
        .map(|w| w.path.clone());
    let src_name = src.map(|l| l.name.clone()).unwrap_or_default();
    let header = block(t)
        .pt(sizes::HEAD_TOP)
        .id("pr-header")
        .child(
            div()
                .flex()
                .items_center()
                .h(sizes::HEAD_ROW)
                .gap(space::PX8)
                .pr(sizes::HIDE_BUTTON_ROOM - space::PX16)
                .child(
                    labelled("pr-state", format!("{} #{}", pr.state, pr.n))
                        .flex()
                        .items_center()
                        .gap(space::PX4)
                        .h(sizes::PR_PILL_HEIGHT)
                        .px(space::PX8)
                        .rounded(radius::PILL)
                        .bg(t.add_bg)
                        .text_color(t.add)
                        .text_size(font::SMALL)
                        .font_weight(font::SEMIBOLD)
                        .child(
                            Icon::new(IconName::CallMerge)
                                .size(icon::SMALL)
                                .color(t.add),
                        )
                        .child(pr.state.clone()),
                )
                .child(
                    div()
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::CODE)
                        .text_color(t.muted)
                        .child(format!("#{}", pr.n)),
                )
                .child(div().flex_1())
                .child(
                    IconButton::new("close-pr", IconName::Close, "Close pull request")
                        .size(icon::TOOLBAR)
                        .color(t.muted)
                        .on_click(move |_, _, _| {
                            close.update(|s| {
                                s.rp = RightPanelMode::Auto;
                                true
                            });
                        }),
                ),
        )
        .child(
            static_text("pr-title", pr.title.clone())
                .debug_selector({
                    let title = pr.title.clone();
                    move || format!("pr-title:{title}")
                })
                .text_size(font::TITLE)
                .font_weight(font::SEMIBOLD)
                .line_height(relative(line_height::TITLE)),
        )
        .child(
            labelled(
                "pr-branches",
                format!(
                    "{src_name} → {} · {} files · +{} −{}",
                    pr.target, pr.files, pr.adds, pr.dels
                ),
            )
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::PX6)
            .font_family(fonts::MONO)
            .font_weight(font::MEDIUM)
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child(div().text_color(lane_color(src)).child(src_name.clone()))
            .child("→")
            .child(div().text_color(lane_color(dst)).child(pr.target.clone()))
            .child(
                div()
                    .flex()
                    .gap(space::PX4)
                    .font_family(fonts::SANS)
                    .child(format!("· {} files ·", pr.files))
                    .child(div().text_color(t.add).child(format!("+{}", pr.adds)))
                    .child(div().text_color(t.del).child(format!("−{}", pr.dels))),
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(space::PX6)
                .child(
                    Button::new("pr-checkout", "Checkout")
                        .on_click(move |_, _, _| checkout.checkout(lane::OAUTH)),
                )
                .when_some(elsewhere, |d, path| {
                    d.child(
                        Button::new("pr-worktree", "Open its worktree")
                            .on_click(move |_, _, _| worktree.open_worktree(&path)),
                    )
                })
                .child(
                    Button::new("pr-merge", "Squash and merge")
                        .primary()
                        .on_click(move |_, _, _| merge.merge_pull_request()),
                ),
        );

    let checks = block(t)
        .py(space::PX14)
        .gap(space::PX8)
        .id("pr-checks")
        .child(eyebrow_heading("pr-checks-head", "Checks", t))
        .children(pr.checks.iter().enumerate().map(|(i, c)| {
            let name = c.n.clone();
            let verdict = if c.ok { "passed" } else { "failed" };
            labelled(("pr-check", i), format!("{}, {verdict}: {}", c.n, c.d))
                .debug_selector(move || format!("pr-check:{name}"))
                .flex()
                .items_start()
                .gap(space::PX8)
                .child(
                    Icon::new(if c.ok {
                        IconName::CheckCircle
                    } else {
                        IconName::Cancel
                    })
                    .color(if c.ok { t.add } else { t.del })
                    .fill(true),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::PX1)
                        .min_w_0()
                        .child(div().text_size(font::UI).child(c.n.clone()))
                        .child(
                            div()
                                .text_size(font::SMALL)
                                .text_color(t.muted)
                                .child(c.d.clone()),
                        ),
                )
        }));

    let reviewers = block(t)
        .py(space::PX14)
        .gap(space::PX8)
        .id("pr-reviewers")
        .child(eyebrow_heading("pr-reviewers-head", "Reviewers", t))
        .children(pr.reviewers.iter().enumerate().map(|(i, r)| {
            let who = s.author(&r.a);
            labelled(("pr-reviewer", i), format!("{}, {}", who.name, r.s))
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(Avatar::new(
                    r.a.clone(),
                    css_color(&who.color, t).unwrap_or(t.muted),
                ))
                .child(div().flex_1().text_size(font::UI).child(who.name.clone()))
                .child(
                    div()
                        .text_size(font::SMALL)
                        .text_color(css_color(&r.c, t).unwrap_or(t.muted))
                        .child(r.s.clone()),
                )
        }));

    let conversation = div()
        .flex()
        .flex_col()
        .gap(space::PX12)
        .py(space::PX14)
        .px(space::PX16)
        .id("pr-conversation")
        .child(eyebrow_heading(
            "pr-conversation-head",
            &format!("Conversation · {}", pr.comments.len()),
            t,
        ))
        .children(pr.comments.iter().enumerate().map(|(i, c)| {
            let who = s.author(&c.a);
            labelled(("pr-comment", i), format!("{}, {}: {}", who.name, c.t, c.b))
                .flex()
                .gap(space::PX9)
                .child(
                    Avatar::new(c.a.clone(), css_color(&who.color, t).unwrap_or(t.muted))
                        .size(sizes::COMMENT_AVATAR)
                        .font_size(sizes::COMMENT_AVATAR_FONT),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::PX3)
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .gap(space::PX4)
                                .text_size(font::CODE)
                                .child(div().font_weight(font::SEMIBOLD).child(who.name.clone()))
                                .child(div().text_color(t.faint).child(c.t.clone())),
                        )
                        .child(
                            div()
                                .text_size(font::UI)
                                .text_color(t.muted)
                                .line_height(relative(sizes::NOTE_LINE_HEIGHT))
                                .child(c.b.clone()),
                        ),
                )
        }))
        .child(
            div()
                .flex()
                .gap(space::PX6)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector(|| "pr-reply".to_owned())
                        .child(
                            gpui::Styled::h(field(reply, "Reply", t), sizes::REPLY_HEIGHT)
                                .rounded(radius::CONTROL),
                        ),
                )
                .child(
                    Button::new("pr-comment", "Comment")
                        .primary()
                        .medium()
                        .on_click(move |_, window, cx| {
                            reply_state.update(cx, |input, cx| input.set_value("", window, cx));
                            comment.toast(COMMENT_POSTED, ToastOptions::default());
                        }),
                ),
        );

    scroll_area("pull-request")
        .flex_1()
        .child(header)
        .child(checks)
        .child(reviewers)
        .child(conversation)
}
