//! The Universe's pane header (TS `.pane-head` of `Universe.tsx`): the title, the hint, the
//! commit search with its match count, Focus HEAD, star size, zoom, and the loaded count with
//! "Load older".

use gitaverse_ui_model::graph::{FOCUS_HEAD_LABEL, FOCUS_HEAD_TITLE, fmt_thousands};
use gitaverse_ui_model::store::TOTAL_COMMITS;
use gitaverse_ui_model::{AppState, SizeBy};
use gitaverse_ui_theme::metrics::{control, font, radius, space};

use crate::metrics::header as header_metrics;
use crate::names::{Measure, TextRole};
use crate::plan::has_older;
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, FocusRing as _, Seg, SegButton, bare_input, eyebrow, input_focused,
    title_label, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, fonts};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_component::Size;

use super::{BUTTON_ZOOM, Universe};

/// The star size modes (TS `SIZE_MODES`).
pub(crate) const SIZE_MODES: [(SizeBy, &str); 3] = [
    (SizeBy::Lines, "Lines"),
    (SizeBy::Files, "Files"),
    (SizeBy::Uniform, "Same"),
];

/// The icon of a star size where the header has no room for its word.
fn size_icon(mode: SizeBy) -> IconName {
    match mode {
        SizeBy::Lines => IconName::Reorder,
        SizeBy::Files => IconName::Description,
        SizeBy::Uniform => IconName::FiberManualRecord,
    }
}

/// The zoom level as the reset button shows it: `120%` (TS `Math.round(zoom * 100)%`).
pub fn zoom_label(zoom: f64) -> String {
    format!("{}%", gitaverse_ui_model::demo::js_round(zoom * 100.0))
}

/// The loaded-commits line after "Loaded N" (TS: `commits · all`, `commits · more available`
/// or `of 48,213` for the demo).
pub fn loaded_suffix(s: &AppState) -> String {
    match &s.repo {
        Some(repo) if repo.complete => "commits · all".to_owned(),
        Some(_) => "commits · more available".to_owned(),
        None => format!("of {}", fmt_thousands(TOTAL_COMMITS as u64)),
    }
}

fn mode_id(mode: SizeBy) -> &'static str {
    match mode {
        SizeBy::Lines => "size-lines",
        SizeBy::Files => "size-files",
        SizeBy::Uniform => "size-uniform",
    }
}

/// What the search looks for, and its short form where the header has no room for it.
const SEARCH_HINT: &str = "Message, SHA or author  (Ctrl+F)";
const SEARCH_HINT_SHORT: &str = "Search";

/// The hint of a search input `width` wide: the longest one that fits whole, else none.
pub(crate) fn search_hint(width: Pixels, measure: Measure<'_>) -> SharedString {
    let room = f64::from(f32::from(width - Size::Medium.input_px() * 2.0));
    [title_label(SEARCH_HINT), SEARCH_HINT_SHORT.into()]
        .into_iter()
        .find(|hint| measure(TextRole::Folder, hint) <= room)
        .map(Into::into)
        .unwrap_or_default()
}

/// The button that loads more of the history.
const LOAD_OLDER: &str = "Load older";

/// Its name and tooltip, with how much is loaded: a header without room for the count says it
/// here only. With nothing older left it says so.
pub(crate) fn load_older_title(s: &AppState) -> String {
    if !has_older(s) {
        return "The whole history is loaded".to_owned();
    }
    let loaded = fmt_thousands(s.loaded as u64);
    format!("{LOAD_OLDER} (loaded {loaded} {})", loaded_suffix(s))
}

// The zoom gesture as each platform names it (the wheel handler takes Control or Command).
const ZOOM_OUT_TITLE: &str = if cfg!(target_os = "macos") {
    "Zoom out (⌘ scroll)"
} else {
    "Zoom out (Ctrl+wheel)"
};
const ZOOM_IN_TITLE: &str = if cfg!(target_os = "macos") {
    "Zoom in (⌘ scroll)"
} else {
    "Zoom in (Ctrl+wheel)"
};
const ZOOM_HINT: &str = if cfg!(target_os = "macos") {
    "⌘ scroll to zoom"
} else {
    "Ctrl+wheel to zoom"
};

/// The header's hint: what the wheel does (Shift with it moves the lanes when they do not all
/// fit), dragging and zooming.
pub(crate) fn pan_zoom_hint(lanes_scroll: bool) -> String {
    let lanes = if lanes_scroll {
        "Shift+wheel: branches · "
    } else {
        ""
    };
    format!("wheel: time · {lanes}drag to pan · {ZOOM_HINT}")
}

/// A `.zoom-btn`: a 22 px square glyph button.
fn zoom_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    title: &'static str,
    factor: f64,
    t: &Theme,
    cx: &mut Context<'_, Universe>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(label)
        .tooltip(tooltip(title))
        .size(control::ZOOM_BUTTON)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .cursor_pointer()
        .tab_index(0)
        .focus_ring(t)
        .child(
            Icon::new(icon)
                .size(gitaverse_ui_theme::metrics::icon::DEFAULT)
                .color(t.text),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.zoom_by(factor, None, cx);
        }))
        .into_any_element()
}

/// The header row.
pub(crate) fn header(
    view: &Universe,
    s: &AppState,
    count: &str,
    t: &Theme,
    window: &Window,
    cx: &mut Context<'_, Universe>,
) -> AnyElement {
    let app = view.app(cx);
    // The header fits its own width: the panels beside the graph can have any.
    let width = view.width.get();
    let hint = width >= header_metrics::HINT_FROM;
    let counted = width >= header_metrics::COUNT_FROM;
    let words = width >= header_metrics::WORDS_FROM;
    let sizes = width >= header_metrics::SIZES_FROM;
    // In the narrowest header the star sizes make room for the search while it is typed in.
    let searching = !sizes && input_focused(view.search_input(), window, cx);
    let active = !s.search.trim().is_empty();
    let search_box = div()
        .id("search-box")
        .debug_selector(|| "search-box".to_owned())
        .flex()
        .items_center()
        .gap(space::PX6)
        .h(control::SEARCH_HEIGHT)
        .px(space::PX8)
        .rounded(radius::CONTROL)
        .border_1()
        .border_color(if active { t.warn } else { t.line })
        .bg(t.surface)
        .flex_grow(1.0)
        .flex_shrink(1.0)
        .flex_basis(header_metrics::SEARCH_BASIS)
        .min_w(header_metrics::SEARCH_MIN_WIDTH)
        .max_w(control::SEARCH_MAX_WIDTH)
        .child(Icon::new(IconName::Search).color(t.faint))
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .child(view.search_width.probe(cx))
                .child(
                    bare_input(view.search_input(), "Search commits", t, window, cx)
                        .text_size(font::CODE),
                ),
        )
        .child(
            div()
                .id("search-count")
                .debug_selector(|| "search-count".to_owned())
                .flex_none()
                .font_family(fonts::MONO)
                .text_size(font::CAPTION)
                .text_color(t.warn)
                .child(count.to_owned()),
        );

    let focused = s.focus_head;
    let focus_app = app.clone();
    let focus_head = ChipButton::new("focus-head", FOCUS_HEAD_LABEL)
        .icon(IconName::FilterCenterFocus)
        .show_label(words)
        .on(focused)
        .title(FOCUS_HEAD_TITLE)
        .on_click(move |_, _, _| {
            focus_app.update(|s| {
                s.focus_head = !focused;
                s.solo = None;
                true
            });
        });

    let size_by = SIZE_MODES.iter().fold(
        Seg::new("star-size", "Star size")
            .title("Star size")
            .when(counted, |seg| {
                seg.child(
                    div()
                        .px(space::PX6)
                        .text_size(font::LABEL)
                        .text_color(t.faint)
                        .child("Size by"),
                )
            }),
        |seg, &(mode, label)| {
            let set = app.clone();
            seg.child(
                SegButton::new(mode_id(mode), label)
                    .icon((!sizes).then(|| size_icon(mode)))
                    .when(!sizes, |b| b.title(label))
                    .on(s.size_by == mode)
                    .on_click(move |_, _, _| {
                        set.update(|s| {
                            let changed = s.size_by != mode;
                            s.size_by = mode;
                            changed
                        });
                    }),
            )
        },
    );

    let zoom = s.zoom;
    let reset = div()
        .id("zoom-reset")
        .debug_selector(|| "zoom-reset".to_owned())
        .role(Role::Button)
        .aria_label(zoom_label(zoom))
        .aria_description("Reset zoom")
        .tooltip(tooltip("Reset zoom"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(control::SEG_BUTTON_HEIGHT)
        .min_w(header_metrics::ZOOM_RESET_MIN_WIDTH)
        .px(space::PX4)
        .rounded(radius::SM)
        .text_color(t.muted)
        .font_family(fonts::MONO)
        .font_weight(font::MEDIUM)
        .text_size(font::LABEL)
        .cursor_pointer()
        .tab_index(0)
        .focus_ring(t)
        .child(zoom_label(zoom))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.zoom_by(1.0 / zoom, None, cx);
        }));
    let zoom_seg = Seg::new("zoom", "Zoom")
        .child(zoom_button(
            "zoom-out",
            IconName::Remove,
            "Zoom out",
            ZOOM_OUT_TITLE,
            1.0 / BUTTON_ZOOM,
            t,
            cx,
        ))
        .child(reset)
        .child(zoom_button(
            "zoom-in",
            IconName::Add,
            "Zoom in",
            ZOOM_IN_TITLE,
            BUTTON_ZOOM,
            t,
            cx,
        ));

    // It keeps its whole text: the search box is what gets narrower.
    let loaded = div()
        .debug_selector(|| "loaded-count".to_owned())
        .flex()
        .flex_none()
        .gap(space::PX4)
        .whitespace_nowrap()
        .text_size(font::CODE)
        .text_color(t.muted)
        .child("Loaded")
        .child(
            div()
                .font_family(fonts::MONO)
                .text_color(t.text)
                .child(fmt_thousands(s.loaded as u64)),
        )
        .child(loaded_suffix(s));
    let more = app.clone();

    gitaverse_ui_theme::widgets::pane_head(t)
        .relative()
        .child(view.width.probe(cx))
        .when(!words, |d| d.gap(space::PX6))
        .when(sizes, |d| d.child(eyebrow("Universe", t)))
        .when(hint, |d| {
            d.child(
                div()
                    .text_size(font::CODE)
                    .text_color(t.faint)
                    .child(pan_zoom_hint(view.lanes_overflow())),
            )
        })
        .child(search_box)
        .child(focus_head)
        .when(!searching, |d| d.child(size_by))
        .child(zoom_seg)
        .child(div().flex_1())
        .when(counted, |d| d.child(loaded))
        .child(
            Button::new("load-older-head", if words { LOAD_OLDER } else { "" })
                .disabled(!has_older(s))
                .aria_label(load_older_title(s))
                .title(load_older_title(s))
                .when(!words, |b| b.icon(IconName::History))
                .ghost()
                .on_click(move |_, _, _| more.load_more()),
        )
        .text_color(t.text)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::initial_state;

    use super::*;

    #[test]
    fn the_search_hint_is_whole_or_not_there() {
        // The input keeps 10 px at each side.
        let hint = |width| {
            search_hint(width, &|_, text| {
                6.0 * f64::from(u8::try_from(text.chars().count()).unwrap())
            })
        };
        assert!(hint(Pixels::MAX).starts_with("Message, SHA or author"));
        let long = 6.0 * f32::from(u8::try_from(hint(Pixels::MAX).chars().count()).unwrap()) + 20.0;
        assert_eq!(hint(gpui::px(long)), hint(Pixels::MAX));
        assert_eq!(hint(gpui::px(long - 1.0)), "Search");
        assert_eq!(hint(gpui::px(56.0)), "Search");
        assert_eq!(hint(gpui::px(55.0)), "");
    }

    #[test]
    fn load_older_says_how_much_is_loaded() {
        let mut s = initial_state(false);
        s.loaded = 2_000;
        assert_eq!(load_older_title(&s), "Load older (loaded 2,000 of 48,213)");
    }
}
