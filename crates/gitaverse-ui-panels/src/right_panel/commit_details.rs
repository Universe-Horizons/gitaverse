//! The selected commit (TS `CommitDetails`): SHA with copy, signature, lane, message, author
//! and co-authors, the churn star, parents, Cherry-pick, Revert, Branch here and the "More
//! actions" menu, then the changed files. A merge with folded work, or one of its folded
//! commits, lists the folded commits between the two (Rust addition,
//! [`gitaverse_ui_model::fold`]).
//!
//! The header and the folded commits sit in a top region that scrolls on its own (at most half
//! the panel); below it the files fill the rest: "N changed files" with the List/Tree toggle,
//! the composition bar, the filter and the changed-files tree (Rust addition, board A of the
//! change map: [`crate::changed_files`], [`crate::composition_bar`]).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::demo::short_sha;
use gitaverse_ui_model::file_tree::TreeSide;
use gitaverse_ui_model::fold::merged_into_label;
use gitaverse_ui_model::graph::size_class;
use gitaverse_ui_model::{AppState, AppStore, ContextMenu};
use gitaverse_ui_theme::metrics::{control, font, icon, line_height, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, bare_input, eyebrow, filter_box, labelled, static_text, tooltip,
};
use gitaverse_ui_theme::{Avatar, Icon, IconName, Theme, css_color, fonts};
use gpui::{
    AnyElement, App, Bounds, BoxShadow, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, point, prelude::FluentBuilder as _, px, relative,
};

use super::{FilesParts, PanelClock};
use crate::composition_bar::composition_bar;
use crate::details::{
    MORE_MENU_GAP, MORE_MENU_SHIFT, SIGNATURE_TITLE, authored_line, changed_files_label,
    commit_files, is_signed, star_px,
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
    /// The head of the work folded into a merge: `Merged from feature/x · 3 commits`
    /// (`Merged into main · 3 commits` when the message named nothing).
    FoldBar {
        /// The merge commit.
        merge: String,
        /// The heading ([`gitaverse_ui_model::fold::fold_heading`]).
        name: String,
        /// How many commits are folded.
        count: usize,
    },
    /// A folded commit, by id.
    Folded(String),
}

/// The items for commit `id` of `s`, with what was loaded for it ([`AppState::detailed`]).
pub(crate) fn items(s: &AppState, id: &str) -> Vec<CommitItem> {
    let Some(c) = s.commit(id).map(|c| s.detailed(c)) else {
        return Vec::new();
    };
    let mut out = vec![CommitItem::Header {
        id: c.id.clone(),
        msg: c.summary().to_owned(),
        body: c.body.clone(),
        co: c.co.clone(),
        parents: c.parents.clone(),
    }];
    if let Some(f) = s.fold_at(id).or_else(|| s.fold_of(id)) {
        out.push(CommitItem::FoldBar {
            merge: f.merge.clone(),
            name: gitaverse_ui_model::fold::fold_heading(f),
            count: f.commits.len(),
        });
        out.extend(f.commits.iter().map(|x| CommitItem::Folded(x.id.clone())));
    }
    out
}

/// The focus key of a commit item: only folded commits are focusable.
fn focus_key(item: &CommitItem) -> Option<String> {
    match item {
        CommitItem::Folded(id) => Some(format!("folded:{id}")),
        CommitItem::Header { .. } | CommitItem::FoldBar { .. } => None,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the panel's parts: state, store, rows, the menu's bounds, the clock, the files"
)]
pub(super) fn render(
    s: &Arc<AppState>,
    id: &str,
    store: &Arc<AppStore>,
    rows: &mut VirtualRows<CommitItem>,
    more_bounds: &Rc<Cell<Bounds<Pixels>>>,
    clock: &PanelClock,
    files: &mut FilesParts<'_>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    rows.set(items(s, id), focus_key, cx);
    let items = rows.items();
    let focus = rows.focus_handles();
    // The commit with its loaded details, made once per render.
    let Some(c) = s.commit(id).map(|c| s.detailed(c).into_owned()) else {
        return div().into_any_element();
    };
    let top = items.iter().enumerate().map(|(ix, item)| match item {
        CommitItem::Header { .. } => header(s, &c, store, more_bounds, clock, t),
        CommitItem::FoldBar { merge, name, .. } => fold_bar(&c, merge, name, store, t),
        CommitItem::Folded(fid) => {
            let handle = focus.get(ix).and_then(Option::as_ref);
            folded_row(s, fid, handle, store, t)
        }
    });
    let bar = files
        .bar
        .get(s, &[TreeSide::Commit])
        .map(|bar| composition_bar(bar, TreeSide::Commit, s, store, t));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .size_full()
        .child(
            div()
                .id("commit-top")
                .flex_none()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .children(top),
        )
        .child(files_bar(s, &c, store, t))
        .children(bar)
        .child(
            div().px(space::PX16).pb(space::PX6).flex_none().child(
                filter_box(IconName::FilterList, t)
                    .debug_selector(|| "commit-files-filter".to_owned())
                    .child(bare_input(files.filter, FILES_FILTER_LABEL, t, window, cx)),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(files.tree.clone()),
        )
        .into_any_element()
}

/// The accessible name of the files filter.
pub(crate) const FILES_FILTER_LABEL: &str = "Filter changed files";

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

    let (lane_label, lane_text) = lane_tag_text(s, c);
    let lane_tag = labelled("commit-lane", lane_label)
        .flex()
        .flex_shrink(1.0)
        .min_w_0()
        .ml_auto()
        .items_center()
        .gap(space::PX5)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .text_color(t.muted)
        .child(
            div()
                .flex_none()
                .size(sizes::LANE_DOT)
                .rounded_full()
                .bg(lane_color),
        )
        .child(div().min_w_0().truncate().child(lane_text));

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
        .pt(sizes::HEAD_TOP)
        .px(space::PX16)
        .pb(space::PX14)
        .border_b_1()
        .border_color(t.line)
        .child(
            div()
                .flex()
                // The lane goes below where a narrow panel has no room for it.
                .flex_wrap()
                .items_center()
                .gap(space::PX8)
                .pr(sizes::HIDE_BUTTON_ROOM - space::PX16)
                .child(eyebrow("Commit", t))
                .child(sha_button)
                .children(verified)
                .child(lane_tag),
        )
        .child({
            let msg = c.summary().to_owned();
            static_text("commit-summary", msg.clone())
                .debug_selector(move || format!("commit-title:{msg}"))
                .text_size(font::TITLE)
                .font_weight(font::SEMIBOLD)
                .line_height(relative(line_height::TITLE))
                .when(!c.has_message(), |d| d.text_color(t.muted))
        })
        .when(!c.body.is_empty(), |d| {
            let body = c.body.clone();
            d.child(
                static_text("commit-body", c.body.clone())
                    .debug_selector(move || format!("commit-body:{body}"))
                    .text_size(font::UI)
                    .text_color(t.muted)
                    .line_height(relative(line_height::PROSE)),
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
    let n = s
        .commit_stats(&c.id)
        .map_or_else(|| commit_files(c).len(), |stats| stats.len());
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

/// The accessible name and the text of the header's lane tag: `Lane main` and `main`; on a
/// row of merged history shared by several chains, the commit's own chain (`Lane
/// feature/login`, not the row's summary); for a folded commit, whose lane is its merge's,
/// `Merged into main · 1a2b3c4` for both.
fn lane_tag_text(s: &AppState, c: &gitaverse_ui_model::Commit) -> (String, String) {
    if let Some(fold) = s.fold_of(&c.id) {
        let text = merged_into_label(&fold.merge, s.lane_name(c.lane));
        (text.clone(), text)
    } else {
        let lane = s.lane_name_at(c);
        (format!("Lane {lane}"), lane.to_owned())
    }
}

/// The head of the folded work: what was merged, and from a folded commit a way back to the
/// merge.
fn fold_bar(
    c: &gitaverse_ui_model::Commit,
    merge: &str,
    name: &str,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let text = name.to_owned();
    let debug = text.clone();
    let back = (c.id != merge).then(|| {
        let select = Arc::clone(store);
        let target = merge.to_owned();
        Button::new("fold-merge", format!("Merge {}", short_sha(merge)))
            .ghost()
            .small()
            .icon(IconName::CallMerge)
            .on_click(move |_, _, _| select.select(&target))
    });
    div()
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX8)
        .h(sizes::FILES_BAR)
        .px(space::PX16)
        .border_b_1()
        .border_color(t.line)
        .child(
            Icon::new(IconName::CallMerge)
                .size(icon::SMALL)
                .color(t.muted),
        )
        .child(
            static_text("fold-bar", text)
                .debug_selector(move || format!("fold-bar:{debug}"))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::CODE)
                .text_color(t.muted),
        )
        .children(back)
        .into_any_element()
}

/// A folded commit: short SHA, summary and author; it opens that commit (its details and
/// diff), and is highlighted while it is the one shown.
fn folded_row(
    s: &AppState,
    id: &str,
    focus: Option<&FocusHandle>,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let Some(c) = s.commit(id) else {
        return div().into_any_element();
    };
    let selected = s.sel.is_commit(id);
    let open = Arc::clone(store);
    let target = id.to_owned();
    let author = s.author(&c.author);
    let sha = short_sha(id);
    let debug = format!("folded-{sha}");
    div()
        .w_full()
        .px(space::PX8)
        .child(
            div()
                .id(SharedString::from(format!("folded-{id}")))
                .debug_selector(move || debug)
                .role(Role::Button)
                .aria_label(format!("{}, {}, {sha}", c.summary(), author.name))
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
                .child(
                    div()
                        .flex_none()
                        .font_family(fonts::MONO)
                        .text_size(font::LABEL)
                        .text_color(t.accent)
                        .child(sha.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::UI)
                        .child(c.summary().to_owned()),
                )
                .child(
                    Avatar::new(
                        s.initials(&c.author),
                        css_color(&author.color, t).unwrap_or(t.muted),
                    )
                    .size(sizes::FOLDED_AVATAR)
                    .font_size(sizes::FOLDED_AVATAR_FONT),
                )
                .on_click(move |_, _, _| open.select(&target)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::initial_state;

    use super::*;

    #[test]
    fn the_top_region_is_the_header_alone_without_folded_work() {
        let s = initial_state(false);
        let id = s.commits[5].id.clone();
        let list = items(&s, &id);
        assert_eq!(list.len(), 1);
        assert!(matches!(list[0], CommitItem::Header { .. }));
        assert_eq!(focus_key(&list[0]), None);
        assert_eq!(items(&s, "nope"), []);
    }

    #[test]
    fn a_merge_and_its_folded_commits_list_the_folded_work() {
        let s = initial_state(false);
        let folded = |id: &str| {
            items(&s, id)
                .into_iter()
                .filter_map(|i| match i {
                    CommitItem::Folded(id) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let merge = items(&s, "c11");
        assert!(matches!(merge[0], CommitItem::Header { .. }));
        assert_eq!(
            merge[1],
            CommitItem::FoldBar {
                merge: "c11".to_owned(),
                name: "Merged from feature/word-diff · 3 commits".to_owned(),
                count: 3,
            }
        );
        assert_eq!(merge.len(), 5);
        assert_eq!(folded("c11"), ["w3", "w2", "w1"]);
        // A folded commit shows its own header, then the same list.
        let w2 = items(&s, "w2");
        assert!(matches!(&w2[0], CommitItem::Header { id, .. } if id == "w2"));
        assert_eq!(folded("w2"), ["w3", "w2", "w1"]);
        assert!(focus_key(&w2[2]).is_some());
        assert_eq!(folded("c12"), Vec::<String>::new());
    }

    #[test]
    fn the_lane_tag_of_a_folded_commit_names_its_merge() {
        let s = initial_state(false);
        let merge = s.commit("c11").unwrap();
        let lane = s.lane_name(merge.lane).to_owned();
        assert_ne!(lane, "");
        assert_eq!(
            lane_tag_text(&s, merge),
            (format!("Lane {lane}"), lane.clone())
        );
        let folded = s.commit("w2").unwrap();
        let text = format!("Merged into {lane} · {}", short_sha("c11"));
        assert_eq!(lane_tag_text(&s, folded), (text.clone(), text));
    }

    #[test]
    fn a_commit_on_a_shared_merged_row_is_tagged_with_its_own_chain() {
        let mut s = initial_state(false);
        let c = s.commits[3].clone();
        let mut lanes = s.lanes.to_vec();
        let row = &mut lanes[c.lane];
        row.name = "feature/login, #12 fix/crash".to_owned();
        row.names = vec!["feature/login".to_owned(), "#12 fix/crash".to_owned()];
        row.chain_of = [(c.id.clone(), 1)].into_iter().collect();
        s.lanes = lanes.into();
        assert_eq!(
            lane_tag_text(&s, &c),
            ("Lane #12 fix/crash".to_owned(), "#12 fix/crash".to_owned())
        );
    }
}
