//! The pills with the names of a commit. The pill of a branch is where the mouse acts on it: a
//! double-click checks it out, a right-click opens its menu, and it can be dragged onto the pill
//! of another branch, which opens the drop menu (merge, rebase, interactive rebase, pull
//! request) that `gitaverse-ui-overlays` shows from `AppState::drop`.
//!
//! The pills are buttons for a screen reader, but no Tab stops, of which there would be dozens. The
//! keyboard gets to the same things from the picked commit: its menu (Shift+F10) leads to the menu
//! of its branch. Checking out is also in the left panel.

use std::sync::Arc;

use gitaverse_ui_model::graph::checks_pass;
use gitaverse_ui_model::history::geometry::HistoryLayout;
use gitaverse_ui_model::{
    AppState, AppStore, CheckoutPolicy, ContextMenu, DropMenu, Lane, LaneKind, RightPanelMode,
};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::tooltip;
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts, palette, theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, ElementId,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    Rgba, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
};

use super::{LaneSpot, Universe};
use crate::metrics::{pill as pm, preview};
use crate::names::{HEAD, MoreNames, Name, NameKind, PlacedName};
use crate::paint::pxf;
use crate::plan::{RowKind, RowPlan, lane_color};

/// The border of a branch's pill in the colour of its lane.
const BORDER_ALPHA: f32 = 0.6;
/// Its ground.
const GROUND_ALPHA: f32 = 0.1;

/// What a dragged pill carries (TS `dataTransfer` with the lane index).
#[derive(Debug, Clone, PartialEq)]
pub struct LaneDrag {
    /// The dragged branch's lane.
    pub lane: usize,
    name: SharedString,
    color: Rgba,
}

/// The pill that follows the pointer while a branch is dragged (TS: the browser's drag image).
struct LaneDragPreview {
    name: SharedString,
    color: Rgba,
}

impl Render for LaneDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = *theme(cx);
        div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .h(preview::HEIGHT)
            .px(space::PX8)
            .rounded(radius::ROW)
            .border_1()
            .border_color(t.line2)
            .bg(t.raised)
            .shadow(t.shadow())
            .text_size(font::UI)
            .font_weight(font::SEMIBOLD)
            .text_color(t.text)
            .child(
                div()
                    .w(preview::BAR_WIDTH)
                    .h(preview::BAR_HEIGHT)
                    .rounded(preview::BAR_WIDTH)
                    .bg(self.color),
            )
            .child(self.name.clone())
    }
}

/// The icon of a branch: a local one, a remote-only one, merged history (a tag keeps it: a tag)
/// or detached HEAD.
pub(crate) fn lane_icon(lane: &Lane) -> IconName {
    match lane.kind {
        Some(LaneKind::Remote) => IconName::Cloud,
        Some(LaneKind::Detached) => IconName::MyLocation,
        Some(LaneKind::Merged)
            if lane
                .note
                .as_deref()
                .is_some_and(|n| n.starts_with("tagged")) =>
        {
            IconName::Sell
        }
        Some(LaneKind::Merged) => IconName::CallMerge,
        Some(LaneKind::Local | LaneKind::Overflow) | None => IconName::ForkRight,
    }
}

/// Whether a branch can be checked out, dragged onto another and take one (not merged history
/// nor a branch without a lane).
fn is_branch(lane: &Lane) -> bool {
    !matches!(lane.kind, Some(LaneKind::Merged | LaneKind::Overflow))
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: color.a * alpha,
        ..color
    }
}

/// The names of `row`, right-aligned at the end of its text.
pub(crate) fn names(
    view: &Universe,
    row: &RowPlan,
    layout: &HistoryLayout,
    s: &AppState,
    t: &Theme,
    cx: &Context<'_, Universe>,
) -> AnyElement {
    let names = &row.names;
    let end = layout.text.x + layout.text.width;
    let app = view.app(cx);
    // What belongs to the branch goes inside its pill.
    let (inside, pills): (Vec<&PlacedName>, Vec<&PlacedName>) = names
        .shown
        .iter()
        .partition(|n| matches!(n.name.kind, NameKind::PullRequest(_) | NameKind::State));
    let pills = pills.into_iter().map(|n| match &n.name.kind {
        NameKind::Own { lane, head } => {
            own_pill(&app, s, row, n, &inside, (*lane, *head), t, cx).into_any_element()
        }
        NameKind::Conflict { lane } => conflict(&app, *lane, n, t),
        NameKind::Fold => chip(row, n, t, cx),
        _ => small_pill(&app, s, row, n, t, cx),
    });
    // The most important name is next to the lanes.
    let mut pills: Vec<AnyElement> = pills.collect();
    pills.reverse();
    div()
        .absolute()
        .left(pxf(end - names.width))
        .w(pxf(names.width))
        .top_0()
        .h_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(pm::GAP)
        .children(names.more.as_ref().map(|more| more_chip(row, more, t)))
        .children(pills)
        .into_any_element()
}

/// The box of a pill that does something. Clicks on it are its own: they neither pick the row nor
/// pan.
fn button(id: String, width: f64, border: Rgba, ground: Rgba) -> Stateful<Div> {
    pill(id, width, border, ground)
        .role(Role::Button)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The box every pill has.
fn pill(id: String, width: f64, border: Rgba, ground: Rgba) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(ElementId::Name(id.into()))
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(pm::GAP)
        .w(pxf(width))
        .h(pm::HEIGHT)
        .px(pm::PADDING_X)
        .rounded(radius::SM)
        .border_1()
        .border_color(border)
        .bg(ground)
        .whitespace_nowrap()
}

/// A branch's name, its folder faint. Each part is cut to its own room.
fn name_text(n: &PlacedName, t: &Theme) -> Div {
    let folder = n.folder_text.as_str();
    let (_, name) = n.name.parts();
    let cut = |text: &str, width: f64| {
        div()
            .flex_none()
            .w(pxf(width))
            .truncate()
            .child(text.to_owned())
    };
    div()
        .flex()
        .flex_none()
        .text_size(font::CODE)
        .when(!folder.is_empty(), |d| {
            d.child(cut(folder, n.folder).text_color(t.muted))
        })
        .child(
            cut(name, n.text)
                .font_weight(font::SEMIBOLD)
                .text_color(t.text),
        )
}

/// The mark of a branch that another worktree has, as its row in the left panel carries it.
fn elsewhere(id: &str, n: &PlacedName, t: &Theme) -> Option<Div> {
    let selector = format!("{id}-elsewhere");
    n.name.elsewhere.then(|| {
        div()
            .debug_selector(move || selector)
            .flex_none()
            .child(Icon::new(IconName::Worktree).size(pm::ICON).color(t.muted))
    })
}

/// Text in the font of counts and tags.
fn mono(n: &PlacedName, color: Rgba) -> Div {
    div()
        .flex_none()
        .w(pxf(n.text))
        .truncate()
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::CAPTION)
        .text_color(color)
        .child(n.name.text.clone())
}

/// The branch under a moving pill (TS `onDragOver`/`onDragLeave`).
fn drag_over(app: &AppStore, li: usize, ev: &DragMoveEvent<LaneDrag>, src: usize) {
    let inside = ev.bounds.contains(&ev.event.position);
    let cur = app.state().drag_over;
    let next = if inside && src != li {
        Some(li)
    } else if cur == Some(li) {
        None
    } else {
        cur
    };
    if next != cur {
        app.update(|s| {
            s.drag_over = next;
            true
        });
    }
}

fn open_menu(app: &AppStore, lane: usize, ev: &MouseDownEvent) {
    app.update(|s| {
        s.ctx = Some(ContextMenu {
            x: f64::from(f32::from(ev.position.x)),
            y: f64::from(f32::from(ev.position.y)),
            id: None,
            lane: Some(lane),
        });
        true
    });
}

/// The pill of the branch whose newest commit the row is.
#[expect(clippy::too_many_arguments, reason = "what a pill is drawn from")]
fn own_pill(
    app: &Arc<AppStore>,
    s: &AppState,
    row: &RowPlan,
    n: &PlacedName,
    inside: &[&PlacedName],
    (li, head): (usize, bool),
    t: &Theme,
    cx: &Context<'_, Universe>,
) -> Stateful<Div> {
    let color = lane_color(s, li, t);
    let lane = s.lanes.get(li);
    let branch = lane.is_some_and(is_branch);
    let target = s.drag_over == Some(li);
    let width = n.width() + inside.iter().map(|n| n.width()).sum::<f64>();
    let drag = LaneDrag {
        lane: li,
        name: n.name.text.clone().into(),
        color,
    };
    let id = format!("branch-{}", n.name.text);
    let mark = elsewhere(&id, n, t);
    let (click_row, click_name) = (row.kind.clone(), n.name.text.clone());
    let sign = n
        .conflict
        .as_ref()
        .map(|conflict| conflict_sign(app, li, conflict, t));
    let (menu_app, move_app, drop_app) = (Arc::clone(app), Arc::clone(app), Arc::clone(app));
    button(
        id,
        width,
        with_alpha(color, BORDER_ALPHA),
        with_alpha(color, GROUND_ALPHA),
    )
    .aria_label(n.name.label.clone())
    .tooltip(tooltip(n.name.title.clone()))
    .when(target, |d| {
        d.border_dashed().border_color(t.accent).bg(t.accent_soft)
    })
    .map(|d| {
        if head {
            d.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(pm::HEAD_HEIGHT)
                    .px(pm::HEAD_PADDING_X)
                    .rounded(radius::RUN)
                    .bg(color)
                    .text_color(palette::INK_DARK)
                    .font_family(fonts::MONO)
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::PILL)
                    .child(HEAD),
            )
            .children(sign)
        } else {
            d.child(sign.unwrap_or_else(|| {
                Icon::new(lane.map_or(IconName::ForkRight, lane_icon))
                    .size(pm::ICON)
                    .color(color)
                    .into_any_element()
            }))
        }
    })
    .child(name_text(n, t))
    .children(mark)
    .children(inside.iter().rev().map(|n| match n.name.kind {
        NameKind::PullRequest(number) => {
            pull_request(app, number, &n.name, Some(mono(n, t.text)), t)
        }
        _ => mono(n, t.muted).into_any_element(),
    }))
    .children(n.checks.as_ref().and_then(|name| match name.kind {
        NameKind::PullRequest(number) => Some(pull_request(app, number, name, None, t)),
        _ => None,
    }))
    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
        this.on_lane_hover(LaneSpot::Pill(li), *hovered, cx);
    }))
    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
        cx.stop_propagation();
        // Merged branches may share the lane: the pill stands for the one whose commit this is.
        this.pick_row(&click_row, cx);
        if this.is_second_click(&click_name, ev) && branch {
            this.app(cx).checkout(li);
        }
    }))
    .on_mouse_down(MouseButton::Right, move |ev, _, cx| {
        cx.stop_propagation();
        open_menu(&menu_app, li, ev);
    })
    .when(branch, |d| {
        d.on_drag(drag, |drag: &LaneDrag, _offset, _window, cx| {
            let (name, color) = (drag.name.clone(), drag.color);
            cx.new(|_| LaneDragPreview { name, color })
        })
        .on_drag_move::<LaneDrag>(move |ev, _window, cx| {
            let src = ev.drag(cx).lane;
            drag_over(&move_app, li, ev, src);
        })
        .can_drop(move |value, _window, _cx| {
            value
                .downcast_ref::<LaneDrag>()
                .is_some_and(|d| d.lane != li)
        })
        .on_drop(move |drag: &LaneDrag, window, _cx| {
            let at = window.mouse_position();
            let src = drag.lane;
            drop_app.update(|s| {
                s.drag_over = None;
                s.drop = Some(DropMenu {
                    src,
                    dst: li,
                    x: f64::from(f32::from(at.x)),
                    y: f64::from(f32::from(at.y)),
                });
                true
            });
        })
    })
}

/// The pull request inside the pill of its branch: its `words`, when they have room, and the state
/// of its checks.
fn pull_request(
    app: &Arc<AppStore>,
    number: u32,
    name: &Name,
    words: Option<Div>,
    t: &Theme,
) -> AnyElement {
    let set = Arc::clone(app);
    div()
        .id(("pull-request", number))
        .debug_selector(move || format!("pr-{number}"))
        .role(Role::Button)
        .aria_label(name.label.clone())
        .tooltip(tooltip(name.title.clone()))
        .flex()
        .flex_none()
        .items_center()
        .gap(pm::GAP)
        .cursor_pointer()
        .children(words)
        .child(
            div()
                .size(pm::DOT)
                .rounded_full()
                .bg(if checks_pass(number) { t.add } else { t.del }),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            set.update(|s| {
                s.rp = RightPanelMode::PullRequest;
                s.right_open = true;
                true
            });
        })
        .into_any_element()
}

/// [`conflict`] without room for a pill of its own: its icon inside the pill of the branch.
fn conflict_sign(app: &Arc<AppStore>, li: usize, conflict: &Name, t: &Theme) -> AnyElement {
    let run = Arc::clone(app);
    div()
        .id(("conflict-sign", li))
        .debug_selector(move || format!("conflict-{li}"))
        .role(Role::Button)
        .aria_label(conflict.label.clone())
        .aria_description(conflict.title.clone())
        .tooltip(tooltip(conflict.title.clone()))
        .flex_none()
        .cursor_pointer()
        .child(Icon::new(IconName::Warning).size(pm::ICON).color(t.warn))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            run.start_conflict_rebase();
        })
        .into_any_element()
}

/// The branch conflicts with its target: a click starts the rebase that settles it.
fn conflict(app: &Arc<AppStore>, li: usize, n: &PlacedName, t: &Theme) -> AnyElement {
    let run = Arc::clone(app);
    button(
        format!("conflict-{li}"),
        n.width(),
        palette::TRANSPARENT,
        t.warn_bg,
    )
    .rounded(radius::PILL)
    .aria_label(n.name.label.clone())
    .aria_description(n.name.title.clone())
    .tooltip(tooltip(n.name.title.clone()))
    .child(Icon::new(IconName::Warning).size(pm::ICON).color(t.warn))
    .when(n.text > 0.0, |d| d.child(mono(n, t.warn)))
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        run.start_conflict_rebase();
    })
    .into_any_element()
}

/// The chip of a merge with folded work: a click (or Enter on it) picks the merge and lists the
/// folded commits in the details panel.
fn chip(row: &RowPlan, n: &PlacedName, t: &Theme, cx: &Context<'_, Universe>) -> AnyElement {
    let merge = match &row.kind {
        RowKind::Commit(id) => id.clone(),
        _ => String::new(),
    };
    button(format!("fold-chip-{merge}"), n.width(), t.line2, t.raised)
        .aria_label(n.name.label.clone())
        .tooltip(tooltip(n.name.title.clone()))
        .child(Icon::new(IconName::CallMerge).size(pm::ICON).color(t.muted))
        .child(mono(n, t.text))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.pick(cx, |app| app.open_fold(&merge));
        }))
        .into_any_element()
}

/// Another branch at the commit, a tag or a remote. A click picks the row like one beside it. A
/// branch does what its row in the left panel does: a double-click checks it out, a right-click
/// opens its menu.
fn small_pill(
    app: &Arc<AppStore>,
    s: &AppState,
    row: &RowPlan,
    n: &PlacedName,
    t: &Theme,
    cx: &Context<'_, Universe>,
) -> AnyElement {
    let id = format!("name-{}-{}", row.index, n.name.text);
    let (icon, border, ground) = match n.name.kind {
        NameKind::Tag => (IconName::Sell, t.line2, t.raised),
        NameKind::Remote => (IconName::Cloud, t.line, palette::TRANSPARENT),
        _ => (
            IconName::ForkRight,
            with_alpha(row.color, BORDER_ALPHA),
            with_alpha(row.color, GROUND_ALPHA),
        ),
    };
    let NameKind::Branch { shared } = n.name.kind else {
        return pill(id, n.width(), border, ground)
            .tooltip(tooltip(n.name.title.clone()))
            .child(Icon::new(icon).size(pm::ICON).color(t.muted))
            .child(mono(
                n,
                if n.name.kind == NameKind::Tag {
                    t.text
                } else {
                    t.muted
                },
            ))
            .into_any_element();
    };
    let menu_app = Arc::clone(app);
    let full = n.name.text.as_str();
    let (name, remote) = s
        .repo
        .as_ref()
        .map_or((full, None), |repo| repo.branch_and_remote(full));
    let (name, remote) = (name.to_owned(), remote.map(str::to_owned));
    // One on a shared lane has the menu of that lane, and the demo has none for the others.
    let own_menu = (s.repo.is_some() && shared.is_none()).then(|| (name.clone(), remote));
    let mark = elsewhere(&id, n, t);
    // The whole name: a branch and its copy on a remote can be side by side.
    let (click_row, click_name) = (row.kind.clone(), full.to_owned());
    button(id, n.width(), border, ground)
        .tooltip(tooltip(n.name.title.clone()))
        .child(Icon::new(icon).size(pm::ICON).color(t.muted))
        .child(name_text(n, t))
        .children(mark)
        .aria_label(n.name.label.clone())
        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.pick_row(&click_row, cx);
            if this.is_second_click(&click_name, ev) && shared.is_none() {
                this.app(cx).checkout_branch(&name, CheckoutPolicy::Refuse);
            }
        }))
        .when_some(shared, |d, li| {
            let app = Arc::clone(&menu_app);
            d.on_mouse_down(MouseButton::Right, move |ev, _, cx| {
                cx.stop_propagation();
                open_menu(&app, li, ev);
            })
        })
        .when_some(own_menu, |d, (name, remote)| {
            d.on_mouse_down(MouseButton::Right, move |ev, _, cx| {
                cx.stop_propagation();
                let at = ev.position.map(f32::from);
                menu_app.open_branch_menu(&name, remote.as_deref(), at.x.into(), at.y.into());
            })
        })
        .into_any_element()
}

/// The names that had no room.
fn more_chip(row: &RowPlan, more: &MoreNames, t: &Theme) -> AnyElement {
    div()
        .id(("more-names", row.index))
        .debug_selector({
            let row = row.index;
            move || format!("more-names-{row}")
        })
        .role(Role::Label)
        .aria_label(format!("{} more names", more.text))
        .aria_description(more.title.clone())
        .tooltip(tooltip(more.title.clone()))
        .flex()
        .flex_none()
        .items_center()
        .h(pm::HEIGHT)
        .px(pm::PADDING_X)
        .rounded(radius::SM)
        .border_1()
        .border_color(t.line2)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::CAPTION)
        .text_color(t.muted)
        .child(more.text.clone())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(kind: Option<LaneKind>, note: Option<&str>) -> Lane {
        Lane {
            kind,
            note: note.map(str::to_owned),
            ..Lane::default()
        }
    }

    #[test]
    fn each_kind_of_lane_has_its_icon() {
        let icon = |k, note| lane_icon(&kind(k, note));
        assert_eq!(icon(Some(LaneKind::Local), None), IconName::ForkRight);
        assert_eq!(icon(None, None), IconName::ForkRight);
        assert_eq!(icon(Some(LaneKind::Remote), None), IconName::Cloud);
        assert_eq!(icon(Some(LaneKind::Detached), None), IconName::MyLocation);
        assert_eq!(
            icon(Some(LaneKind::Merged), Some("merged")),
            IconName::CallMerge
        );
        assert_eq!(
            icon(Some(LaneKind::Merged), Some("tagged, not on a branch")),
            IconName::Sell
        );
    }

    #[test]
    fn only_branches_can_be_dragged() {
        assert!(is_branch(&kind(Some(LaneKind::Local), None)));
        assert!(is_branch(&kind(Some(LaneKind::Remote), None)));
        assert!(is_branch(&kind(None, None)));
        assert!(!is_branch(&kind(Some(LaneKind::Merged), None)));
        assert!(!is_branch(&kind(Some(LaneKind::Overflow), None)));
    }
}
