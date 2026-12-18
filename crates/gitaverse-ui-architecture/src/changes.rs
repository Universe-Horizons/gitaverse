//! The list of changes since the baseline (ui-spec.md sections 4, 7 and 8): the Overview's
//! first card and Details without a selection share its rows. Each row is a button that
//! selects its part: the status badge, the part's chip in its kind's colour (a removed part's
//! in `faint`), its name, its kind in words (so two parts of one name read apart), a middle
//! dot and what changed. The rows and their words are
//! `gitaverse_ui_model::architecture::changes_list`.

use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{ChangeRow, ChangesList, ElementId, ElementKind, Status};
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::FocusRing as _;
use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _,
};

use crate::labels::MIDDLE_DOT;
use crate::paint::{badge, chip, chip_shape};
use crate::sizes::{SMALL_CHIP, SMALL_CHIP_ICON};

/// The rows of `list`, in its three groups' order, their ids starting with `prefix`
/// (`arch-overview-change`, `arch-details-change`); the row of `selection` shows selected.
pub(crate) fn change_rows(
    list: &ChangesList,
    prefix: &str,
    selection: Option<&ElementId>,
    store: &Arc<AppStore>,
    t: &Theme,
) -> Vec<AnyElement> {
    list.groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .map(|r| change_row(r, prefix, selection == Some(&r.id), store, t))
        .collect()
}

fn change_row(
    r: &ChangeRow,
    prefix: &str,
    selected: bool,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let id = r.id.clone();
    let store = Arc::clone(store);
    let debug = format!("{prefix}-{}", r.id);
    let word_debug = format!("{prefix}-{}-{}", r.id, r.word);
    let kind_debug = format!("{prefix}-{}-kind:{}", r.id, r.kind);
    let round = r.id.kind() == ElementKind::Actor;
    let fill = if r.status == Status::Removed {
        t.faint
    } else {
        t.arch_color(r.tone)
    };
    div()
        .id(SharedString::from(format!("{prefix}-{}", r.id)))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(r.aria.clone())
        .aria_selected(selected)
        .tab_index(0)
        .focus_ring(t)
        .flex()
        .items_center()
        .gap(space::PX8)
        .w_full()
        .min_w_0()
        .px(space::PX6)
        .py(space::PX4)
        .rounded(radius::ROW)
        .cursor_pointer()
        .when(selected, |d| d.bg(t.accent_soft))
        .when(!selected, |d| d.hover(|s| s.bg(t.surface)))
        .children(badge(Some(r.status), 1.0, true, t))
        .child({
            let debug = format!("{prefix}-{}-chip-{}", r.id, chip_shape(round));
            chip(fill, r.kind_icon, SMALL_CHIP, SMALL_CHIP_ICON, round, t)
                .debug_selector(move || debug)
        })
        .child(
            div()
                .flex_none()
                .text_size(font::UI)
                .font_weight(font::SEMIBOLD)
                .child(r.name.clone()),
        )
        .child(
            div()
                .debug_selector(move || kind_debug)
                .flex_none()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(r.kind.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(MIDDLE_DOT),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(r.text.clone()),
        )
        .child(div().absolute().size_0().debug_selector(move || word_debug))
        .on_click(move |_, _, _| store.select_arch_element(Some(id.clone())))
        .into_any_element()
}
