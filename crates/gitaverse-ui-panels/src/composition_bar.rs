//! The composition bar above the changed-files tree (Rust addition, board A of the change map):
//! one bar of segment buttons splitting the change's added lines by layer, by code, tests and
//! docs, or by crate ([`gitaverse_ui_model::composition`]), with its legend, the split control,
//! "Tests under code" and, for the working copy, which files it splits.
//!
//! Each segment is a button named after what it measures (`UI: 1,240 added lines, 46 percent`);
//! a click shows only its files in the tree (again: every file). Segments are separated by a
//! 1 px gap inside a 1 px outline and the legend names every colour, so colour is never the only
//! signal (WCAG 1.4.11); a focused segment draws the focus ring outside the bar, so a 3 px
//! segment is still visibly focused.

use std::sync::Arc;

use gitaverse_ui_model::composition::{Composition, Measure, Segment, Split, compose};
use gitaverse_ui_model::file_tree::TreeSide;
use gitaverse_ui_model::graph::fmt_thousands;
use gitaverse_ui_model::{AppState, AppStore, FileStat, LayerMap, WipScope};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{ChipButton, FocusRing as _, Seg, SegButton, static_text};
use gitaverse_ui_theme::{IconName, Theme};
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rgba, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px, relative,
};

use crate::changed_files::{InputKey, input_files, input_key};

/// The bar's height.
const BAR_HEIGHT: Pixels = px(10.0);
/// The narrowest segment.
const MIN_SEGMENT: Pixels = px(3.0);
/// A legend swatch.
const SWATCH: Pixels = px(8.0);

/// What a bar is computed from.
#[derive(Clone, PartialEq)]
struct BarKey {
    inputs: Vec<InputKey>,
    split: Split,
    layers: LayersRef,
}

/// A layer map compared by identity.
#[derive(Clone)]
struct LayersRef(Arc<LayerMap>);

impl PartialEq for LayersRef {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// The last bar computed, kept while its inputs stay the same (the panel renders far more
/// often than the files change).
#[derive(Default)]
pub(crate) struct BarMemo {
    key: Option<BarKey>,
    value: Option<Composition>,
    /// How many times the bar was computed (tests).
    built: usize,
}

impl BarMemo {
    /// The bar of the trees of `sides` in `s`; `None` while one of them is loading.
    pub(crate) fn get(&mut self, s: &AppState, sides: &[TreeSide]) -> Option<&Composition> {
        let key = BarKey {
            inputs: sides.iter().map(|side| input_key(s, *side)).collect(),
            split: s.tree_ui.split,
            layers: LayersRef(Arc::clone(&s.layer_map)),
        };
        if self.key.as_ref() != Some(&key) {
            let mut files: Vec<FileStat> = Vec::new();
            let mut loading = false;
            for input in &key.inputs {
                match input_files(s, input) {
                    Some(f) => files.extend(f.iter().cloned()),
                    None => loading = true,
                }
            }
            self.value = (!loading).then(|| compose(&files, &s.layer_map, key.split));
            self.key = Some(key);
            self.built += 1;
        }
        self.value.as_ref()
    }

    /// How many times the bar was computed.
    pub(crate) fn built(&self) -> usize {
        self.built
    }
}

/// The trees the working copy's bar splits.
pub(crate) fn wip_sides(scope: WipScope) -> &'static [TreeSide] {
    match scope {
        WipScope::All => &[TreeSide::Unstaged, TreeSide::Staged],
        WipScope::Staged => &[TreeSide::Staged],
        WipScope::Unstaged => &[TreeSide::Unstaged],
    }
}

/// `46` for 462 permille (rounded).
fn percent(permille: u16) -> u16 {
    (permille + 5) / 10
}

/// The accessible name of a segment: `UI: 1,240 added lines, 46 percent`.
pub(crate) fn segment_name(seg: &Segment, measure: Measure) -> String {
    let what = match measure {
        Measure::Added => "added",
        Measure::Deleted => "deleted",
    };
    let n = seg.measured(measure);
    format!(
        "{}: {} {what} {}, {} percent",
        seg.label,
        fmt_thousands(u64::from(n)),
        if n == 1 { "line" } else { "lines" },
        percent(seg.permille)
    )
}

/// The colour of segment `i` of `c`: a layer keeps its legend position's colour, "Other" and
/// "Others" are `muted`.
fn segment_color(seg: &Segment, i: usize, split: Split, layers: &LayerMap, t: &Theme) -> Rgba {
    match split {
        Split::Layer if &*seg.label == LayerMap::OTHER => t.muted,
        Split::Layer => t.chart_color(layers.rank(&seg.label)),
        Split::Crate if seg.key.is_empty() => t.muted,
        Split::Crate | Split::CodeVsTests => t.chart_color(i),
    }
}

/// The bar with its controls and legend, for the tree of `side` (the working copy's bar also
/// offers its scope).
pub(crate) fn composition_bar(
    c: &Composition,
    side: TreeSide,
    s: &AppState,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let split = s.tree_ui.split;
    let filter = match side {
        TreeSide::Commit => Arc::clone(&s.tree_ui.commit.filter),
        TreeSide::Staged | TreeSide::Unstaged => Arc::clone(&s.tree_ui.wip.filter),
    };
    let wip = side != TreeSide::Commit;
    let prefix = if wip { "wip" } else { "commit" };
    let split_button = |value: Split, id: &str, label: &str| {
        let store = Arc::clone(store);
        SegButton::new(
            SharedString::from(format!("{prefix}-split-{id}")),
            label.to_owned(),
        )
        .on(split == value)
        .on_click(move |_, _, _| store.set_composition_split(value))
    };
    let scope = wip.then(|| {
        let scope_button = |value: WipScope, id: &str, label: &str| {
            let store = Arc::clone(store);
            SegButton::new(
                SharedString::from(format!("wip-scope-{id}")),
                label.to_owned(),
            )
            .on(s.tree_ui.wip_scope == value)
            .on_click(move |_, _, _| store.set_wip_scope(value))
        };
        Seg::new("wip-scope", "Files the bar splits")
            .child(scope_button(WipScope::All, "all", "All"))
            .child(scope_button(WipScope::Staged, "staged", "Staged"))
            .child(scope_button(WipScope::Unstaged, "unstaged", "Unstaged"))
    });
    let nest = {
        let store = Arc::clone(store);
        ChipButton::new(
            SharedString::from(format!("{prefix}-tests-nested")),
            "Tests under code",
        )
        .icon(IconName::AccountTree)
        .on(s.tree_ui.commit.nest_tests)
        .title("Show tests under the code they test")
        .on_click(move |_, _, _| store.toggle_nest_tests())
    };
    let controls = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::PX6)
        .child(
            Seg::new(
                SharedString::from(format!("{prefix}-split")),
                "Split the bar by",
            )
            .child(split_button(Split::Layer, "layer", "Layer"))
            .child(split_button(Split::CodeVsTests, "kind", "Code vs tests"))
            .child(split_button(Split::Crate, "crate", "Crate")),
        )
        .children(scope)
        .child(nest);
    let segments = c.segments.iter().enumerate().map(|(i, seg)| {
        let color = segment_color(seg, i, split, &s.layer_map, t);
        let pressed = !seg.key.is_empty() && *seg.key == *filter;
        let store = Arc::clone(store);
        let key = Arc::clone(&seg.key);
        let id = format!("{prefix}-segment-{i}");
        let debug = format!("{prefix}-segment-{}", seg.label);
        div()
            .id(SharedString::from(id))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(segment_name(seg, c.measure))
            .aria_toggled(if pressed {
                Toggled::True
            } else {
                Toggled::False
            })
            .h_full()
            .flex_shrink(1.0)
            .min_w(MIN_SEGMENT)
            .w(relative(f32::from(seg.permille) / 1000.0))
            .bg(color)
            .when(pressed, |d| d.border_1().border_color(t.text))
            .cursor_pointer()
            .tab_index(0)
            .focus_ring(t)
            .tooltip(gitaverse_ui_theme::widgets::tooltip(segment_name(
                seg, c.measure,
            )))
            .on_click(move |_, _, _| store.filter_layer(side, &key))
    });
    let legend = c.segments.iter().enumerate().map(|(i, seg)| {
        let color = segment_color(seg, i, split, &s.layer_map, t);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX4)
            .child(div().flex_none().size(SWATCH).rounded(radius::XS).bg(color))
            .child(format!("{} {}%", seg.label, percent(seg.permille)))
    });
    let note = match (c.measure, c.uncounted_files) {
        (Measure::Deleted, _) => Some("Nothing added: the bar splits deleted lines".to_owned()),
        (_, 0) => None,
        (_, 1) => Some("1 file not counted".to_owned()),
        (_, n) => Some(format!("{} files not counted", fmt_thousands(u64::from(n)))),
    };
    let uncounted = (c.measure == Measure::Deleted && c.uncounted_files > 0).then(|| {
        format!(
            "{} not counted",
            if c.uncounted_files == 1 {
                "1 file".to_owned()
            } else {
                format!("{} files", c.uncounted_files)
            }
        )
    });
    div()
        .id(SharedString::from(format!("{prefix}-composition")))
        .debug_selector(move || format!("{prefix}-composition"))
        .w_full()
        .flex()
        .flex_col()
        .flex_none()
        .gap(space::PX6)
        .px(space::PX16)
        .py(space::PX8)
        .child(controls)
        .when(!c.segments.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{prefix}-bar")))
                    .role(Role::Group)
                    .aria_label(match c.measure {
                        Measure::Added => "Added lines by part",
                        Measure::Deleted => "Deleted lines by part",
                    })
                    .w_full()
                    .h(BAR_HEIGHT)
                    .flex()
                    .gap(px(1.0))
                    .p(px(1.0))
                    .rounded(radius::XS)
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.line2)
                    .children(segments),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::PX10)
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .children(legend),
            )
        })
        .children(note.into_iter().chain(uncounted).enumerate().map(|(i, n)| {
            static_text(SharedString::from(format!("{prefix}-bar-note-{i}")), n)
                .text_size(font::SMALL)
                .text_color(t.faint)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(label: &str, add: u32, del: u32, permille: u16) -> Segment {
        Segment {
            key: Arc::from(format!("layer:{label}")),
            label: Arc::from(label),
            add,
            del,
            files: 1,
            permille,
        }
    }

    #[test]
    fn segments_are_named_after_what_they_measure() {
        assert_eq!(
            segment_name(&seg("UI", 1240, 3, 462), Measure::Added),
            "UI: 1,240 added lines, 46 percent"
        );
        assert_eq!(
            segment_name(&seg("Docs", 0, 1, 1000), Measure::Deleted),
            "Docs: 1 deleted line, 100 percent"
        );
        assert_eq!(percent(4), 0);
        assert_eq!(percent(5), 1);
    }

    #[test]
    fn layers_keep_their_legend_colour_and_other_is_muted() {
        let t = Theme::DARK;
        let map = LayerMap::default_rules();
        let core = seg("Core", 1, 0, 500);
        assert_eq!(segment_color(&core, 0, Split::Layer, &map, &t), t.chart[2]);
        let other = seg(LayerMap::OTHER, 1, 0, 500);
        assert_eq!(segment_color(&other, 1, Split::Layer, &map, &t), t.muted);
        let others = Segment {
            key: Arc::from(""),
            ..seg("Others", 1, 0, 10)
        };
        assert_eq!(segment_color(&others, 6, Split::Crate, &map, &t), t.muted);
        assert_eq!(
            segment_color(&core, 1, Split::CodeVsTests, &map, &t),
            t.chart[1]
        );
        assert_eq!(wip_sides(WipScope::All).len(), 2);
        assert_eq!(wip_sides(WipScope::Staged), [TreeSide::Staged]);
    }
}
