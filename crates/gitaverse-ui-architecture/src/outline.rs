//! [`ArchOutline`]: the left panel of Architecture (ui-spec.md section 6): the filter box, the
//! sections with their counts and the virtualised rows of every part, one tab stop with the
//! tree's keys (Up, Down, Left, Right, Home, End, Enter).
//!
//! The rows are `gitaverse_ui_model::architecture::arch_outline`, built once per model,
//! comparison, history, filter and collapsed sections; only the rows on screen get elements.
//! With a baseline the status chips (All, New, Changed, Removed with their counts) sit under the
//! filter, and each row shows its status badge and its age; a removed part's row is muted with
//! its name struck through. Each row spans the panel and never draws outside itself: when it is
//! too narrow its second text gives way first, then its age's text (the dot stays), then its
//! name down to `OUTLINE_NAME_MIN`; the badge, the confidence chip and the key icon are never
//! cut. Selecting a row selects the part
//! everywhere (the diagram scrolls to it when it draws it); a row's tooltip names the diagram
//! that draws a part the current one does not. Pointing at a row, or moving the keyboard's row
//! while the outline has the focus, lights the part's neighbourhood in the diagram.
//!
//! Curation (ui-spec.md section 11): the section "Hidden" (collapsed until opened) lists the
//! hidden parts, each with **Show again**; "No longer found" lists the corrections whose part is
//! gone, each with **Forget**. Enter on such a row presses its button.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    ArchAges, ArchModel, ArchView, ElementId, ElementKind, FILTER_PLACEHOLDER, FORGET_LABEL,
    ModelDiff, OutlineAction, OutlineItem, OutlineRow, OutlineSection, Override, SHOW_AGAIN_LABEL,
    Status, StatusChip, StatusFilter, arch_outline, confidence_chip, drawn_in_text, status_chips,
};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, MeasuredWidth, TOOLTIP_DELAY, bare_input, eyebrow_heading, filter_box,
    focus_ring_shadows, hide_panel_button, pane_head, static_text, tooltip,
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

use crate::labels::{FILTER_NAME, NO_MATCH, OUTLINE, STATUS_CHIPS};
use crate::paint::{badge, chip, chip_shape, outline_age_mark, status_color, status_glyph};
use crate::sizes::{
    OUTLINE_INDENT, OUTLINE_NAME_MIN, OUTLINE_ROW, OUTLINE_SECTION, OUTLINE_WORDS_FROM, SMALL_CHIP,
    SMALL_CHIP_ICON, STATUS_SQUARE,
};

/// The rows of one model, comparison, history, filter and set of collapsed sections, with their
/// heights.
struct Listed {
    model: Arc<ArchModel>,
    merged: Option<Arc<ArchModel>>,
    diff: Option<Arc<ModelDiff>>,
    ages: Option<Arc<ArchAges>>,
    head: Option<Arc<ArchModel>>,
    label: Option<String>,
    filter: String,
    collapsed: BTreeSet<String>,
    /// The corrections: the curation's sections list them.
    overrides: Arc<BTreeMap<ElementId, Override>>,
    rows: Vec<OutlineRow>,
    sizes: Rc<Vec<Size<Pixels>>>,
}

/// `a` and `b` are the same `Arc` (or both absent).
fn same<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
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
    width: MeasuredWidth,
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
            width: MeasuredWidth::default(),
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

    /// The rows of `v` at `now_ms`, listed again only when the model, the comparison, the
    /// history, the filter or the collapsed sections changed (an age's words change by the day,
    /// not with each render).
    fn rows_of(&mut self, model: &Arc<ArchModel>, v: &ArchView, now_ms: i64) -> Rc<Listed> {
        if let Some(r) = &self.rows
            && Arc::ptr_eq(&r.model, model)
            && same(r.merged.as_ref(), v.merged.as_ref())
            && same(r.diff.as_ref(), v.diff.as_ref())
            && same(r.ages.as_ref(), v.ages.as_ref())
            && same(r.head.as_ref(), v.head_model.as_ref())
            && r.label == v.diff_label
            && r.filter == v.filter
            && r.collapsed == v.collapsed
            && Arc::ptr_eq(&r.overrides, &v.overrides)
        {
            return Rc::clone(r);
        }
        let rows = arch_outline(v, now_ms);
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
            merged: v.merged.clone(),
            diff: v.diff.clone(),
            ages: v.ages.clone(),
            head: v.head_model.clone(),
            label: v.diff_label.clone(),
            filter: v.filter.clone(),
            collapsed: v.collapsed.clone(),
            overrides: Arc::clone(&v.overrides),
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
                    if let Some(action) = &item.action {
                        run_action(action, &store);
                    } else if let Some(id) = &item.id {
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
        let words = self.width.get() >= OUTLINE_WORDS_FROM;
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
                        let floor = name_floor(&item.name, window);
                        item_row(
                            item,
                            ix,
                            total,
                            active && focused,
                            floor,
                            words,
                            v,
                            &store,
                            &t,
                            cx,
                        )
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
        .w_full()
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

/// The narrowest a row cuts the name `name` to: [`OUTLINE_NAME_MIN`], or the name's own width
/// when it is narrower (a short name is never padded).
fn name_floor(name: &str, window: &Window) -> Pixels {
    let text = SharedString::from(name.replace('\n', " "));
    let style = window.text_style();
    let run = style.to_run(text.len());
    let width = window
        .text_system()
        .shape_line(text, font::UI, &[run], None)
        .width;
    width.min(OUTLINE_NAME_MIN)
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
    name_floor: Pixels,
    words: bool,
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
    let removed = item.status == Some(Status::Removed);
    let name_debug = format!(
        "arch-outline-{}-name{}",
        item.key,
        if removed { "-struck" } else { "" }
    );
    let age_debug = item
        .age
        .as_ref()
        .map(|a| format!("arch-outline-{}-age:{}", item.key, a.chip));
    let dot_debug = format!("arch-outline-{}-age-dot", item.key);
    let detail_debug = format!("arch-outline-{}-detail", item.key);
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
        .w_full()
        .min_w_0()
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
            // A removed part has lost its colour (section 15.3).
            let fill = if removed {
                t.faint
            } else {
                t.arch_color(item.tone)
            };
            chip(fill, item.icon, SMALL_CHIP, SMALL_CHIP_ICON, round, t)
                .debug_selector(move || debug)
        })
        // The name keeps its width while the row has room; it is cut last, never under its
        // floor.
        .child(
            div()
                .debug_selector(move || name_debug)
                .flex_initial()
                .min_w(name_floor)
                .truncate()
                .text_size(font::UI)
                .when(removed, |d| d.text_color(t.muted).line_through())
                .child(item.name.clone()),
        )
        // The second text takes only the room left over: it gives way first.
        .child(
            div()
                .debug_selector(move || detail_debug)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(font::SMALL)
                .text_color(t.faint)
                .child(item.detail.clone()),
        )
        // Where the two do not fit, the badge says what matters more; Details say both.
        .children(
            confidence_chip(item.confidence)
                .filter(|_| words || item.status.is_none())
                .map(|c| {
            div()
                .flex_none()
                .text_size(font::CAPTION)
                .font_weight(font::SEMIBOLD)
                .text_color(t.warn)
                .child(c)
        }),
        )
        .children(item.status.and_then(|s| {
            let key = item.key.clone();
            let word = gitaverse_ui_model::architecture::status_word(s);
            badge(Some(s), 1.0, words, t)
                .map(|b| b.debug_selector(move || format!("arch-outline-{key}-badge-{word}")))
        }))
        .children(
            item.age
                .as_ref()
                .zip(age_debug)
                .map(|(a, debug)| {
                    outline_age_mark(a, dot_debug, t).debug_selector(move || debug)
                }),
        )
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
        .children(item.action.as_ref().map(|a| action_button(a, store)))
        .on_click(click)
        .into_any_element()
}

/// What the button of a curation row does: shows the part again, or forgets the correction.
fn run_action(action: &OutlineAction, store: &AppStore) {
    match action {
        OutlineAction::ShowAgain(id) => store.show_arch_element(id),
        OutlineAction::Forget(id) => store.reset_arch_override(id),
    }
}

/// The button of a curation row: **Show again** or **Forget** (the row itself selects nothing).
fn action_button(action: &OutlineAction, store: &Arc<AppStore>) -> AnyElement {
    let (word, label, icon, id) = match action {
        OutlineAction::ShowAgain(id) => ("show", SHOW_AGAIN_LABEL, IconName::Visibility, id),
        OutlineAction::Forget(id) => ("forget", FORGET_LABEL, IconName::Close, id),
    };
    let store = Arc::clone(store);
    let action = action.clone();
    div()
        .flex_none()
        .child(
            Button::new(
                SharedString::from(format!("arch-outline-{word}-{id}")),
                label,
            )
            .small()
            .ghost()
            .icon(icon)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                run_action(&action, &store);
            }),
        )
        .into_any_element()
}

/// The status chips under the filter (section 6), shown only with a baseline: All, then New,
/// Changed and Removed, each with its status icon, a small square in its status colour and its
/// count. The chosen one is the status filter; choosing it again shows every part.
fn status_row(v: &ArchView, store: &Arc<AppStore>, t: &Theme) -> Option<AnyElement> {
    let chips = status_chips(v);
    if chips.is_empty() {
        return None;
    }
    Some(
        div()
            .id("arch-outline-status")
            .debug_selector(|| "arch-outline-status".to_owned())
            .role(Role::Group)
            .aria_label(STATUS_CHIPS)
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::PX4)
            .mx(space::PX8)
            .mb(space::PX6)
            .children(chips.iter().map(|c| status_chip(c, store, t)))
            .into_any_element(),
    )
}

/// One status chip: a toggle (`.chip-btn` look) whose accessible name is the view model's
/// ("New, 4 parts, show only these").
fn status_chip(c: &StatusChip, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
    let status = c.filter.status();
    let word = status
        .map_or("all", |s| gitaverse_ui_model::architecture::status_word(s))
        .to_lowercase();
    let debug = format!("arch-outline-status-{word}");
    let pressed_debug = format!(
        "arch-outline-status-{word}-{}",
        if c.pressed { "pressed" } else { "off" }
    );
    let store = Arc::clone(store);
    let (filter, pressed) = (c.filter, c.pressed);
    div()
        .id(SharedString::from(format!("arch-outline-status-{word}")))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(c.name.clone())
        .aria_toggled(if c.pressed {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tab_index(0)
        .focus_ring(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(space::PX4)
        .h(gitaverse_ui_theme::metrics::control::SEARCH_HEIGHT)
        .px(space::PX8)
        .rounded(radius::CONTROL)
        .border_1()
        .border_color(t.line)
        .when(c.pressed, |d| d.bg(t.accent_soft))
        .text_size(font::LABEL)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.bg(t.surface))
        .children(status.map(|s| Icon::new(status_glyph(s)).size(icon::SMALL).color(t.text)))
        .children(status.and_then(|s| status_color(t, Some(s))).map(|color| {
            div()
                .flex_none()
                .size(STATUS_SQUARE)
                .rounded(radius::XS)
                .bg(color)
        }))
        .child(c.label.clone())
        .child(
            div()
                .absolute()
                .size_0()
                .debug_selector(move || pressed_debug),
        )
        .on_click(move |_, _, _| {
            store.set_arch_status_filter(if pressed && filter != StatusFilter::All {
                StatusFilter::All
            } else {
                filter
            });
        })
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
        let now = self.app_store(cx).now_ms();
        let rows = self.rows_of(&model, v, now);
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
                    .relative()
                    .child(self.width.probe(cx))
                    .child(eyebrow_heading("arch-outline-heading", OUTLINE, &t))
                    .child(div().flex_1())
                    .child(hide_panel_button(&self.app_store(cx), Panel::Left, &t)),
            )
            .child(filter)
            .children(status_row(v, &self.app_store(cx), &t))
            .child(tree)
            .into_any_element()
    }
}
