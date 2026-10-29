//! The selected commit (TS `CommitDetails`): SHA with copy, signature, lane, message, author
//! and co-authors, the churn star, parents, Cherry-pick, Revert, Branch here and the "More
//! actions" menu, then the changed files as a list or a tree.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::graph::size_class;
use gitaverse_ui_model::{AppState, AppStore, ContextMenu, FileChange, FileSource, ToastOptions};
use gitaverse_ui_theme::metrics::{control, font, icon, line_height, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, eyebrow, labelled, static_text, tooltip,
};
use gitaverse_ui_theme::{
    Avatar, Icon, IconName, StatusBadge, Theme, css_color, fonts, path_label, theme,
};
use gpui::{
    AnyElement, App, Bounds, BoxShadow, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    canvas, div, list, point, prelude::FluentBuilder as _, px,
};

use super::PanelClock;
use crate::details::{
    MORE_MENU_GAP, MORE_MENU_SHIFT, SIGNATURE_TITLE, authored_line, changed_files_label,
    commit_file_selected, commit_files, file_groups, file_name, is_signed, restore_message,
    star_px,
};
use crate::elements::{VirtualRows, focusable_item};
use crate::sizes;

/// One line of the commit details list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitItem {
    /// The header block (what decides its height).
    Header {
        /// Commit id.
        id: String,
        /// Summary.
        msg: String,
        /// Body.
        body: String,
        /// Co-authors.
        co: Vec<String>,
        /// Parents.
        parents: Vec<String>,
    },
    /// "3 changed files" and the List/Tree toggle.
    FilesBar,
    /// A directory of the tree view.
    Folder(String),
    /// A changed file, `nested` under its folder in the tree view.
    File {
        /// The file.
        f: FileChange,
        /// Shown by name under its folder.
        nested: bool,
    },
}

/// The items for commit `id` of `s`, with what was loaded for it ([`AppState::detailed`]).
pub(crate) fn items(s: &AppState, id: &str) -> Vec<CommitItem> {
    let Some(c) = s.commit(id).map(|c| s.detailed(c)) else {
        return Vec::new();
    };
    let mut out = vec![
        CommitItem::Header {
            id: c.id.clone(),
            msg: c.msg.clone(),
            body: c.body.clone(),
            co: c.co.clone(),
            parents: c.parents.clone(),
        },
        CommitItem::FilesBar,
    ];
    let files = commit_files(&c);
    if s.list_tree {
        for (dir, list) in file_groups(&files) {
            out.push(CommitItem::Folder(dir));
            out.extend(
                list.into_iter()
                    .map(|f| CommitItem::File { f, nested: true }),
            );
        }
    } else {
        out.extend(
            files
                .into_iter()
                .map(|f| CommitItem::File { f, nested: false }),
        );
    }
    out
}

/// The focus key of a commit item: only files are focusable.
fn focus_key(item: &CommitItem) -> Option<String> {
    match item {
        CommitItem::File { f, .. } => Some(format!("file:{}", f.p)),
        CommitItem::Header { .. } | CommitItem::FilesBar | CommitItem::Folder(_) => None,
    }
}

pub(super) fn render(
    s: &Arc<AppState>,
    id: &str,
    store: &Arc<AppStore>,
    rows: &mut VirtualRows<CommitItem>,
    more_bounds: &Rc<Cell<Bounds<Pixels>>>,
    clock: &PanelClock,
    cx: &mut App,
) -> impl IntoElement {
    rows.set(items(s, id), focus_key, cx);
    let items = rows.items();
    let focus = rows.focus_handles();
    let (s, store, more_bounds, clock) = (
        Arc::clone(s),
        Arc::clone(store),
        Rc::clone(more_bounds),
        clock.clone(),
    );
    // The commit with its loaded details, made once per render rather than once per row.
    let commit = s.commit(id).map(|c| s.detailed(c).into_owned());
    list(rows.state(), move |ix, _, cx| {
        let t = *theme(cx);
        let Some(c) = commit.as_ref() else {
            return div().into_any_element();
        };
        match items.get(ix) {
            Some(CommitItem::Header { .. }) => header(&s, c, &store, &more_bounds, &clock, &t),
            Some(CommitItem::FilesBar) => files_bar(&s, c, &store, &t),
            Some(CommitItem::Folder(dir)) => folder_row(dir, &t),
            Some(CommitItem::File { f, nested }) => {
                let handle = focus.get(ix).and_then(Option::as_ref);
                file_row(&s, c, f, *nested, handle, &store, &t)
            }
            None => div().into_any_element(),
        }
    })
    .flex_1()
    .size_full()
}

#[expect(
    clippy::many_single_char_names,
    reason = "the TS names: s (state), c (commit), t (theme)"
)]
fn header(
    s: &AppState,
    c: &gitaverse_ui_model::Commit,
    store: &Arc<AppStore>,
    more_bounds: &Rc<Cell<Bounds<Pixels>>>,
    clock: &PanelClock,
    t: &Theme,
) -> AnyElement {
    let lane = s.lanes.get(c.lane);
    let lane_color = lane
        .and_then(|l| css_color(&l.color, t))
        .unwrap_or(t.accent);
    let author = s.author(&c.author);
    let author_color = css_color(&author.color, t).unwrap_or(t.muted);
    // `c` is detailed: its own size is the loaded one.
    let churn = gitaverse_ui_model::demo::churn(c, None);
    let sha = short_sha(&c.id);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a diameter of 12 to 48 pixels"
    )]
    let star = px(star_px(c, s.size_by) as f32);
    let glow: Hsla = gpui::Rgba {
        a: sizes::STAR_GLOW_ALPHA,
        ..lane_color
    }
    .into();

    let copy = Arc::clone(store);
    let full = c.id.clone();
    let sha_debug = sha.clone();
    let sha_button = div()
        .id("copy-sha")
        .debug_selector(move || format!("copy-sha:{sha_debug}"))
        .role(Role::Button)
        .aria_label(format!("Copy full SHA {sha}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX5)
        .h(control::PILL_HEIGHT)
        .px(space::PX7)
        .rounded(radius::SM)
        .border_1()
        .border_color(t.line)
        .bg(t.surface)
        .text_color(t.text)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .cursor_pointer()
        .tab_index(0)
        .focus_ring(t)
        .child(sha.clone())
        .child(
            Icon::new(IconName::ContentCopy)
                .size(sizes::SHA_COPY_ICON)
                .color(t.muted),
        )
        .tooltip(tooltip("Copy full SHA"))
        .on_click(move |_, _, _| copy.copy_sha(&full));

    let verified = is_signed(c).then(|| {
        div()
            .id("verified")
            .debug_selector(|| "verified".to_owned())
            .role(Role::Image)
            .aria_label("Verified")
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX3)
            .text_size(font::LABEL)
            .text_color(t.add)
            .tooltip(tooltip(SIGNATURE_TITLE))
            .child(Icon::new(IconName::Verified).size(icon::SMALL).color(t.add))
            .child("Verified")
    });

    let lane_name = lane.map(|l| l.name.clone()).unwrap_or_default();
    let lane_tag = labelled("commit-lane", format!("Lane {lane_name}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX5)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .text_color(t.muted)
        .child(div().size(sizes::LANE_DOT).rounded_full().bg(lane_color))
        .child(lane_name);

    let co_authors = (!c.co.is_empty()).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX4)
            .child(
                div()
                    .text_size(font::LABEL)
                    .text_color(t.faint)
                    .child("with"),
            )
            .children(c.co.iter().map(|a| {
                let who = s.author(a);
                let title = format!("Co-author: {}", who.name);
                let debug = title.clone();
                div().debug_selector(move || debug).child(
                    Avatar::new(s.initials(a), css_color(&who.color, t).unwrap_or(t.muted))
                        .id(format!("co-author-{a}"))
                        .title(title)
                        .ring(true),
                )
            }))
    });

    let parents = c.parents.iter().map(|p| {
        let select = Arc::clone(store);
        let target = p.clone();
        let label = short_sha(p);
        div()
            .id(SharedString::from(format!("parent-{p}")))
            .debug_selector({
                let label = label.clone();
                move || format!("parent-{label}")
            })
            .role(Role::Link)
            .aria_label(format!("Parent {label}"))
            .flex()
            .items_center()
            .h(control::PARENT_BUTTON_HEIGHT)
            .px(space::PX6)
            .rounded(radius::XS)
            .border_1()
            .border_color(t.line)
            .text_color(t.accent)
            .font_family(fonts::MONO)
            .font_weight(font::MEDIUM)
            .text_size(font::LABEL)
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(t)
            .child(label)
            .on_click(move |_, _, _| select.select(&target))
    });

    let (pick, revert, branch, more) = (
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
        Arc::clone(store),
    );
    let (pick_id, revert_id, branch_id, more_id) =
        (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
    let bounds_sink = Rc::clone(more_bounds);
    let bounds_read = Rc::clone(more_bounds);
    let more_button = div()
        .relative()
        .flex_none()
        .child(
            Button::new("commit-more", "")
                .icon(IconName::MoreHoriz)
                .aria_label("More actions")
                .title("More actions")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let b = bounds_read.get();
                    let x = f64::from(f32::from(b.left())) - MORE_MENU_SHIFT;
                    let y = f64::from(f32::from(b.bottom())) + MORE_MENU_GAP;
                    let id = more_id.clone();
                    more.update(|s| {
                        s.ctx = Some(ContextMenu {
                            x,
                            y,
                            id: Some(id),
                            lane: None,
                        });
                        true
                    });
                }),
        )
        .child(
            canvas(
                move |bounds, _, _| bounds_sink.set(bounds),
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );

    let churn_name = format!("+{} −{} {}", churn.add, churn.del, size_class(c, None));
    div()
        .id("commit-header")
        .w_full()
        .flex()
        .flex_col()
        .gap(space::PX12)
        .pt(space::PX16)
        .px(space::PX16)
        .pb(space::PX14)
        .border_b_1()
        .border_color(t.line)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(eyebrow("Commit", t))
                .child(sha_button)
                .children(verified)
                .child(div().flex_1())
                .child(lane_tag),
        )
        .child({
            let msg = c.msg.clone();
            static_text("commit-summary", c.msg.clone())
                .debug_selector(move || format!("commit-title:{msg}"))
                .text_size(font::TITLE)
                .font_weight(font::SEMIBOLD)
                .line_height(gpui::relative(line_height::TITLE))
        })
        .when(!c.body.is_empty(), |d| {
            let body = c.body.clone();
            d.child(
                static_text("commit-body", c.body.clone())
                    .debug_selector(move || format!("commit-body:{body}"))
                    .text_size(font::UI)
                    .text_color(t.muted)
                    .line_height(gpui::relative(line_height::PROSE)),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX10)
                .child(
                    Avatar::new(s.initials(&c.author), author_color)
                        .size(sizes::AUTHOR_AVATAR)
                        .font_size(sizes::AUTHOR_AVATAR_FONT),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::PX2)
                        .flex_1()
                        .min_w_0()
                        .child({
                            let name = author.name.clone();
                            static_text("commit-author", author.name.clone())
                                .debug_selector(move || format!("commit-author:{name}"))
                                .text_size(font::UI)
                                .font_weight(font::MEDIUM)
                        })
                        .child(
                            static_text(
                                "commit-dates",
                                authored_line(c, clock.now(), clock.utc_offset_minutes()),
                            )
                            .text_size(font::SMALL)
                            .text_color(t.muted),
                        ),
                )
                .children(co_authors),
        )
        .child(
            labelled("commit-churn", churn_name)
                .flex()
                .items_center()
                .gap(space::PX10)
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::CODE)
                .child(
                    div()
                        .flex_none()
                        .size(star)
                        .rounded_full()
                        .bg(lane_color)
                        .shadow(vec![BoxShadow {
                            color: glow,
                            offset: point(px(0.0), px(0.0)),
                            blur_radius: sizes::STAR_GLOW_BLUR,
                            spread_radius: sizes::STAR_GLOW_SPREAD,
                            inset: false,
                        }]),
                )
                .child(div().text_color(t.add).child(format!("+{}", churn.add)))
                .child(div().text_color(t.del).child(format!("−{}", churn.del)))
                .child(
                    div()
                        .font_family(fonts::SANS)
                        .text_size(font::SMALL)
                        .text_color(t.muted)
                        .child(size_class(c, None)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX6)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child("Parents")
                .children(parents),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(space::PX6)
                .child(
                    Button::new("cherry-pick", "Cherry-pick")
                        .on_click(move |_, _, _| pick.cherry_pick(&pick_id)),
                )
                .child(
                    Button::new("revert", "Revert")
                        .on_click(move |_, _, _| revert.revert(&revert_id)),
                )
                .child(
                    Button::new("branch-here", "Branch here")
                        .on_click(move |_, _, _| branch.open_branch_at(&branch_id)),
                )
                .child(more_button),
        )
        .into_any_element()
}

fn files_bar(
    s: &AppState,
    c: &gitaverse_ui_model::Commit,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let n = commit_files(c).len();
    let toggle = Arc::clone(store);
    let label = if s.list_tree { "Tree" } else { "List" };
    div()
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX8)
        .h(sizes::FILES_BAR)
        .px(space::PX16)
        .child({
            let text = changed_files_label(n);
            let debug = text.clone();
            static_text("files-count", text)
                .debug_selector(move || format!("files-count:{debug}"))
                .text_size(font::CODE)
                .text_color(t.muted)
        })
        .child(div().flex_1())
        .child(
            Button::new("files-layout", label)
                .ghost()
                .small()
                .icon(IconName::AccountTree)
                .on_click(move |_, _, _| {
                    toggle.update(|s| {
                        s.list_tree = !s.list_tree;
                        true
                    });
                }),
        )
        .into_any_element()
}

fn folder_row(dir: &str, t: &Theme) -> AnyElement {
    div()
        .w_full()
        .px(space::PX8)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .h(row::FILE)
                .pl(space::PX8)
                .pr(space::PX6)
                .child(
                    Icon::new(IconName::Folder)
                        .size(sizes::TREE_ICON)
                        .color(t.faint),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::UI)
                        .text_color(t.muted)
                        .child(dir.to_owned()),
                ),
        )
        .into_any_element()
}

#[expect(
    clippy::many_single_char_names,
    reason = "the TS names: s (state), c (commit), f (file), t (theme)"
)]
fn file_row(
    s: &AppState,
    c: &gitaverse_ui_model::Commit,
    f: &FileChange,
    nested: bool,
    focus: Option<&FocusHandle>,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let selected = commit_file_selected(s, f);
    let (open, restore) = (Arc::clone(store), Arc::clone(store));
    let file = f.clone();
    let (msg, icon, undo) = restore_message(s, c, f);
    let debug = format!("commit-file-{}", f.p);
    div()
        .w_full()
        .px(space::PX8)
        .child(
            div()
                .id(SharedString::from(format!("commit-file-{}", f.p)))
                .debug_selector(move || debug)
                .role(Role::Button)
                .aria_label(f.p.clone())
                .aria_selected(selected)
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
                .child(StatusBadge::for_status(f.p.clone(), f.s))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::UI)
                        .map(|d| {
                            if nested {
                                d.pl(sizes::TREE_FILE_INDENT)
                                    .child(file_name(&f.p).to_owned())
                            } else {
                                d.child(path_label(f.p.clone(), t))
                            }
                        }),
                )
                .child(
                    IconButton::new(
                        SharedString::from(format!("restore-{}", f.p)),
                        IconName::RestorePage,
                        format!("Restore {} from the commit", f.p),
                    )
                    .title("Restore this file from the commit")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let o = ToastOptions {
                            icon: icon.map(str::to_owned),
                            undo,
                            ..ToastOptions::default()
                        };
                        restore.toast(msg.clone(), o);
                    }),
                )
                .on_click(move |_, _, _| open.select_file(&file, FileSource::Commit, None)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::initial_state;

    use super::*;

    #[test]
    fn the_list_is_the_header_the_files_bar_and_the_files() {
        let mut s = initial_state(false);
        let id = s.commits[5].id.clone();
        let n = commit_files(s.commit(&id).unwrap()).len();
        let list = items(&s, &id);
        assert!(matches!(list[0], CommitItem::Header { .. }));
        assert_eq!(list[1], CommitItem::FilesBar);
        assert_eq!(list.len(), 2 + n);
        assert!(
            list[2..]
                .iter()
                .all(|i| matches!(i, CommitItem::File { nested: false, .. }))
        );
        s.list_tree = true;
        let tree = items(&s, &id);
        assert!(matches!(tree[2], CommitItem::Folder(_)));
        assert_eq!(
            tree.iter()
                .filter(|i| matches!(i, CommitItem::File { nested: true, .. }))
                .count(),
            n
        );
        assert_eq!(items(&s, "nope"), []);
    }
}
