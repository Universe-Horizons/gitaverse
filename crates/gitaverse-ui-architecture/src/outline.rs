//! [`ArchOutline`]: the left panel of Architecture (ui-spec.md section 6): the filter box, the
//! sections with their counts and the virtualised rows of every part, one tab stop with the
//! tree's keys (Up, Down, Left, Right, Home, End, Enter).
//!
//! The rows are `gitaverse_ui_model::architecture::outline`, built once per model, filter and
//! collapsed sections; only the rows on screen get elements. Selecting a row selects the part
//! everywhere (the diagram scrolls to it when it draws it); a row's tooltip names the diagram
//! that draws a part the current one does not. Pointing at a row, or moving the keyboard's row
//! while the outline has the focus, lights the part's neighbourhood in the diagram.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchModel, ArchView, ElementKind, FILTER_PLACEHOLDER, ICON_KEY, OutlineItem, OutlineRow,
    OutlineSection, confidence_chip, drawn_in_text, outline,
};
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    FocusRing as _, TOOLTIP_DELAY, bare_input, eyebrow_heading, filter_box, focus_ring_shadows,
    pane_head, static_text, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, theme};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role, ScrollStrategy, SharedString,
    Size, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{VirtualListScrollHandle, v_virtual_list};

use crate::labels::{FILTER_NAME, NO_MATCH, OUTLINE};
use crate::paint::{badge, chip, chip_shape, icon_of};
use crate::sizes::{OUTLINE_INDENT, OUTLINE_ROW, OUTLINE_SECTION, SMALL_CHIP, SMALL_CHIP_ICON};

/// The rows of one model, filter and set of collapsed sections, with their heights.
struct Listed {
    model: Arc<ArchModel>,
    filter: String,
    collapsed: BTreeSet<String>,
    rows: Vec<OutlineRow>,
    sizes: Rc<Vec<Size<Pixels>>>,
}

/// The key of a row: its item's key, or `section:<name>`.
fn row_key(row: &OutlineRow) -> String {
    match row {
        OutlineRow::Section(s) => format!("section:{}", s.name),
        OutlineRow::Item(i) => i.key.clone(),
    }
}

/// The outline of the active tab's Architecture.
pub struct ArchOutline {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    filter: Entity<InputState>,
    rows: Option<Rc<Listed>>,
    /// The keyboard's row (its key).
    active: Option<String>,
    /// The keyboard's row moved: scroll it into view.
    pending_scroll: bool,
    renders: usize,
    rows_built: usize,
    lists_built: usize,
    _subscriptions: Vec<Subscription>,
}

impl ArchOutline {
    /// The outline over `store`.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let initial = store
            .read(cx)
            .state()
            .active_architecture()
            .map(|v| v.filter.clone())
            .unwrap_or_default();
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(FILTER_PLACEHOLDER)
                .default_value(initial)
        });
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.app_store(cx).set_arch_filter(&value);
                }
            }),
            cx.on_focus(&focus, window, |this, _, cx| this.hover_active(cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.unhover_active(cx)),
        ];
        Self {
            store,
            focus,
            scroll: VirtualListScrollHandle::new(),
            filter,
            rows: None,
            active: None,
            pending_scroll: false,
            renders: 0,
            rows_built: 0,
            lists_built: 0,
            _subscriptions: subscriptions,
        }
    }

    /// How many times this view rendered.
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// How many row elements were built so far (only the rows on screen get one).
    pub fn rows_built(&self) -> usize {
        self.rows_built
    }

    /// How many times the rows were listed from the model (once per model, filter and
    /// collapsed sections).
    pub fn lists_built(&self) -> usize {
        self.lists_built
    }

    /// How many rows the outline lists.
    pub fn row_count(&self) -> usize {
        self.rows.as_ref().map_or(0, |r| r.rows.len())
    }

    /// The tree's focus handle.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The keyboard's row (its key).
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// The rows of `v`, listed again only when the model, the filter or the collapsed sections
    /// changed.
    fn rows_of(&mut self, model: &Arc<ArchModel>, v: &ArchView) -> Rc<Listed> {
        if let Some(r) = &self.rows
            && Arc::ptr_eq(&r.model, model)
            && r.filter == v.filter
            && r.collapsed == v.collapsed
        {
            return Rc::clone(r);
        }
        let rows = outline(model, None, &v.filter, &v.collapsed);
        let sizes = rows
            .iter()
            .map(|r| {
                let h = match r {
                    OutlineRow::Section(_) => OUTLINE_SECTION,
                    OutlineRow::Item(_) => OUTLINE_ROW,
                };
                size(px(0.0), h)
            })
            .collect();
        let r = Rc::new(Listed {
            model: Arc::clone(model),
            filter: v.filter.clone(),
            collapsed: v.collapsed.clone(),
            rows,
            sizes: Rc::new(sizes),
        });
        self.lists_built += 1;
        self.rows = Some(Rc::clone(&r));
        r
    }

    /// The element of the keyboard's row, when it is an item.
    fn active_item(&self) -> Option<&OutlineItem> {
        let key = self.active.as_deref()?;
        self.rows.as_ref()?.rows.iter().find_map(|r| match r {
            OutlineRow::Item(i) if i.key == key => Some(i),
            _ => None,
        })
    }

    /// While the outline has the focus, its keyboard row lights the part in the diagram.
    fn hover_active(&mut self, cx: &mut Context<'_, Self>) {
        let id = self.active_item().and_then(|i| i.id.clone());
        self.app_store(cx).set_arch_hover(id);
    }

    /// The outline lost the focus: its keyboard row no longer lights anything.
    fn unhover_active(&mut self, cx: &mut Context<'_, Self>) {
        let store = self.app_store(cx);
        let id = self.active_item().and_then(|i| i.id.clone());
        let ours = store
            .state()
            .active_architecture()
            .is_some_and(|v| v.hover.is_some() && v.hover == id);
        if ours {
            store.set_arch_hover(None);
        }
    }

    fn move_to(&mut self, ix: usize, window: &Window, cx: &mut Context<'_, Self>) {
        let Some(rows) = self.rows.clone() else {
            return;
        };
        let Some(row) = rows.rows.get(ix) else {
            return;
        };
        self.active = Some(row_key(row));
        self.pending_scroll = true;
        if self.focus.is_focused(window) {
            self.hover_active(cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &e.keystroke;
        if ks.modifiers.modified() {
            return;
        }
        let Some(rows) = self.rows.clone() else {
            return;
        };
        if rows.rows.is_empty() {
            return;
        }
        let last = rows.rows.len() - 1;
        let cur = self
            .active
            .as_ref()
            .and_then(|k| rows.rows.iter().position(|r| &row_key(r) == k));
        let store = self.app_store(cx);
        match ks.key.as_str() {
            "down" => self.move_to(cur.map_or(0, |i| (i + 1).min(last)), window, cx),
            "up" => self.move_to(cur.map_or(0, |i| i.saturating_sub(1)), window, cx),
            "home" => self.move_to(0, window, cx),
            "end" => self.move_to(last, window, cx),
            "right" => match cur.and_then(|i| rows.rows.get(i).map(|r| (i, r))) {
                Some((_, OutlineRow::Section(s))) if s.collapsed => {
                    store.toggle_arch_section(s.name);
                }
                Some((i, OutlineRow::Section(_))) => self.move_to((i + 1).min(last), window, cx),
                Some(_) => {}
                None => self.move_to(0, window, cx),
            },
            "left" => match cur.and_then(|i| rows.rows.get(i).map(|r| (i, r))) {
                Some((_, OutlineRow::Section(s))) if !s.collapsed => {
                    store.toggle_arch_section(s.name);
                }
                Some((i, OutlineRow::Item(_))) => {
                    if let Some(p) = (0..i)
                        .rev()
                        .find(|&j| matches!(rows.rows.get(j), Some(OutlineRow::Section(_))))
                    {
                        self.move_to(p, window, cx);
                    }
                }
                Some(_) => {}
                None => self.move_to(0, window, cx),
            },
            "enter" | "space" => match cur.and_then(|i| rows.rows.get(i)) {
                Some(OutlineRow::Section(s)) => store.toggle_arch_section(s.name),
                Some(OutlineRow::Item(item)) => {
                    if let Some(id) = &item.id {
                        store.select_arch_element(Some(id.clone()));
                    }
                }
                None => self.move_to(0, window, cx),
            },
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let store = self.app_store(cx);
        let s = self.store.read(cx).state();
        let Some(v) = s.active_architecture() else {
            return Vec::new();
        };
        let Some(rows) = self.rows.clone() else {
            return Vec::new();
        };
        let focused = self.focus.is_focused(window);
        let total = rows.rows.len();
        range
            .filter_map(|ix| {
                let row = rows.rows.get(ix)?;
                self.rows_built += 1;
                let active = self.active.as_deref() == Some(row_key(row).as_str());
                Some(match row {
                    OutlineRow::Section(sec) => {
                        section_row(sec, ix, total, active && focused, &store, &t, cx)
                    }
                    OutlineRow::Item(item) => {
                        item_row(item, ix, total, active && focused, v, &store, &t, cx)
                    }
                })
            })
            .collect()
    }
}

fn section_row(
    sec: &OutlineSection,
    ix: usize,
    total: usize,
    ring: bool,
    store: &Arc<AppStore>,
    t: &Theme,
    cx: &mut Context<'_, ArchOutline>,
) -> AnyElement {
    let name = sec.name;
    let store = Arc::clone(store);
    let debug = format!("arch-outline-section-{name}");
    let aria = format!("{name}, {}", sec.count);
    let _ = cx;
    div()
        .id(SharedString::from(format!("arch-outline-section-{name}")))
        .debug_selector(move || debug)
        .role(Role::TreeItem)
        .aria_label(aria)
        .aria_level(1)
        .aria_position_in_set(ix + 1)
        .aria_size_of_set(total)
        .aria_expanded(!sec.collapsed)
        .when(ring, StatefulInteractiveElement::aria_active_descendant)
        .flex()
        .items_center()
        .gap(space::PX6)
        .h(OUTLINE_SECTION)
        .px(space::PX8)
        .rounded(radius::ROW)
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .when(ring, |d| d.shadow(focus_ring_shadows(t)))
        .child(
            Icon::new(if sec.collapsed {
                IconName::ChevronRight
            } else {
                IconName::ExpandMore
            })
            .size(icon::SMALL)
            .color(t.faint),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::LABEL)
                .font_weight(font::SEMIBOLD)
                .text_color(t.muted)
                .child(name.to_uppercase()),
        )
        .child(
            div()
                .flex_none()
                .text_size(font::CAPTION)
                .text_color(t.faint)
                .child(sec.count.to_string()),
        )
        .on_click(move |_, _, _| store.toggle_arch_section(name))
        .into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "a row of the virtual list: the item, its place, its state, the store and the theme"
)]
fn item_row(
    item: &OutlineItem,
    ix: usize,
    total: usize,
    ring: bool,
    v: &ArchView,
    store: &Arc<AppStore>,
    t: &Theme,
    cx: &mut Context<'_, ArchOutline>,
) -> AnyElement {
    let selected = item.id.is_some() && item.id == v.selection;
    let drawn_here = item.diagram == v.diagram
        && item
            .id
            .as_ref()
            .is_none_or(|id| v.layout.as_ref().is_none_or(|l| l.node_of(id).is_some()));
    let tip = (!drawn_here).then(|| drawn_in_text(item.diagram));
    let debug = format!("arch-outline-{}", item.key);
    let hover_store = Arc::clone(store);
    let hover_id = item.id.clone();
    let key = item.key.clone();
    let click = cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.active = Some(key.clone());
        let id = this.active_item().and_then(|i| i.id.clone());
        if let Some(id) = id {
            this.app_store(cx).select_arch_element(Some(id));
        }
        let _ = window;
        cx.notify();
    });
    div()
        .id(SharedString::from(format!("arch-outline-{}", item.key)))
        .debug_selector(move || debug)
        .role(Role::TreeItem)
        .aria_label(item.aria.clone())
        .aria_level(2)
        .aria_position_in_set(ix + 1)
        .aria_size_of_set(total)
        .aria_selected(selected)
        .when(ring, StatefulInteractiveElement::aria_active_descendant)
        .flex()
        .items_center()
        .gap(space::PX6)
        .h(OUTLINE_ROW)
        .pl(OUTLINE_INDENT)
        .pr(space::PX8)
        .rounded(radius::ROW)
        .cursor_pointer()
        .when(selected, |d| d.bg(t.accent_soft))
        .when(!selected, |d| d.hover(|s| s.bg(t.surface)))
        .when(ring, |d| d.shadow(focus_ring_shadows(t)))
        .child({
            let round = item
                .id
                .as_ref()
                .is_some_and(|id| id.kind() == ElementKind::Actor);
            let debug = format!("arch-outline-{}-chip-{}", item.key, chip_shape(round));
            chip(
                t.arch_color(item.tone),
                item.icon,
                SMALL_CHIP,
                SMALL_CHIP_ICON,
                round,
                t,
            )
            .debug_selector(move || debug)
        })
        .child(
            div()
                .flex_none()
                .max_w_3_4()
                .truncate()
                .text_size(font::UI)
                .child(item.name.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.faint)
                .child(item.detail.clone()),
        )
        .when(item.secret, |d| {
            d.child(Icon::new(icon_of(ICON_KEY)).size(icon::SMALL).color(t.warn))
        })
        .children(confidence_chip(item.confidence).map(|c| {
            div()
                .flex_none()
                .text_size(font::CAPTION)
                .font_weight(font::SEMIBOLD)
                .text_color(t.warn)
                .child(c)
        }))
        .children(badge(item.status, 1.0, true, t))
        .when_some(hover_id, move |d, id| {
            d.on_hover(move |hovered: &bool, _, _| {
                if *hovered {
                    hover_store.set_arch_hover(Some(id.clone()));
                } else {
                    let still = hover_store
                        .state()
                        .active_architecture()
                        .is_some_and(|v| v.hover.as_ref() == Some(&id));
                    if still {
                        hover_store.set_arch_hover(None);
                    }
                }
            })
        })
        .when_some(tip, |d, tip| {
            let debug = format!("arch-outline-tip-{}-{tip}", item.key);
            d.tooltip(tooltip(tip))
                .tooltip_show_delay(TOOLTIP_DELAY)
                .child(div().absolute().size_0().debug_selector(move || debug))
        })
        .on_click(click)
        .into_any_element()
}

impl Render for ArchOutline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders += 1;
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let Some((v, model)) = s
            .active_architecture()
            .filter(|v| v.shown)
            .and_then(|v| v.model.clone().map(|m| (v, m)))
        else {
            return div().id("arch-outline").size_full().into_any_element();
        };
        // The filter as the store holds it (the store may clear it).
        if self.filter.read(cx).value() != v.filter.as_str() {
            let wanted = v.filter.clone();
            self.filter
                .update(cx, |input, cx| input.set_value(wanted, window, cx));
        }
        let rows = self.rows_of(&model, v);
        if self
            .active
            .as_ref()
            .is_some_and(|k| !rows.rows.iter().any(|r| &row_key(r) == k))
        {
            self.active = None;
        }
        if self.pending_scroll
            && let Some(ix) = self
                .active
                .as_ref()
                .and_then(|k| rows.rows.iter().position(|r| &row_key(r) == k))
        {
            self.pending_scroll = false;
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        let total = rows.rows.len();
        let filter = filter_box(IconName::FilterList, &t)
            .debug_selector(|| "arch-outline-filter".to_owned())
            .flex_none()
            .m(space::PX8)
            .child(bare_input(&self.filter, FILTER_NAME, &t, window, cx));
        let tree = div()
            .id("arch-outline-tree")
            .debug_selector(|| "arch-outline-tree".to_owned())
            .role(Role::Tree)
            .aria_label(OUTLINE)
            .aria_size_of_set(total)
            .track_focus(&self.focus)
            .focus_ring(&t)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(space::PX4)
            .map(|d| {
                if total == 0 {
                    d.child(
                        static_text("arch-outline-empty", NO_MATCH)
                            .px(space::PX8)
                            .text_size(font::SMALL)
                            .text_color(t.faint),
                    )
                } else {
                    d.child(
                        v_virtual_list(
                            cx.entity(),
                            "arch-outline-rows",
                            Rc::clone(&rows.sizes),
                            |this: &mut Self, range, window, cx| {
                                this.render_rows(range, window, cx)
                            },
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                }
            });
        div()
            .id("arch-outline")
            .debug_selector(|| "arch-outline".to_owned())
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                pane_head(&t)
                    .debug_selector(|| "arch-outline-head".to_owned())
                    .child(eyebrow_heading("arch-outline-heading", OUTLINE, &t)),
            )
            .child(filter)
            .child(tree)
            .into_any_element()
    }
}
