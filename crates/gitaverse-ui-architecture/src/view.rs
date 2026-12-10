//! [`ArchitectureView`]: the view the window shows while a tab's Architecture is shown
//! (ui-spec.md sections 2 to 7): the outline at `layout::LEFT_PANEL`, the diagram pane between,
//! Details at `layout::RIGHT_PANEL`; the pane head with the seven tabs, Refresh, Save, Export
//! and the live region; the lines of the whole-view states; the thin bar of the diagram tabs;
//! the legend under the canvas and the privacy line.
//!
//! This is the shell: GPUI renders it again with every view under it that is notified (a tick
//! of the dots), so it holds only these few elements and embeds the outline, the diagram and
//! Details cached at a definite size. The dots are laid over the diagram's area beside the
//! diagram, never inside it.

use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    ArchMenu, ArchModel, ArchStatus, ArchView, Diagram, FIRST_TIME_TEXT, INVALID_TEXT, LegendEntry,
    LegendGroup, LegendGroupKind, LegendKey, LineSample, NEWER_TEXT, NOTHING_FOUND_TEXT,
    PRIVACY_TEXT, READ_BUTTON, REFRESH_BUTTON, REFRESH_TOOLTIP, SAVE_TOOLTIP, STALE_TEXT,
    SavedFile, TABS_NAME, TRY_AGAIN, Tone, cuts_text, element_name, failed_text, is_canvas,
    left_out_text, legend, motion_chip, motion_on, nothing_found, phase_text, save_label,
    saved_state,
};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, icon, layout, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, IconButton, MenuItem, Progress, SegButton, SplitPane, Tab, announced, card,
    empty_state, labelled, menu, pane_head, static_text, tab_list,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Toggled, Window, deferred, div,
    prelude::FluentBuilder as _,
};

use crate::details::ArchDetails;
use crate::diagram::{ArchDiagram, tab_group};
use crate::dots::ArchDots;
use crate::labels::{
    ALL, CUTS_DETAILS, DISMISS, ENVIRONMENT, EXPORT, LEGEND, MOTION, OF, STOP, TESTS_AND_DEV,
};
use crate::outline::ArchOutline;
use crate::paint::{chip, chip_shape};
use crate::sizes::{
    BAR_HEIGHT, DOT_SAMPLE, LINE_SAMPLE, MENU_WIDTH, SAVE_DOT, SMALL_CHIP, SMALL_CHIP_ICON,
    STATE_CARD, STATE_PROGRESS,
};

/// The Architecture view of the active tab.
pub struct ArchitectureView {
    store: Entity<StoreHandle>,
    outline: Entity<ArchOutline>,
    diagram: Entity<ArchDiagram>,
    details: Entity<ArchDetails>,
    dots: Entity<ArchDots>,
    /// The focus of each kind's legend entry: focusing one lights its parts.
    legend_focus: Vec<(Tone, FocusHandle)>,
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
        let outline = cx.new(|cx| ArchOutline::new(store.clone(), window, cx));
        let dots = cx.new(|cx| ArchDots::new(store.clone(), diagram.clone(), window, cx));
        let mut subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        let mut legend_focus = Vec::new();
        for tone in Tone::KINDS.into_iter().chain([Tone::Neutral]) {
            let handle = cx.focus_handle().tab_stop(true);
            let key = LegendKey::Tone(tone);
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
            legend_focus.push((tone, handle));
        }
        Self {
            store,
            outline,
            diagram,
            details,
            dots,
            legend_focus,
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

    fn head(v: &ArchView, store: &Arc<AppStore>, t: &Theme) -> AnyElement {
        let tabs = tab_list("arch-tabs", TABS_NAME).children(Diagram::ALL.map(|d| {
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
        pane_head(t)
            .id("arch-head")
            .debug_selector(|| "arch-head".to_owned())
            .gap(space::PX8)
            .child(tabs)
            .child(div().flex_1().min_w_0().child(live_region(v, t)))
            .child(refresh)
            .children(dot)
            .child(save)
            .child(export)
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
        model: &ArchModel,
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
            legend(model, layout, motion_on(s, v)).groups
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
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::PX4)
            .child(
                div()
                    .text_size(font::CAPTION)
                    .font_weight(font::SEMIBOLD)
                    .text_color(t.muted)
                    .mr(space::PX2)
                    .child(g.title.to_uppercase()),
            )
            .children(g.entries.iter().enumerate().map(|(i, e)| {
                match (e.tone, e.sample) {
                    (Some(tone), _) => {
                        // An actor's chip is round; in Components the same colour is a layer.
                        let round = g.kind == LegendGroupKind::Kinds && tone == Tone::Actor;
                        self.legend_kind(e, tone, round, v, store, t)
                    }
                    (None, Some(sample)) => legend_line(g.title, i, e, sample, t),
                    (None, None) => static_text(
                        SharedString::from(format!("arch-legend-{}-{i}", g.title)),
                        e.label.clone(),
                    )
                    .into_any_element(),
                }
            }))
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
        let focus = self
            .legend_focus
            .iter()
            .find(|(t2, _)| *t2 == tone)
            .map(|(_, h)| h.clone());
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
fn live_region(v: &ArchView, t: &Theme) -> impl IntoElement {
    let text = v.announce.clone();
    let error = v.announce_error;
    let debug = format!("arch-live:{text}");
    let node = labelled("arch-live", text.clone())
        .debug_selector(move || debug)
        .role(if error { Role::Alert } else { Role::Status })
        .min_w_0()
        .overflow_hidden()
        .truncate()
        .text_size(font::SMALL)
        .text_color(if error { t.del } else { t.muted })
        .child(text);
    announced(node, error)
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

impl Render for ArchitectureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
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
                .child(div().flex().child(live_region(v, &t)).px(space::PX12))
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
        let cached = || StyleRefinement::default().size_full();
        let area = div()
            .id("arch-area")
            .debug_selector(|| "arch-area".to_owned())
            .relative()
            .flex_1()
            .min_h_0()
            .child(self.diagram.clone().cached(cached()))
            .when(canvas, |d| d.child(self.dots.clone()));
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
            .then(|| self.legend_strip(&s, v, &model, &store, &t))
            .flatten();
        let privacy = static_text("arch-privacy", PRIVACY_TEXT)
            .debug_selector(|| "arch-privacy".to_owned())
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
                    .child(Self::head(v, &store, &t))
                    .children(Self::lines(v, &model, &store, &t))
                    .when(canvas, |d| d.child(Self::bar(&s, v, &model, &store, &t))),
            )
            .child(area)
            .children(left_out)
            .children(legend.map(|l| tab_group(2).flex_none().child(l)))
            .child(privacy);
        let mut split = SplitPane::new("arch-split", centre);
        if s.left_open {
            split = split.start(
                tab_group(4)
                    .size_full()
                    .child(self.outline.clone().cached(cached())),
                layout::LEFT_PANEL,
            );
        }
        if s.right_open {
            split = split.end(
                tab_group(5)
                    .size_full()
                    .child(self.details.clone().cached(cached())),
                layout::RIGHT_PANEL,
            );
        }
        root.child(split).into_any_element()
    }
}
