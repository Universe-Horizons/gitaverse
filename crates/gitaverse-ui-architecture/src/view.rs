//! [`ArchitectureView`]: the view the window shows while a tab's Architecture is shown
//! (ui-spec.md sections 2 to 8): the outline at the left panel's width (the view's own, closed as
//! Architecture opens: the owner's decision D3 of 2026-12-17), the diagram pane between,
//! Details at the right panel's width; the pane head with the seven tabs, the live region, Since
//! with its menu, Refresh, Save and Export (a group of a fixed width, on a second row when it
//! does not fit beside the tabs, so the head has as many rows for every Since label); the lines
//! of the whole-view states; the thin bar of the diagram tabs; the legend under the canvas,
//! with its Status group on a row of its own (also without a baseline) and its Fairly new
//! group; and the privacy line.
//!
//! This is the shell: GPUI renders it again with every view under it that is notified (a tick
//! of the dots), so it holds only these few elements and embeds the outline, the diagram and
//! Details cached at a definite size. The dots are laid over the diagram's area beside the
//! diagram, never inside it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    AgeStep, ArchMenu, ArchModel, ArchStatus, ArchView, BaselineState, Diagram, FIRST_TIME_TEXT,
    INVALID_TEXT, LegendEntry, LegendGroup, LegendGroupKind, LegendKey, LineSample, NEWER_TEXT,
    NOTHING_FOUND_TEXT, READ_BUTTON, REFRESH_BUTTON, REFRESH_TOOLTIP, REV_FIELD, SAVE_TOOLTIP,
    SINCE_HEADING, STALE_TEXT, SavedFile, Since, SinceMenuItem, Status, StatusFilter, TABS_NAME,
    TRY_AGAIN, Tone, arch_legend, cuts_text, element_name, failed_text, is_canvas, left_out_text,
    motion_chip, motion_on, nothing_found, phase_text, privacy_text, save_label, saved_state,
    since_label, since_menu, since_parts, since_tooltip, status_word, tab_flows,
};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{control, font, frame, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ButtonSize, ChipButton, FocusRing as _, IconButton, MenuItem, Pane, Progress,
    SegButton, SplitPane, Tab, announced, bare_input, card, empty_state, filter_box, labelled,
    menu, menu_separator, menu_title, pane_head, static_text, tab_list, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, theme};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, BoxShadow, Context, Entity, FocusHandle,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Toggled, WeakEntity, Window,
    canvas, deferred, div, point, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{InputEvent, InputState};

use crate::details::ArchDetails;
use crate::diagram::{ArchDiagram, tab_group};
use crate::dots::ArchDots;
use crate::labels::{
    ALL, CUTS_DETAILS, DISMISS, ENVIRONMENT, EXPORT, FLOW_PICKER, LEGEND, MOTION, NOT_AVAILABLE,
    OF, SHOW_REMOVED, STOP, TESTS_AND_DEV,
};
use crate::outline::ArchOutline;
use crate::paint::{alpha, badge, chip, chip_shape, no_blur};
use crate::sizes::{
    AGE_DOT, BAR_HEIGHT, DOT_SAMPLE, GLOW_SWATCH, GLOW_SWATCH_BLUR, HEAD_CONTROLS,
    LEGEND_STATUS_ROW, LINE_SAMPLE, MENU_WIDTH, SAVE_DOT, SINCE_MENU_WIDTH, SINCE_PROGRESS,
    SMALL_CHIP, SMALL_CHIP_ICON, STATE_CARD, STATE_PROGRESS,
};

/// The Architecture view of the active tab.
pub struct ArchitectureView {
    store: Entity<StoreHandle>,
    outline: Entity<ArchOutline>,
    diagram: Entity<ArchDiagram>,
    details: Entity<ArchDetails>,
    dots: Entity<ArchDots>,
    /// The focus of each kind's and each status's legend entry: focusing one lights its parts.
    legend_focus: Vec<(LegendKey, FocusHandle)>,
    /// The Since menu's field for a typed revision (Enter applies it).
    rev: Entity<InputState>,
    /// The room the pane head left the live region in the last frame.
    live_room: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// This view, for the element that measures the live region's room.
    me: WeakEntity<Self>,
    renders: usize,
    _subscriptions: Vec<Subscription>,
}

impl ArchitectureView {
    /// The view over `store`; it renders again whenever the store changes.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let details = cx.new(|cx| ArchDetails::new(store.clone(), cx));
        let details_focus = details.read(cx).focus_handle().clone();
        let diagram = cx.new(|cx| ArchDiagram::new(store.clone(), details_focus, window, cx));
        // Details' "Back to the changes" gives the keyboard back to the canvas.
        let canvas_focus = diagram.read(cx).focus_handle().clone();
        details.update(cx, |d, _| d.set_canvas_focus(canvas_focus));
        let outline = cx.new(|cx| ArchOutline::new(store.clone(), window, cx));
        let dots = cx.new(|cx| ArchDots::new(store.clone(), diagram.clone(), window, cx));
        let rev = cx.new(|cx| InputState::new(window, cx).placeholder(REV_FIELD));
        let mut subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&rev, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().trim().to_owned();
                    if !text.is_empty() {
                        let store = this.app_store(cx);
                        store.set_arch_since(Since::Rev(text));
                        store.close_arch_menu();
                    }
                }
            }),
        ];
        let mut legend_focus = Vec::new();
        let keys = Tone::KINDS
            .into_iter()
            .chain([Tone::Neutral])
            .map(LegendKey::Tone)
            .chain(
                [Status::New, Status::Changed, Status::Removed]
                    .into_iter()
                    .map(LegendKey::Status),
            );
        for key in keys {
            let handle = cx.focus_handle().tab_stop(true);
            subscriptions.push(cx.on_focus(&handle, window, move |this, _, cx| {
                this.app_store(cx).set_arch_legend_hover(Some(key));
            }));
            subscriptions.push(cx.on_blur(&handle, window, move |this, _, cx| {
                let store = this.app_store(cx);
                let ours = store
                    .state()
                    .active_architecture()
                    .is_some_and(|v| v.legend_hover == Some(key));
                if ours {
                    store.set_arch_legend_hover(None);
                }
            }));
            legend_focus.push((key, handle));
        }
        Self {
            store,
            outline,
            diagram,
            details,
            dots,
            legend_focus,
            rev,
            live_room: Rc::new(Cell::new(None)),
            me: cx.weak_entity(),
            renders: 0,
            _subscriptions: subscriptions,
        }
    }

    /// The outline.
    pub fn outline(&self) -> &Entity<ArchOutline> {
        &self.outline
    }

    /// The diagram.
    pub fn diagram(&self) -> &Entity<ArchDiagram> {
        &self.diagram
    }

    /// Details.
    pub fn details(&self) -> &Entity<ArchDetails> {
        &self.details
    }

    /// The dots over the diagram.
    pub fn dots(&self) -> &Entity<ArchDots> {
        &self.dots
    }

    /// How many times the shell rendered.
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// How many times the outline rendered.
    pub fn outline_renders(&self, cx: &App) -> usize {
        self.outline.read(cx).renders()
    }

    /// How many times the diagram rendered.
    pub fn diagram_renders(&self, cx: &App) -> usize {
        self.diagram.read(cx).renders()
    }

    /// How many times Details rendered.
    pub fn details_renders(&self, cx: &App) -> usize {
        self.details.read(cx).renders()
    }

    /// How many times the dots rendered.
    pub fn dots_renders(&self, cx: &App) -> usize {
        self.dots.read(cx).renders()
    }

    /// How many times the diagram built its links' paths.
    pub fn paths_built(&self, cx: &App) -> usize {
        self.diagram.read(cx).paths_built()
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    // ------------------------------------------------------------------ the pane head

    fn head(
        &self,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        // Neither the tabs nor the controls are ever cut: each wraps within the head when the
        // head is narrower than it.
        let tabs = tab_list("arch-tabs", TABS_NAME)
            .debug_selector(|| "arch-tabs".to_owned())
            .flex_wrap()
            .max_w_full()
            .children(Diagram::ALL.map(|d| {
                let store = Arc::clone(store);
                Tab::new(
                    SharedString::from(format!("arch-tab-{}", d.name())),
                    d.label(),
                )
                .active(v.diagram == d)
                .on_click(move |_, _, _| store.set_arch_diagram(d))
            }));
        let refresh = {
            let store = Arc::clone(store);
            IconButton::new("arch-refresh", IconName::Sync, REFRESH_TOOLTIP)
                .title(REFRESH_TOOLTIP)
                .on_click(move |_, _, _| store.refresh_architecture())
        };
        let label = save_label(saved_state(v));
        let save = {
            let store = Arc::clone(store);
            Button::new("arch-save", label.text)
                .small()
                .disabled(!label.enabled)
                .title(SAVE_TOOLTIP)
                .on_click(move |_, _, _| store.save_architecture())
        };
        let dot = label.dot.then(|| {
            div().debug_selector(|| "arch-save-dot".to_owned()).child(
                Icon::new(IconName::FiberManualRecord)
                    .size(SAVE_DOT)
                    .color(t.warn)
                    .fill(true),
            )
        });
        let export = {
            let store = Arc::clone(store);
            Button::new("arch-export", EXPORT)
                .small()
                .icon(IconName::Download)
                .disabled(v.model.is_none())
                .on_click(move |_, _, _| store.open_arch_export())
        };
        // The controls stay together at a fixed width, so the head has as many rows for every
        // Since label: when they do not fit beside the tabs they go onto a second row, at its
        // right end; the live region gives way first. Inside, the Since button takes the room
        // the others leave.
        let controls = div()
            .id("arch-head-controls")
            .debug_selector(|| "arch-head-controls".to_owned())
            .flex()
            .flex_none()
            .justify_end()
            .items_center()
            .gap(space::PX8)
            .w(HEAD_CONTROLS)
            .max_w_full()
            .ml_auto()
            .child(self.since_control(v, store, t, window, cx))
            .child(refresh)
            .children(dot)
            .child(save)
            .child(export);
        pane_head(t)
            .id("arch-head")
            .debug_selector(|| "arch-head".to_owned())
            .flex_wrap()
            .h_auto()
            .min_h(frame::PANE_HEAD)
            .py(space::PX4)
            .gap_x(space::PX8)
            .gap_y(space::PX4)
            .child(tabs)
            .child(self.live_slot(v, t, window))
            .child(controls)
            .into_any_element()
    }

    /// The room the pane head leaves the live region, beside the tabs: the region keeps its id,
    /// role, name and live setting at every width, and draws its sentence only when it fits
    /// whole in the room this slot had in the last frame (measured as the diagram measures its
    /// canvas); otherwise it stays there for screen readers alone (the owner's decision D8 of
    /// 2026-12-17).
    fn live_slot(&self, v: &ArchView, t: &Theme, window: &Window) -> AnyElement {
        let room = self.live_room.get().map(|b| b.size.width);
        let fits = room.is_some_and(|room| text_width(&v.announce, font::SMALL, window) <= room);
        let cell = Rc::clone(&self.live_room);
        let view: WeakEntity<Self> = self.me.clone();
        let measure = canvas(
            move |bounds, _window, cx| {
                if cell.get() != Some(bounds) {
                    cell.set(Some(bounds));
                    let view = view.clone();
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .debug_selector(|| "arch-live-slot".to_owned())
            .relative()
            .flex_1()
            .min_w_0()
            .child(measure)
            .child(live_region(v, t, fits))
            .into_any_element()
    }

    /// The Since button (ui-spec.md section 8): its label says the choice and how much changed,
    /// a small progress bar beside it while the baseline is read, and its menu. It takes the
    /// room the other controls leave: the choice ([`since_parts`]'s head) is cut with an
    /// ellipsis when it must be, what it found (the tail) never is.
    fn since_control(
        &self,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let label = since_label(v);
        let (head, tail) = since_parts(v);
        let open = v.menu == Some(ArchMenu::Since);
        let toggle = Arc::clone(store);
        // The button counts the whole model and says so beside what this diagram shows (the
        // owner's decision D6 of 2026-12-17): a tooltip while it shows a count.
        let tip = since_tooltip(v);
        let button = since_button(&label, head, tail, t)
            .when_some(tip, |d, tip| {
                let marker = format!("arch-since-tooltip:{tip}");
                d.child(div().debug_selector(move || marker).absolute().size_0())
                    .tooltip(tooltip(tip))
            })
            .on_click(move |_, _, _| {
                if open {
                    toggle.close_arch_menu();
                } else {
                    toggle.open_arch_menu(ArchMenu::Since);
                }
            });
        let loading = (v.baseline == BaselineState::Loading).then(|| {
            div()
                .debug_selector(|| "arch-since-progress".to_owned())
                .flex_none()
                .child(Progress::new("arch-since-progress", None, SINCE_PROGRESS))
        });
        let list = open.then(|| {
            deferred(
                div()
                    .absolute()
                    .top(control::BUTTON_HEIGHT + space::PX4)
                    .right_0()
                    .child(self.since_list(v, store, t, window, cx)),
            )
            .with_priority(1)
        });
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .justify_end()
            .items_center()
            .gap(space::PX6)
            .child(button)
            .children(loading)
            .child(
                div()
                    .absolute()
                    .size_0()
                    .debug_selector(move || format!("arch-since-label:{label}")),
            )
            .children(list)
            .into_any_element()
    }

    /// The Since menu: the entries of `since_menu`, the field for a typed revision and Nothing.
    fn since_list(
        &self,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let close = Arc::clone(store);
        let items = since_menu(v)
            .into_iter()
            .enumerate()
            .map(|(i, item)| match item {
                SinceMenuItem::Choice(c) => {
                    let id = SharedString::from(format!("arch-since-{}", since_key(&c.since)));
                    let mut entry = MenuItem::new(id, c.label.clone()).checked(c.chosen);
                    if let Some(detail) = c.detail {
                        entry = entry.hint(detail);
                    }
                    if c.available {
                        let store = Arc::clone(store);
                        let since = c.since.clone();
                        entry = entry.on_click(move |_, _, _| {
                            store.set_arch_since(since.clone());
                            store.close_arch_menu();
                        });
                    } else {
                        entry = entry.hint(NOT_AVAILABLE).disabled(true);
                    }
                    entry.into_any_element()
                }
                SinceMenuItem::Separator => {
                    menu_separator(SharedString::from(format!("arch-since-sep-{i}")), t)
                        .into_any_element()
                }
                SinceMenuItem::Heading(h) => menu_title(h, t).into_any_element(),
                SinceMenuItem::Field { label, .. } => filter_box(IconName::Sell, t)
                    .debug_selector(|| "arch-since-rev".to_owned())
                    .mx(space::PX4)
                    .my(space::PX2)
                    .child(bare_input(&self.rev, label, t, window, cx))
                    .into_any_element(),
            });
        menu("arch-since-menu", SINCE_HEADING, t)
            .debug_selector(|| "arch-since-menu".to_owned())
            .w(SINCE_MENU_WIDTH)
            .on_mouse_down_out(move |_, _, _| close.close_arch_menu())
            .child(menu_title(SINCE_HEADING, t))
            .children(items)
            .into_any_element()
    }

    // ------------------------------------------------------------------ lines under the head

    fn lines(v: &ArchView, model: &ArchModel, store: &Arc<AppStore>, t: &Theme) -> Vec<AnyElement> {
        let line = |id: &'static str, text: String, color: gpui::Rgba| {
            let debug = format!("{id}:{text}");
            div()
                .debug_selector(move || debug)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX8)
                .px(space::PX12)
                .py(space::PX4)
                .border_b_1()
                .border_color(t.line)
                .bg(t.panel)
                .text_size(font::SMALL)
                .child(Icon::new(IconName::Warning).size(icon::SMALL).color(color))
                .child(static_text(id, text).flex_1().min_w_0().text_color(t.text))
        };
        let mut out = Vec::new();
        match &v.status {
            ArchStatus::Loading { phase, files } => {
                let stop = Arc::clone(store);
                out.push(
                    line("arch-reading-line", phase_text(*phase, *files), t.muted)
                        .child(Progress::new(
                            "arch-reading-progress",
                            None,
                            STATE_PROGRESS / 2.0,
                        ))
                        .child(
                            Button::new("arch-stop-line", STOP)
                                .link()
                                .small()
                                .on_click(move |_, _, _| stop.stop_architecture()),
                        )
                        .into_any_element(),
                );
            }
            ArchStatus::Failed(reason) => {
                let retry = Arc::clone(store);
                out.push(
                    line("arch-failed-line", failed_text(reason), t.del)
                        .child(
                            Button::new("arch-retry-line", TRY_AGAIN)
                                .link()
                                .small()
                                .on_click(move |_, _, _| retry.refresh_architecture()),
                        )
                        .into_any_element(),
                );
            }
            ArchStatus::Idle | ArchStatus::Ready => {}
        }
        if v.stale {
            let refresh = Arc::clone(store);
            out.push(
                line("arch-stale", STALE_TEXT.to_owned(), t.warn)
                    .child(
                        Button::new("arch-stale-refresh", REFRESH_BUTTON)
                            .link()
                            .small()
                            .on_click(move |_, _, _| refresh.refresh_architecture()),
                    )
                    .into_any_element(),
            );
        }
        if let Some(text) = cuts_text(model).filter(|_| !v.cuts_dismissed) {
            let (go, dismiss) = (Arc::clone(store), Arc::clone(store));
            out.push(
                line("arch-cuts", text, t.warn)
                    .child(
                        Button::new("arch-cuts-details", CUTS_DETAILS)
                            .link()
                            .small()
                            .on_click(move |_, _, _| go.set_arch_diagram(Diagram::Overview)),
                    )
                    .child(
                        IconButton::new("arch-cuts-dismiss", IconName::Close, DISMISS)
                            .title(DISMISS)
                            .on_click(move |_, _, _| dismiss.dismiss_arch_cuts()),
                    )
                    .into_any_element(),
            );
        }
        match v.saved_file {
            SavedFile::Newer => {
                out.push(line("arch-newer", NEWER_TEXT.to_owned(), t.warn).into_any_element());
            }
            SavedFile::Invalid => {
                out.push(line("arch-invalid", INVALID_TEXT.to_owned(), t.warn).into_any_element());
            }
            SavedFile::Missing | SavedFile::Present => {}
        }
        out
    }

    // ------------------------------------------------------------------ the thin bar

    fn bar(
        s: &AppState,
        v: &ArchView,
        model: &ArchModel,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> AnyElement {
        let chip_state = motion_chip(s, v);
        let motion = {
            let store = Arc::clone(store);
            let on = chip_state.on;
            let enabled = chip_state.enabled;
            // Off and disabled when the system asks for reduced motion (ui-spec.md section 5).
            ChipButton::new("arch-motion", MOTION)
                .on(on)
                .disabled(!enabled)
                .title(chip_state.tooltip)
                .on_click(move |_, _, _| {
                    if enabled {
                        store.set_arch_motion(!on);
                    }
                })
        };
        let extra: Option<AnyElement> = match v.diagram {
            Diagram::Containers if !model.environments.is_empty() => {
                let all = Arc::clone(store);
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::PX6)
                        .child(
                            div()
                                .text_size(font::SMALL)
                                .text_color(t.muted)
                                .child(ENVIRONMENT),
                        )
                        .child(
                            gitaverse_ui_theme::widgets::Seg::new("arch-env", ENVIRONMENT)
                                .child(
                                    SegButton::new("arch-env-all", ALL)
                                        .on(v.environment.is_none())
                                        .on_click(move |_, _, _| all.set_arch_environment(None)),
                                )
                                .children(model.environments.iter().map(|e| {
                                    let store = Arc::clone(store);
                                    let id = e.id.clone();
                                    SegButton::new(
                                        SharedString::from(format!("arch-env-{}", e.name)),
                                        e.name.to_string(),
                                    )
                                    .on(v.environment.as_ref() == Some(&e.id))
                                    .on_click(
                                        move |_, _, _| {
                                            store.set_arch_environment(Some(id.clone()));
                                        },
                                    )
                                })),
                        )
                        .into_any_element(),
                )
            }
            Diagram::Components => Some(Self::components_bar(v, model, store, t)),
            Diagram::Flows => Self::flow_picker(v, model, store),
            _ => None,
        };
        div()
            .id("arch-bar")
            .debug_selector(|| "arch-bar".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX10)
            .h(BAR_HEIGHT)
            .px(space::PX12)
            .border_b_1()
            .border_color(t.line)
            .bg(t.panel)
            .children(extra)
            .child(div().flex_1())
            .child(motion)
            .into_any_element()
    }

    /// The Flows bar: the flow picker (ui-spec.md section 10), a segment per flow of the tab
    /// in the picker's order, when there is more than one.
    fn flow_picker(v: &ArchView, model: &ArchModel, store: &Arc<AppStore>) -> Option<AnyElement> {
        let flows = tab_flows(model);
        if flows.len() < 2 {
            return None;
        }
        Some(
            gitaverse_ui_theme::widgets::Seg::new("arch-flow-picker", FLOW_PICKER)
                .children(flows.iter().enumerate().map(|(i, f)| {
                    let store = Arc::clone(store);
                    SegButton::new(
                        SharedString::from(format!("arch-flow-pick-{i}")),
                        f.title.to_string(),
                    )
                    .on(v.flows.flow == i)
                    .on_click(move |_, _, _| store.set_arch_flow(i))
                }))
                .into_any_element(),
        )
    }

    /// The Components bar: the Of menu and the "Tests and dev dependencies" chip.
    fn components_bar(
        v: &ArchView,
        model: &ArchModel,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> AnyElement {
        let of_name = v
            .focus_container
            .as_ref()
            .map_or_else(|| ALL.to_owned(), |id| element_name(model, id));
        let open = Arc::clone(store);
        let menu_open = v.menu == Some(ArchMenu::Of);
        let of = Button::new("arch-of", format!("{OF}: {of_name}"))
            .small()
            .ghost()
            .icon(IconName::ExpandMore)
            .on_click(move |_, _, _| {
                if menu_open {
                    open.close_arch_menu();
                } else {
                    open.open_arch_menu(ArchMenu::Of);
                }
            });
        let list = menu_open.then(|| {
            let close = Arc::clone(store);
            let all = Arc::clone(store);
            // The containers whose components are drawn: those a component belongs to.
            let containers = model.containers.iter().filter(|c| {
                model
                    .components
                    .iter()
                    .any(|m| m.containers.contains(&c.id))
            });
            deferred(
                div().absolute().top(BAR_HEIGHT).left_0().child(
                    menu("arch-of-menu", OF, t)
                        .debug_selector(|| "arch-of-menu".to_owned())
                        .w(MENU_WIDTH)
                        .on_mouse_down_out(move |_, _, _| close.close_arch_menu())
                        .child(
                            MenuItem::new("arch-of-all", ALL)
                                .checked(v.focus_container.is_none())
                                .on_click(move |_, _, _| all.set_arch_focus_container(None)),
                        )
                        .children(containers.map(|c| {
                            let store = Arc::clone(store);
                            let id = c.id.clone();
                            MenuItem::new(
                                SharedString::from(format!("arch-of-{}", c.id)),
                                c.name.to_string(),
                            )
                            .checked(v.focus_container.as_ref() == Some(&c.id))
                            .on_click(move |_, _, _| {
                                store.set_arch_focus_container(Some(id.clone()));
                            })
                        })),
                ),
            )
            .with_priority(1)
        });
        let dev = {
            let store = Arc::clone(store);
            let on = v.show_dev;
            ChipButton::new("arch-tests-dev", TESTS_AND_DEV)
                .on(on)
                .on_click(move |_, _, _| store.set_arch_show_dev(!on))
        };
        div()
            .flex()
            .items_center()
            .gap(space::PX10)
            .child(div().relative().child(of).children(list))
            .child(dev)
            .into_any_element()
    }

    // ------------------------------------------------------------------ the legend

    fn legend_strip(
        &self,
        s: &AppState,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> Option<AnyElement> {
        let layout = v.layout.as_ref()?;
        let toggle = {
            let store = Arc::clone(store);
            Button::new("arch-legend-toggle", LEGEND)
                .small()
                .ghost()
                .icon(if v.legend_open {
                    IconName::ExpandMore
                } else {
                    IconName::ChevronRight
                })
                .on_click(move |_, _, _| store.toggle_arch_legend())
        };
        let groups = if v.legend_open {
            arch_legend(v, layout, motion_on(s, v)).groups
        } else {
            Vec::new()
        };
        Some(
            div()
                .id("arch-legend")
                .debug_selector(|| "arch-legend".to_owned())
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(space::PX12)
                .px(space::PX12)
                .py(space::PX6)
                .border_t_1()
                .border_color(t.line)
                .bg(t.panel)
                .child(toggle)
                .children(groups.iter().map(|g| self.legend_group(g, v, store, t)))
                .into_any_element(),
        )
    }

    fn legend_group(
        &self,
        g: &LegendGroup,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> AnyElement {
        let entries: Vec<AnyElement> = match g.kind {
            LegendGroupKind::Kinds | LegendGroupKind::Layers => g
                .entries
                .iter()
                .filter_map(|e| {
                    let tone = e.tone?;
                    // An actor's chip is round; in Components the same colour is a layer.
                    let round = g.kind == LegendGroupKind::Kinds && tone == Tone::Actor;
                    Some(self.legend_kind(e, tone, round, v, store, t))
                })
                .collect(),
            LegendGroupKind::Status => g
                .entries
                .iter()
                .filter_map(|e| match e.key {
                    Some(LegendKey::Status(status)) => {
                        Some(self.legend_status(e, status, store, t))
                    }
                    _ => None,
                })
                .chain(g.removed_shown.map(|shown| {
                    let store = Arc::clone(store);
                    ChipButton::new("arch-show-removed", SHOW_REMOVED)
                        .on(shown)
                        .on_click(move |_, _, _| store.set_arch_show_removed(!shown))
                        .into_any_element()
                }))
                .collect(),
            LegendGroupKind::Age => legend_ages(g, t),
            LegendGroupKind::Lines => g
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| match e.sample {
                    Some(sample) => legend_line(g.title, i, e, sample, t),
                    None => static_text(
                        SharedString::from(format!("arch-legend-{}-{i}", g.title)),
                        e.label.clone(),
                    )
                    .into_any_element(),
                })
                .collect(),
        };
        let heading = g.heading.clone();
        let debug = format!("arch-legend-group-{}", g.title);
        // The Status group takes a whole row of the strip, as high with its entries as with
        // the sentence that says why it has none: the legend keeps its height when Since
        // changes.
        let status_row = g.kind == LegendGroupKind::Status;
        div()
            .id(SharedString::from(format!("arch-legend-group-{}", g.title)))
            .debug_selector(move || debug)
            .role(Role::Group)
            .aria_label(heading.clone())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::PX4)
            .when(status_row, |d| d.w_full().min_h(LEGEND_STATUS_ROW))
            .child(
                div()
                    .debug_selector({
                        let heading = heading.clone();
                        move || format!("arch-legend-heading:{heading}")
                    })
                    .text_size(font::CAPTION)
                    .font_weight(font::SEMIBOLD)
                    .text_color(t.muted)
                    .mr(space::PX2)
                    .child(heading.to_uppercase()),
            )
            .children(entries)
            .children(g.note.map(|note| {
                let debug = format!("arch-legend-{}-note", g.title);
                static_text(
                    SharedString::from(format!("arch-legend-{}-note", g.title)),
                    note,
                )
                .debug_selector(move || debug)
                .text_size(font::CAPTION)
                .text_color(t.muted)
            }))
            .into_any_element()
    }

    /// The focus handle of the legend entry `key`.
    fn legend_focus_of(&self, key: LegendKey) -> Option<FocusHandle> {
        self.legend_focus
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, h)| h.clone())
    }

    /// A status's entry (section 5.5): its badge and its count; hover and focus light the
    /// parts of that status, a click makes it the status filter (and a second click clears it).
    fn legend_status(
        &self,
        e: &LegendEntry,
        status: Status,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> AnyElement {
        let key = LegendKey::Status(status);
        let word = status_word(status).to_lowercase();
        let count = e.count.unwrap_or(0);
        let debug = format!("arch-legend-status-{word}");
        let marks = [
            format!("arch-legend-status-{word}-{count}"),
            format!(
                "arch-legend-status-{word}-{}",
                if e.pressed { "pressed" } else { "off" }
            ),
        ];
        let (hover, click) = (Arc::clone(store), Arc::clone(store));
        let pressed = e.pressed;
        div()
            .id(SharedString::from(format!("arch-legend-status-{word}")))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(e.name.clone())
            .aria_toggled(if pressed {
                Toggled::True
            } else {
                Toggled::False
            })
            .when_some(self.legend_focus_of(key), |d, f| d.track_focus(&f))
            .flex()
            .items_center()
            .gap(space::PX4)
            .h(SMALL_CHIP + space::PX6)
            .px(space::PX4)
            .rounded(radius::ROW)
            .cursor_pointer()
            .when(pressed, |d| d.bg(t.accent_soft))
            .hover(|s| s.bg(t.surface))
            .focus_visible(|s| s.shadow(gitaverse_ui_theme::widgets::focus_ring_shadows(t)))
            .children(badge(Some(status), 1.0, true, t))
            .child(
                div()
                    .font_family(gitaverse_ui_theme::fonts::MONO)
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(count.to_string()),
            )
            .children(
                marks
                    .into_iter()
                    .map(|m| div().absolute().size_0().debug_selector(move || m)),
            )
            .on_hover(move |hovered: &bool, _, _| {
                if *hovered {
                    hover.set_arch_legend_hover(Some(key));
                } else {
                    let ours = hover
                        .state()
                        .active_architecture()
                        .is_some_and(|v| v.legend_hover == Some(key));
                    if ours {
                        hover.set_arch_legend_hover(None);
                    }
                }
            })
            .on_click(move |_, _, _| {
                click.set_arch_status_filter(if pressed {
                    StatusFilter::All
                } else {
                    StatusFilter::of(status)
                });
            })
            .into_any_element()
    }

    /// A kind's (or a layer's) entry: a button whose hover and focus light its parts.
    fn legend_kind(
        &self,
        e: &LegendEntry,
        tone: Tone,
        round: bool,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
    ) -> AnyElement {
        let key = e.key.unwrap_or(LegendKey::Tone(tone));
        let pressed = v.legend_hover == Some(key);
        let hover = Arc::clone(store);
        let debug = format!("arch-legend-{}", tone.name());
        let focus = self.legend_focus_of(LegendKey::Tone(tone));
        div()
            .id(SharedString::from(format!("arch-legend-{}", tone.name())))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(e.name.clone())
            .aria_toggled(if pressed {
                Toggled::True
            } else {
                Toggled::False
            })
            .when_some(focus, |d, f| d.track_focus(&f))
            .flex()
            .items_center()
            .gap(space::PX4)
            .h(SMALL_CHIP + space::PX6)
            .pl(space::PX4)
            .pr(space::PX6)
            .rounded(radius::ROW)
            .cursor_pointer()
            .when(pressed, |d| d.bg(t.surface))
            .hover(|s| s.bg(t.surface))
            .focus_visible(|s| s.shadow(gitaverse_ui_theme::widgets::focus_ring_shadows(t)))
            .child({
                let debug = format!("arch-legend-{}-chip-{}", tone.name(), chip_shape(round));
                chip(
                    t.arch_color(tone),
                    e.icon.unwrap_or("widgets"),
                    SMALL_CHIP,
                    SMALL_CHIP_ICON,
                    round,
                    t,
                )
                .debug_selector(move || debug)
            })
            .child(div().text_size(font::LABEL).child(e.label.clone()))
            .children(e.count.map(|n| {
                div()
                    .font_family(gitaverse_ui_theme::fonts::MONO)
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(n.to_string())
            }))
            .on_hover(move |hovered: &bool, _, _| {
                if *hovered {
                    hover.set_arch_legend_hover(Some(key));
                } else {
                    let ours = hover
                        .state()
                        .active_architecture()
                        .is_some_and(|v| v.legend_hover == Some(key));
                    if ours {
                        hover.set_arch_legend_hover(None);
                    }
                }
            })
            .into_any_element()
    }

    // ------------------------------------------------------------------ whole-view states

    fn state_card(v: &ArchView, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
        let body: AnyElement = match &v.status {
            ArchStatus::Loading { phase, files } => {
                let stop = Arc::clone(store);
                let text = phase_text(*phase, *files);
                card(t)
                    .id("arch-reading")
                    .debug_selector(|| "arch-reading".to_owned())
                    .w(STATE_CARD)
                    .items_center()
                    .child(announced(
                        static_text("arch-phase", text.clone())
                            .role(Role::Status)
                            .debug_selector(move || format!("arch-phase:{text}"))
                            .text_size(font::BODY),
                        false,
                    ))
                    .child(Progress::new("arch-progress", None, STATE_PROGRESS))
                    .child(
                        Button::new("arch-stop", STOP)
                            .small()
                            .on_click(move |_, _, _| stop.stop_architecture()),
                    )
                    .into_any_element()
            }
            ArchStatus::Failed(reason) => {
                let retry = Arc::clone(store);
                let text = failed_text(reason);
                card(t)
                    .id("arch-failed")
                    .debug_selector(|| "arch-failed".to_owned())
                    .w(STATE_CARD)
                    .border_color(t.del)
                    .child(announced(
                        static_text("arch-failed-text", text.clone())
                            .role(Role::Alert)
                            .debug_selector(move || format!("arch-failed-text:{text}"))
                            .text_size(font::BODY)
                            .text_color(t.del),
                        true,
                    ))
                    .child(
                        Button::new("arch-retry", TRY_AGAIN)
                            .small()
                            .primary()
                            .on_click(move |_, _, _| retry.refresh_architecture()),
                    )
                    .into_any_element()
            }
            ArchStatus::Idle | ArchStatus::Ready => {
                let read = Arc::clone(store);
                card(t)
                    .id("arch-first")
                    .debug_selector(|| "arch-first".to_owned())
                    .w(STATE_CARD)
                    .child(static_text("arch-first-text", FIRST_TIME_TEXT).text_size(font::BODY))
                    .child(
                        Button::new("arch-read", READ_BUTTON)
                            .primary()
                            .on_click(move |_, _, _| read.refresh_architecture()),
                    )
                    .into_any_element()
            }
        };
        empty_state(t).size_full().child(body).into_any_element()
    }
}

/// The live region of the pane head: the latest announcement (a `Status`, an `Alert` for an
/// error).
/// The Since button: a small Ghost button built here from the theme's tokens (the theme's
/// `Button` holds one text, and this one holds two): the History icon, the choice cut with an
/// ellipsis when the button is narrow, and what it found, never cut. Its accessible name is the
/// whole `label`; its id, role, focus ring and click are a button's.
fn since_button(label: &str, head: String, tail: String, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let (height, padding, corner, text_size) = ButtonSize::Small.metrics();
    let line2 = t.line2;
    let muted = t.muted;
    div()
        .id("arch-since")
        .debug_selector(|| "button-arch-since".to_owned())
        .role(Role::Button)
        .aria_label(SharedString::from(label.to_owned()))
        .flex()
        .flex_initial()
        .min_w_0()
        .items_center()
        .gap(control::BUTTON_GAP)
        .h(height)
        .px(padding)
        .rounded(corner)
        .border_1()
        .border_color(line2)
        .hover(move |s| s.border_color(muted))
        .text_color(t.text)
        .text_size(text_size)
        .whitespace_nowrap()
        .tab_index(0)
        .focus_ring(t)
        .cursor_pointer()
        .child(
            Icon::new(IconName::History)
                .size(icon::BUTTON)
                .color(t.text),
        )
        // The two texts read as one label: no gap between them (the tail brings its own space).
        .child(
            div()
                .flex()
                .flex_initial()
                .min_w_0()
                .items_center()
                .child(
                    div()
                        .debug_selector(|| "arch-since-head".to_owned())
                        .flex_initial()
                        .min_w_0()
                        .truncate()
                        .child(head),
                )
                .when(!tail.is_empty(), |d| {
                    d.child(
                        div()
                            .debug_selector(|| "arch-since-tail".to_owned())
                            .flex_none()
                            .child(tail),
                    )
                }),
        )
}

/// The live region of the pane head: the latest announcement (a `Status`, an `Alert` for an
/// error), its sentence drawn when `drawn` (it fits whole), else there for screen readers alone.
/// A marker says which (`arch-live-drawn`, `arch-live-hidden`).
fn live_region(v: &ArchView, t: &Theme, drawn: bool) -> impl IntoElement {
    let text = v.announce.clone();
    let error = v.announce_error;
    let debug = format!("arch-live:{text}");
    let marker = if drawn {
        "arch-live-drawn"
    } else {
        "arch-live-hidden"
    };
    let node = labelled("arch-live", text.clone())
        .debug_selector(move || debug)
        .role(if error { Role::Alert } else { Role::Status })
        .min_w_0()
        .truncate()
        .text_size(font::SMALL)
        .text_color(if error { t.del } else { t.muted })
        .child(
            div()
                .debug_selector(move || marker.to_owned())
                .absolute()
                .size_0(),
        )
        .when(drawn, |d| d.child(text));
    announced(node, error)
}

/// The width of `text` in the window's font at `size`, as the window's text system shapes it.
pub(crate) fn text_width(text: &str, size: Pixels, window: &Window) -> Pixels {
    let text = SharedString::from(text.replace('\n', " "));
    let run = window.text_style().to_run(text.len());
    window
        .text_system()
        .shape_line(text, size, &[run], None)
        .width
}

/// A line sample of the legend: static text a screen reader reaches.
fn legend_line(
    group: &str,
    i: usize,
    e: &LegendEntry,
    sample: LineSample,
    t: &Theme,
) -> AnyElement {
    let glyph: AnyElement = match sample {
        LineSample::Solid => div()
            .w(LINE_SAMPLE)
            .h_0()
            .border_t_1()
            .border_color(t.muted)
            .into_any_element(),
        LineSample::Dashed => div()
            .w(LINE_SAMPLE)
            .h_0()
            .border_t_1()
            .border_dashed()
            .border_color(t.muted)
            .into_any_element(),
        LineSample::Dot => div()
            .size(DOT_SAMPLE)
            .rounded_full()
            .bg(t.muted)
            .into_any_element(),
        LineSample::Arrow => Icon::new(IconName::ArrowForward)
            .size(icon::SMALL)
            .color(t.muted)
            .into_any_element(),
    };
    let debug = format!("arch-legend-line-{}", e.label);
    labelled(
        SharedString::from(format!("arch-legend-{group}-{i}")),
        e.name.clone(),
    )
    .debug_selector(move || debug)
    .flex()
    .items_center()
    .gap(space::PX6)
    .px(space::PX4)
    .text_size(font::LABEL)
    .child(glyph)
    .child(e.label.clone())
    .into_any_element()
}

/// The "Fairly new" group's entries (section 5.5): a glow swatch per step, the glow in `add` at
/// the step's strength; in the high-contrast theme, which blurs nothing, one entry: the dot and
/// the last step's words. Static text a screen reader reaches.
fn legend_ages(g: &LegendGroup, t: &Theme) -> Vec<AnyElement> {
    let entry = |e: &LegendEntry, step: AgeStep, sample: AnyElement| {
        let debug = format!("arch-legend-age-{}", step.word());
        labelled(
            SharedString::from(format!("arch-legend-age-{}", step.word())),
            e.name.clone(),
        )
        .debug_selector(move || debug)
        .flex()
        .items_center()
        .gap(space::PX6)
        .px(space::PX4)
        .text_size(font::LABEL)
        .child(sample)
        .child(e.label.clone())
        .into_any_element()
    };
    if no_blur(t) {
        return g
            .entries
            .iter()
            .filter_map(|e| e.step.map(|s| (e, s)))
            .next_back()
            .map(|(e, step)| {
                let dot = div()
                    .debug_selector(|| "arch-legend-age-dot".to_owned())
                    .flex_none()
                    .size(AGE_DOT)
                    .rounded_full()
                    .bg(t.add)
                    .into_any_element();
                entry(e, step, dot)
            })
            .into_iter()
            .collect();
    }
    g.entries
        .iter()
        .filter_map(|e| {
            let step = e.step?;
            let swatch = div()
                .debug_selector(move || format!("arch-legend-glow-{:.2}", step.glow()))
                .flex_none()
                .size(GLOW_SWATCH)
                .rounded(radius::XS)
                .border_1()
                .border_color(t.line2)
                .bg(t.raised)
                .shadow(vec![BoxShadow {
                    color: alpha(t.add, step.glow()),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: GLOW_SWATCH_BLUR,
                    spread_radius: px(1.0),
                    inset: false,
                }])
                .into_any_element();
            Some(entry(e, step, swatch))
        })
        .collect()
}

/// The id a Since choice's menu entry carries: `saved`, `last-commit`, `commits-10`, `days-7`,
/// `tag-v1.2.0`, `rev-<text>`, `nothing`.
fn since_key(since: &Since) -> String {
    match since {
        Since::Auto => "auto".to_owned(),
        Since::Nothing => "nothing".to_owned(),
        Since::Saved => "saved".to_owned(),
        Since::LastCommit => "last-commit".to_owned(),
        Since::CommitsAgo(n) => format!("commits-{n}"),
        Since::DaysAgo(n) => format!("days-{n}"),
        Since::Tag(t) => format!("tag-{t}"),
        Since::Rev(r) => format!("rev-{r}"),
    }
}

impl Render for ArchitectureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders += 1;
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let store = self.app_store(cx);
        let root = div()
            .id("architecture")
            .debug_selector(|| "architecture".to_owned())
            .tab_group()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .text_color(t.text);
        let Some(v) = s.active_architecture().filter(|v| v.shown) else {
            return root.into_any_element();
        };
        let Some(model) = v.model.clone() else {
            return root
                .child(div().flex().child(live_region(v, &t, true)).px(space::PX12))
                .child(Self::state_card(v, &store, &t))
                .into_any_element();
        };
        if nothing_found(&model) {
            return root
                .child(
                    empty_state(&t).size_full().child(
                        card(&t)
                            .id("arch-nothing")
                            .debug_selector(|| "arch-nothing".to_owned())
                            .w(STATE_CARD)
                            .child(static_text("arch-nothing-text", NOTHING_FOUND_TEXT)),
                    ),
                )
                .into_any_element();
        }
        let canvas = is_canvas(v.diagram);
        // The Flows tab has the thin bar (the flow picker, Motion) and the dots of its sequence.
        let flows = v.diagram == Diagram::Flows;
        let cached = || StyleRefinement::default().size_full();
        let area = div()
            .id("arch-area")
            .debug_selector(|| "arch-area".to_owned())
            .relative()
            .flex_1()
            .min_h_0()
            .child(self.diagram.clone().cached(cached()))
            .when(canvas || flows, |d| d.child(self.dots.clone()));
        let left_out = v
            .layout
            .as_deref()
            .filter(|_| canvas)
            .and_then(left_out_text)
            .map(|text| {
                let debug = format!("arch-left-out:{text}");
                static_text("arch-left-out", text)
                    .debug_selector(move || debug)
                    .flex_none()
                    .px(space::PX12)
                    .py(space::PX4)
                    .border_t_1()
                    .border_color(t.line)
                    .bg(t.panel)
                    .text_size(font::SMALL)
                    .text_color(t.warn)
            });
        let legend = canvas
            .then(|| self.legend_strip(&s, v, &store, &t))
            .flatten();
        let privacy_line = privacy_text(v);
        let privacy_selector = format!("arch-privacy:{privacy_line}");
        let privacy = static_text("arch-privacy", privacy_line)
            .debug_selector(move || privacy_selector)
            .flex_none()
            .px(space::PX12)
            .py(space::PX6)
            .border_t_1()
            .border_color(t.line)
            .bg(t.panel)
            .text_size(font::LABEL)
            .text_color(t.muted);
        let centre = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                tab_group(0)
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(self.head(v, &store, &t, window, cx))
                    .children(Self::lines(v, &model, &store, &t))
                    .when(canvas || flows, |d| {
                        d.child(Self::bar(&s, v, &model, &store, &t))
                    }),
            )
            .child(area)
            .children(left_out)
            .children(legend.map(|l| tab_group(2).flex_none().child(l)))
            .child(privacy);
        let mut split = SplitPane::new("arch-split", centre);
        // The outline is the view's own (closed as Architecture opens, Ctrl+J opens it: the
        // owner's decision D3 of 2026-12-17); the repository's left panel is left alone.
        if v.outline_open {
            split = split.start(Pane::new(
                &store,
                Panel::Left,
                tab_group(4)
                    .size_full()
                    .child(self.outline.clone().cached(cached())),
            ));
        }
        if s.right_open {
            split = split.end(Pane::new(
                &store,
                Panel::Right,
                tab_group(5)
                    .size_full()
                    .child(self.details.clone().cached(cached())),
            ));
        }
        root.child(split).into_any_element()
    }
}
