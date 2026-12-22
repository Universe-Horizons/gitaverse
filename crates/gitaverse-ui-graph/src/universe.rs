//! The `Universe` view: the port of `apps/desktop/src/components/graph/Universe.tsx`.
//!
//! Time flows left to right, one lane per branch, commits drawn as stars sized by how much
//! they changed. The view reads the store's state once per render, plans the visible part of
//! the canvas ([`crate::plan`]) over a cached [`GraphIndex`], paints edges, glows and star
//! bodies on a GPUI canvas (the private `paint` module) and lays out elements only for what is on screen:
//! the interactive star targets (one accessible list item per visible commit, with its
//! position in the whole history), labels, pills, ticks, the stash and working-changes nodes,
//! and the floating tooltip. Moving the selection with the keyboard scrolls the selected commit
//! into view (the store's `scroll_to` hook), so the commit a screen reader follows always has
//! its item.
//!
//! Interaction (the TS handler in parentheses): hover a star to highlight its lineage and,
//! after [`GRAPH_TIP_DELAY`], show the tooltip (`onMouseEnter`); click to select (`onClick`);
//! right-click, or Shift+F10 on the focused graph, for the commit menu (`onContextMenu`); drag
//! the canvas to pan, wheel to scroll through time, Ctrl or ⌘ + wheel to zoom on the pointer;
//! drag a lane onto another for the drop menu (`onDragStart`, `onDrop`); double-click a lane
//! to check it out. The store's view hooks (scroll to a commit, focus the search, copy text)
//! are registered by this view (`registerView`); `gitaverse-desktop` registers none of its
//! own.

pub mod header;
pub mod lanes;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::Release;
use gitaverse_ui_model::graph::{clamp_zoom, geometry, selected_lane};
use gitaverse_ui_model::{
    AppState, AppStore, ContextMenu, Selection, Shared, ToastAction, ToastOptions, ViewHooks,
};
use gitaverse_ui_theme::metrics::{font, frame, line_height, radius, scrollbar, space};
use gitaverse_ui_theme::widgets::{
    DelayedShow, FocusRing as _, GRAPH_TIP_DELAY, MeasuredWidth, tooltip,
};
use gitaverse_ui_theme::{
    Avatar, Icon, IconName, StoreHandle, Theme, css_color, fonts, palette, theme,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClickEvent,
    ClipboardItem, Context, ElementId, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Render, Role, ScrollWheelEvent, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Toggled, WeakEntity, Window, anchored, canvas, deferred, div,
    linear_color_stop, linear_gradient, point, px, relative,
};
use gpui::{HighlightStyle, StyledText};
use gpui_component::input::{InputEvent, InputState};

use crate::index::GraphIndex;
use crate::mailbox::{HookRequest, Mailbox};
use crate::metrics::{canvas as cm, pill as pm, tip as tm};
use crate::paint::{Thumbs, paint_frame, pxf};
use crate::plan::{FramePlan, GraphMetrics, PlanInput, StarPlan, StarStat, Viewport, plan_frame};
use crate::tooltip::{TipAnchor, TipChurn, TipContent, tip_content, tooltip_position};

/// The canvas is this much taller than the lanes: room for the horizontal scrollbar (TS
/// `height: gh + 12`).
const SCROLLBAR_BAND: f64 = 12.0;

/// The rows a panel beside or below the graph always leaves in view.
const LEAST_ROWS: f64 = 2.0;

/// The least height the graph keeps when the pane below it grows: its header, the month axis
/// and two rows at `zoom`.
pub fn least_height(zoom: f64) -> Pixels {
    let g = geometry(zoom);
    frame::PANE_HEAD + pxf(g.axis + LEAST_ROWS * g.lh + SCROLLBAR_BAND)
}
/// A pointer drag pans once it moved this far (TS `Math.abs(dx) > 4`).
const PAN_THRESHOLD: f32 = 4.0;
/// Zoom factor of one wheel step with Ctrl or ⌘ (TS `1.1`).
const WHEEL_ZOOM: f64 = 1.1;
/// Zoom factor of the zoom buttons (TS `1.2`).
const BUTTON_ZOOM: f64 = 1.2;
/// Base column width at 100 % (TS `96` in `zoomBy`).
const BASE_COLUMN: f64 = 96.0;
/// The halo pulses with this period (TS `gaHalo 2.2s`).
const HALO_PERIOD: Duration = Duration::from_millis(2200);
/// The tooltip fades in over this time (TS `gaFadeIn 0.12s`).
const TIP_FADE: Duration = Duration::from_millis(120);
/// Pixels per wheel line when the platform reports lines.
const WHEEL_LINE: f32 = 20.0;
/// How much of what is behind a label or an empty pill its ground covers: enough to read the
/// text where an edge runs behind it.
const GROUND_ALPHA: f32 = 0.82;

/// The column under the pointer stays put while zooming (TS `ZoomAnchor`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ZoomAnchor {
    /// Pointer x inside the canvas.
    px: f64,
    /// Column (fractional) under the pointer.
    col: f64,
    /// The zoom this anchor was made for.
    zoom: f64,
}

/// A pointer drag on the canvas (TS `drag` in the wheel/pan effect; Rust addition: it pans
/// the lanes too, like a map).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pan {
    start: Pixels,
    scroll: f64,
    start_y: Pixels,
    scroll_y: f64,
    moved: bool,
}

/// A drag of the vertical scrollbar's thumb (Rust addition): the pointer's start, the scroll
/// then, and the content pixels one pixel of the track stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ThumbDrag {
    start_y: Pixels,
    scroll_y: f64,
    ratio: f64,
}

/// What the view keeps between renders that only depends on the history: the index, the
/// lineage of the hovered commit and the search count.
#[derive(Default)]
struct Cache {
    src: Option<Arc<AppState>>,
    index: Arc<GraphIndex>,
    lineage: Option<(String, Arc<Vec<bool>>)>,
    count: Option<(String, String)>,
}

impl Cache {
    /// Rebuilds the index when the commits changed since the last render. The commits are a
    /// copy-on-write list (`Shared`): a state change that did not touch them keeps the same
    /// list, recognised by pointer without walking the history (a hover or a keystroke with
    /// 100,000 commits, and a selection or a size load: those go to `AppState::extras`); a new
    /// list with the same commits (a refresh that changed nothing) still keeps the index.
    fn refresh(&mut self, s: &Arc<AppState>) {
        let same = self.src.as_ref().is_some_and(|prev| {
            Arc::ptr_eq(prev, s)
                || ((Shared::ptr_eq(&prev.commits, &s.commits) || prev.commits == s.commits)
                    && (Shared::ptr_eq(&prev.folds, &s.folds) || prev.folds == s.folds))
        });
        if !same {
            self.index = Arc::new(GraphIndex::with_folds(&s.commits, &s.folds));
            self.lineage = None;
            self.count = None;
        }
        self.src = Some(Arc::clone(s));
    }

    /// The lineage of the hovered commit (TS `related`).
    fn related(&mut self, s: &AppState) -> Option<Arc<Vec<bool>>> {
        let id = s.hover_node.as_ref()?;
        if let Some((key, mask)) = &self.lineage
            && key == id
        {
            return Some(Arc::clone(mask));
        }
        let pos = self.index.position(id)?;
        let mask = Arc::new(self.index.lineage(pos));
        self.lineage = Some((id.clone(), Arc::clone(&mask)));
        Some(mask)
    }

    /// The search count line (TS `searchCount`), computed once per query and history.
    fn count_label(&mut self, s: &AppState) -> String {
        if let Some((q, label)) = &self.count
            && *q == s.search
        {
            return label.clone();
        }
        let label = crate::plan::Search::new(s).count_label();
        self.count = Some((s.search.clone(), label.clone()));
        label
    }
}

/// The commit graph view (TS `Universe`).
pub struct Universe {
    store: Entity<StoreHandle>,
    search: Entity<InputState>,
    search_hint: gpui::SharedString,
    focus: FocusHandle,
    tip: DelayedShow<TipAnchor>,
    cache: Cache,
    /// Horizontal scroll; `None` keeps the newest commits in view (TS: starts scrolled to
    /// `scrollWidth`).
    scroll_x: Option<f64>,
    scroll_y: f64,
    /// The height of the canvas in the last frame, once it was measured.
    height: Option<f64>,
    /// The canvas bounds of the last frame, in window pixels.
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The view's own width, which the header's words follow.
    width: MeasuredWidth,
    pan: Option<Pan>,
    thumb: Option<ThumbDrag>,
    suppress_click: bool,
    zoom_anchor: Option<ZoomAnchor>,
    /// The last frame's lanes did not all fit: the plain wheel moves through the branches
    /// (the header's hint says so).
    wheel_moves_lanes: bool,
    mailbox: Arc<Mailbox>,
    _registration: Release,
    _hooks: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for Universe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Universe")
            .field("scroll_x", &self.scroll_x)
            .field("scroll_y", &self.scroll_y)
            .field("tip", &self.tip)
            .finish_non_exhaustive()
    }
}

impl Drop for Universe {
    fn drop(&mut self) {
        // Hooks called after this (the registration is released right after) are dropped.
        self.mailbox.close();
    }
}

impl Focusable for Universe {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Milliseconds since the Unix epoch, for relative dates of real repositories.
fn wall_clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// CSS `ease-out` (`cubic-bezier(0, 0, 0.58, 1)`), solved for `t` by bisection.
pub(crate) fn css_ease_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let bez = |t: f32, p1: f32, p2: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
    };
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..24 {
        let mid = f32::midpoint(lo, hi);
        if bez(mid, 0.0, 0.58) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez(f32::midpoint(lo, hi), 0.0, 1.0)
}

impl Universe {
    /// The view over `store`; it registers the store's view hooks (scroll, search focus,
    /// clipboard) for as long as it lives. Build it with
    /// `cx.new(|cx| Universe::new(store, window, cx))`.
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(header::search_hint(Pixels::MAX)));
        let on_search = cx.subscribe(&search, |this: &mut Self, input, ev: &InputEvent, cx| {
            // The narrowest header makes room for the search while it has the focus.
            if matches!(ev, InputEvent::Focus | InputEvent::Blur) {
                cx.notify();
            }
            if matches!(ev, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                let app = Arc::clone(this.store.read(cx).store());
                if app.state().search != value {
                    app.update(|s| {
                        s.search = value;
                        true
                    });
                }
            }
        });

        let mailbox = Arc::new(Mailbox::default());
        let hooks = {
            let scroll = Arc::clone(&mailbox);
            let focus = Arc::clone(&mailbox);
            let copy = Arc::clone(&mailbox);
            ViewHooks {
                scroll_to: Some(Arc::new(move |col, lane| {
                    scroll.send(HookRequest::ScrollTo { col, lane });
                })),
                focus_search: Some(Arc::new(move || focus.send(HookRequest::FocusSearch))),
                copy_text: Some(Arc::new(move |text| {
                    copy.send(HookRequest::CopyText(text.to_owned()));
                })),
            }
        };
        let registration = store.read(cx).store().register_view(hooks);
        let inbox = Arc::clone(&mailbox);
        let hooks_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(requests) = inbox.recv().await {
                let applied = this.update_in(cx, |view, window, cx| {
                    view.apply_hooks(requests, window, cx);
                });
                if applied.is_err() {
                    break;
                }
            }
        });

        Self {
            store,
            search,
            search_hint: header::search_hint(Pixels::MAX),
            focus: cx.focus_handle(),
            tip: DelayedShow::new(),
            cache: Cache::default(),
            scroll_x: None,
            scroll_y: 0.0,
            height: None,
            canvas_bounds: Rc::new(Cell::new(None)),
            width: MeasuredWidth::default(),
            pan: None,
            thumb: None,
            suppress_click: false,
            zoom_anchor: None,
            wheel_moves_lanes: false,
            mailbox,
            _registration: registration,
            _hooks: hooks_task,
            _subscriptions: vec![on_search],
        }
    }

    /// The commit whose tooltip shows, if any.
    pub fn tooltip_commit(&self) -> Option<&str> {
        self.tip.shown().map(|a| a.id.as_str())
    }

    /// Whether a tooltip waits for its delay.
    pub fn tooltip_pending(&self) -> bool {
        self.tip.is_pending()
    }

    /// The horizontal scroll offset of the last frame (content pixels).
    pub fn scroll_x(&self) -> Option<f64> {
        self.scroll_x
    }

    /// The vertical scroll offset.
    pub fn scroll_y(&self) -> f64 {
        self.scroll_y
    }

    /// The match count line of the last render (`4 found`; empty without a query).
    pub fn search_count(&self) -> &str {
        self.cache
            .count
            .as_ref()
            .map_or("", |(_, label)| label.as_str())
    }

    /// The search input (TS `searchRef`).
    pub fn search_input(&self) -> &Entity<InputState> {
        &self.search
    }

    fn app(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// The size of the visible canvas: the last frame's bounds, or the window before the first
    /// frame (an upper bound, so culling never drops what may show).
    fn viewport_size(&self, window: &Window, m: &GraphMetrics) -> (f64, f64) {
        if let Some(b) = self.canvas_bounds.get() {
            (
                f64::from(f32::from(b.size.width)),
                f64::from(f32::from(b.size.height)),
            )
        } else {
            let size = window.viewport_size();
            (
                f64::from(f32::from(size.width)),
                (m.height + SCROLLBAR_BAND).min(f64::from(f32::from(size.height))),
            )
        }
    }

    fn hide_tip(&mut self, cx: &mut Context<'_, Self>) {
        if self.tip.hide() {
            cx.notify();
        }
    }

    /// Zooms by `factor`, keeping the column under `pointer` (window x) or the centre in place
    /// (TS `zoomBy`).
    fn zoom_by(
        &mut self,
        factor: f64,
        pointer: Option<Pixels>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) {
        let app = self.app(cx);
        let s = app.state();
        let z0 = s.zoom;
        let z = clamp_zoom(z0 * factor);
        if (z - z0).abs() < 0.001 {
            return;
        }
        let m = GraphMetrics::new(&s, &self.cache.index);
        let (width, _) = self.viewport_size(window, &m);
        let left = self
            .canvas_bounds
            .get()
            .map_or(0.0, |b| f64::from(f32::from(b.origin.x)));
        let px = pointer.map_or(width / 2.0, |x| f64::from(f32::from(x)) - left);
        let scroll = self.scroll_x.unwrap_or_else(|| m.max_scroll_x(width));
        self.zoom_anchor = Some(ZoomAnchor {
            px,
            col: (scroll + px - m.g.pad_left) / (BASE_COLUMN * z0),
            zoom: z,
        });
        app.update(|s| {
            s.zoom = z;
            true
        });
        cx.notify();
    }

    /// Runs the store's view hooks on the foreground (TS `registerView` callbacks).
    fn apply_hooks(
        &mut self,
        requests: Vec<HookRequest>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        for request in requests {
            match request {
                HookRequest::ScrollTo { col, lane } => {
                    let s = self.store.read(cx).state();
                    self.cache.refresh(&s);
                    let m = GraphMetrics::new(&s, &self.cache.index);
                    let (width, height) = self.viewport_size(window, &m);
                    self.scroll_x = Some(m.x(f64::from(col)) - width / 2.0);
                    if let Some(k) = m.vis.iter().position(|&li| li == lane) {
                        let y = m.row_top(k) + m.g.lh / 2.0;
                        self.scroll_y = keep_in_view(self.scroll_y, y, m.g.lh, height);
                    }
                    cx.notify();
                }
                HookRequest::FocusSearch => {
                    self.search.update(cx, |input, cx| input.focus(window, cx));
                }
                HookRequest::CopyText(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        }
    }

    fn on_wheel(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        // The tooltip is pinned to where the star was; moving the view hides it.
        self.hide_tip(cx);
        let d = ev.delta.pixel_delta(px(WHEEL_LINE));
        let (dx, dy) = (f64::from(f32::from(d.x)), f64::from(f32::from(d.y)));
        if ev.modifiers.control || ev.modifiers.platform {
            // GPUI's wheel delta is positive towards the top (DOM `deltaY < 0`).
            let factor = if dy > 0.0 {
                WHEEL_ZOOM
            } else {
                1.0 / WHEEL_ZOOM
            };
            if dy != 0.0 {
                self.zoom_by(factor, Some(ev.position.x), window, cx);
            }
        } else {
            // The vertical wheel moves through the branches while they do not all fit, else
            // through time; Shift+wheel and a sideways scroll always move through time (macOS
            // sends Shift+wheel as a sideways delta).
            let sideways = dx.abs() > dy.abs();
            if !sideways && !ev.modifiers.shift && self.lanes_overflow(window, cx) {
                self.scroll_y -= dy;
            } else {
                let delta = if sideways { dx } else { dy };
                let base = self.resolved_scroll_x(window, cx);
                self.scroll_x = Some(base - delta);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Whether the lanes are taller than the graph area (some branches are off screen).
    fn lanes_overflow(&mut self, window: &Window, cx: &mut Context<'_, Self>) -> bool {
        let s = self.store.read(cx).state();
        self.cache.refresh(&s);
        let m = GraphMetrics::new(&s, &self.cache.index);
        let (_, height) = self.viewport_size(window, &m);
        lanes_taller_than(m.height, height)
    }

    /// The horizontal scroll offset, resolving "at the newest end" against the content width.
    fn resolved_scroll_x(&mut self, window: &Window, cx: &mut Context<'_, Self>) -> f64 {
        let s = self.store.read(cx).state();
        self.cache.refresh(&s);
        let m = GraphMetrics::new(&s, &self.cache.index);
        let (width, _) = self.viewport_size(window, &m);
        self.scroll_x.unwrap_or_else(|| m.max_scroll_x(width))
    }

    fn on_pan_start(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let scroll = self.resolved_scroll_x(window, cx);
        self.pan = Some(Pan {
            start: ev.position.x,
            scroll,
            start_y: ev.position.y,
            scroll_y: self.scroll_y,
            moved: false,
        });
        self.suppress_click = false;
        cx.notify();
    }

    fn on_pan_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(mut pan) = self.pan else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let dx = ev.position.x - pan.start;
        let dy = ev.position.y - pan.start_y;
        if f32::from(dx).abs() > PAN_THRESHOLD || f32::from(dy).abs() > PAN_THRESHOLD {
            pan.moved = true;
        }
        if pan.moved {
            self.tip.hide();
            self.scroll_x = Some(pan.scroll - f64::from(f32::from(dx)));
            self.scroll_y = pan.scroll_y - f64::from(f32::from(dy));
        }
        self.pan = Some(pan);
        cx.notify();
    }

    fn on_pan_end(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(pan) = self.pan.take() {
            self.suppress_click = pan.moved;
            cx.notify();
        }
    }

    fn on_thumb_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.thumb else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let dy = f64::from(f32::from(ev.position.y - drag.start_y));
        self.scroll_y = drag.scroll_y + dy * drag.ratio;
        cx.notify();
    }

    fn on_thumb_end(&mut self, cx: &mut Context<'_, Self>) {
        if self.thumb.take().is_some() {
            cx.notify();
        }
    }

    fn panning(&self) -> bool {
        self.pan.is_some_and(|p| p.moved)
    }

    /// Opens the commit menu of `id` at a window position (TS `onContextMenu` of a star).
    fn open_commit_menu(&mut self, id: &str, at: gpui::Point<Pixels>, cx: &mut Context<'_, Self>) {
        self.tip.hide();
        let app = self.app(cx);
        let id = id.to_owned();
        app.update(|s| {
            s.ctx = Some(ContextMenu {
                x: f64::from(f32::from(at.x)),
                y: f64::from(f32::from(at.y)),
                id: Some(id),
                lane: None,
            });
            s.hover_node = None;
            true
        });
        cx.notify();
    }

    /// Shift+F10 on the focused graph opens the menu of the selected commit at its star.
    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<'_, Self>) {
        let keystroke = &ev.keystroke;
        if !(keystroke.key == "f10" && keystroke.modifiers.shift) {
            return;
        }
        let s = self.store.read(cx).state();
        let Selection::Commit(id) = &s.sel else {
            return;
        };
        let Some(commit) = s.commit(id) else {
            return;
        };
        let metrics = GraphMetrics::new(&s, &self.cache.index);
        let Some(y) = metrics.y(commit.lane) else {
            return;
        };
        let origin = self
            .canvas_bounds
            .get()
            .map_or(point(px(0.0), px(0.0)), |b| b.origin);
        let x = metrics.x(f64::from(commit.col)) - self.scroll_x.unwrap_or(0.0);
        let at = point(origin.x + pxf(x), origin.y + pxf(y - self.scroll_y));
        let id = id.clone();
        self.open_commit_menu(&id, at, cx);
        cx.stop_propagation();
    }

    /// Hover in or out of a star (TS `onMouseEnter`/`onMouseLeave`).
    fn on_star_hover(
        &mut self,
        id: &str,
        local: Bounds<Pixels>,
        hovered: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let app = self.app(cx);
        let s = app.state();
        if hovered {
            if s.hover_node.as_deref() != Some(id) {
                let id = id.to_owned();
                app.update(|s| {
                    s.hover_node = Some(id);
                    true
                });
            }
            if self.panning() {
                return;
            }
            let origin = self
                .canvas_bounds
                .get()
                .map_or(point(px(0.0), px(0.0)), |b| b.origin);
            let anchor = TipAnchor {
                id: id.to_owned(),
                left: f32::from(origin.x + local.origin.x),
                right: f32::from(origin.x + local.right()),
                top: f32::from(origin.y + local.origin.y),
                bottom: f32::from(origin.y + local.bottom()),
            };
            self.tip
                .schedule(anchor, GRAPH_TIP_DELAY, |v: &mut Self| &mut v.tip, cx);
        } else {
            if s.hover_node.as_deref() == Some(id) {
                app.update(|s| {
                    s.hover_node = None;
                    true
                });
            }
            self.hide_tip(cx);
        }
    }

    fn on_star_click(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.suppress_click || self.panning() {
            return;
        }
        self.hide_tip(cx);
        self.app(cx).select(id);
    }
}

impl Render for Universe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        self.cache.refresh(&s);

        // Keep the search box in step with the state (Escape or the palette may change it).
        let typed = self.search.read(cx).value();
        if typed.as_ref() != s.search {
            let value = s.search.clone();
            self.search
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }

        let m = GraphMetrics::new(&s, &self.cache.index);
        let (width, height) = self.viewport_size(window, &m);
        if let Some(a) = self.zoom_anchor.take()
            && (s.zoom - a.zoom).abs() < 1e-9
        {
            self.scroll_x = Some(m.g.pad_left + a.col * BASE_COLUMN * s.zoom - a.px);
        }
        let max_x = m.max_scroll_x(width);
        let scroll_x = self.scroll_x.map_or(max_x, |x| x.clamp(0.0, max_x));
        if self.scroll_x.is_some() {
            self.scroll_x = Some(scroll_x);
        }
        // A panel that opens below, or its divider dragged up, does not cover the selected row.
        let before = std::mem::replace(
            &mut self.height,
            self.canvas_bounds.get().is_some().then_some(height),
        );
        if let Some(before) = before
            && height < before
            && let Some(y) = selected_lane(&s).and_then(|lane| m.y(lane))
        {
            self.scroll_y = still_in_view(self.scroll_y, y, m.g.lh, before, height);
        }
        let content_h = m.height + SCROLLBAR_BAND;
        let max_y = (content_h - height).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_y);
        self.wheel_moves_lanes = lanes_taller_than(m.height, height);

        let related = self.cache.related(&s);
        let count = self.cache.count_label(&s);
        let vp = Viewport {
            x: scroll_x,
            y: self.scroll_y,
            width,
            height,
        };
        let plan = plan_frame(
            PlanInput {
                s: &s,
                index: &self.cache.index,
                related: related.as_deref().map(Vec::as_slice),
                theme: &t,
                now_ms: wall_clock_ms(),
            },
            vp,
        );
        let narrow =
            window.viewport_size().width <= gitaverse_ui_theme::metrics::layout::NARROW_WINDOW;

        let hint = header::search_hint(self.width.get());
        if self.search_hint != hint {
            self.search_hint = hint.clone();
            self.search
                .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        let head = header::header(self, &s, &count, &t, window, cx);
        let lane_col = lanes::lane_column(self, &s, &m, narrow, window, &t, cx);
        let graph = self.canvas_view(&s, plan, &t, cx);
        let tip = self.tooltip_card(&s, window, &t);

        // As tall as its rows, or as the room it gets (`StackPane`): the rows start at the top.
        div()
            .id("universe")
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .w_full()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .id("graph-area")
                    .debug_selector(|| "graph-area".to_owned())
                    .flex()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_h_0()
                    .h(pxf(content_h))
                    .overflow_hidden()
                    .child(lane_col)
                    .child(graph),
            )
            .children(tip)
    }
}

impl Universe {
    /// The scrolling canvas: painted layers plus the elements of what is on screen.
    fn canvas_view(
        &mut self,
        s: &AppState,
        plan: FramePlan,
        tokens: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let vp = plan.viewport;
        let metrics = &plan.metrics;
        let local = |x: f64, y: f64| (pxf(x - vp.x), pxf(y - vp.y));
        let mut kids: Vec<AnyElement> = Vec::new();

        // Month tick labels.
        for tick in &plan.ticks {
            let (x, _) = local(tick.x, 0.0);
            kids.push(
                div()
                    .absolute()
                    .left(x)
                    .top(cm::TICK_TOP - pxf(vp.y))
                    .pl(space::PX6)
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::LABEL)
                    .text_color(tokens.muted)
                    .whitespace_nowrap()
                    .child(tick.label.clone())
                    .into_any_element(),
            );
        }

        // "Load older" at the left edge of the history.
        if vp.x < 22.0 {
            let (x, y) = local(0.0, f64::from(f32::from(frame::AXIS_HEAD)));
            let app = self.app(cx);
            kids.push(
                div()
                    .id("load-older")
                    .debug_selector(|| "load-older".to_owned())
                    .group("load-older")
                    .role(Role::Button)
                    .aria_label("Load older commits")
                    .tooltip(tooltip("Load older commits"))
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(cm::LOAD_OLDER_WIDTH)
                    .h(pxf(metrics.height) - (y + pxf(vp.y)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(tokens.panel, 0.0),
                        linear_color_stop(palette::TRANSPARENT, 1.0),
                    ))
                    .tab_index(0)
                    .focus_ring(tokens)
                    .child(
                        div()
                            .text_color(tokens.faint)
                            .group_hover("load-older", |st| st.text_color(tokens.text))
                            .child(
                                Icon::new(IconName::ChevronLeft)
                                    .size(cm::LOAD_OLDER_ICON)
                                    .color(tokens.faint),
                            ),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| app.load_more())
                    .into_any_element(),
            );
        }

        // Stars: label, pills and the interactive target (the body is painted).
        for star in &plan.stars {
            if let Some(label) = &star.label {
                kids.push(star_label(star, label, vp, tokens));
            }
            if !star.pills.is_empty() {
                kids.push(pill_row(star, vp, tokens));
            }
            kids.push(Self::star_target(star, vp, cx));
        }
        // The chips over every star's click area: a chip may reach under the next star.
        for star in &plan.stars {
            if let Some(chip) = &star.chip {
                kids.push(self.fold_chip(star, chip, vp, tokens, cx));
            }
        }

        // Stash markers (the diamonds are painted; these are their targets).
        for st in &plan.stashes {
            let (x, y) = local(st.centre.x, st.centre.y);
            let app = self.app(cx);
            let label = st.label.clone();
            let i = st.index;
            kids.push(
                div()
                    .id(ElementId::Name(format!("stash-{i}").into()))
                    .debug_selector(move || format!("stash-{i}"))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .tooltip(tooltip(label.clone()))
                    .absolute()
                    .left(x - cm::STASH_NODE / 2.0)
                    .top(y - cm::STASH_NODE / 2.0)
                    .size(cm::STASH_NODE)
                    .opacity(st.alpha)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| {
                        let weak = Arc::downgrade(&app);
                        app.toast(
                            label.clone(),
                            ToastOptions::default().and_actions(vec![ToastAction {
                                label: "Apply".to_owned(),
                                run: gitaverse_ui_model::Callback::new(move || {
                                    if let Some(store) = weak.upgrade() {
                                        store.pop(i);
                                    }
                                }),
                            }]),
                        );
                    })
                    .into_any_element(),
            );
        }

        // The selection halo.
        if let Some(h) = &plan.halo {
            let (cx0, cy0) = local(h.cx, h.cy);
            let base = pxf(h.size);
            let color = h.color;
            let key = format!("halo-{}-{}", h.id, s.zoom);
            kids.push(
                div()
                    .absolute()
                    .rounded_full()
                    .border_1()
                    .border_color(color)
                    .with_animation(
                        ElementId::Name(key.into()),
                        Animation::new(HALO_PERIOD)
                            .repeat()
                            .with_easing(css_ease_out),
                        move |el, delta| {
                            let d = base * (0.85 + 1.05 * delta);
                            el.w(d)
                                .h(d)
                                .left(cx0 - d / 2.0)
                                .top(cy0 - d / 2.0)
                                .opacity(0.9 * (1.0 - delta))
                        },
                    )
                    .into_any_element(),
            );
        }

        // The working-changes node and its label.
        if let Some(w) = &plan.wip {
            let (x, y) = local(w.cx, w.cy);
            let app = self.app(cx);
            let app2 = self.app(cx);
            let selected_shadow = if w.selected {
                vec![
                    gpui::BoxShadow {
                        color: tokens.accent.into(),
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: cm::WIP_RING_OUTER,
                        inset: false,
                    },
                    gpui::BoxShadow {
                        color: tokens.bg.into(),
                        offset: point(px(0.0), px(0.0)),
                        blur_radius: px(0.0),
                        spread_radius: cm::WIP_RING_INNER,
                        inset: false,
                    },
                ]
            } else {
                Vec::new()
            };
            kids.push(
                div()
                    .id("wip-node")
                    .debug_selector(|| "wip-node".to_owned())
                    .role(Role::Button)
                    .aria_label("Working changes")
                    // The label beside the node is drawn for the eye only: one node, its
                    // counts as the description (the audit found it exposed twice).
                    .aria_description(w.sub.clone())
                    .aria_toggled(if w.selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .tooltip(tooltip("Working changes"))
                    .absolute()
                    .left(x - cm::WIP_NODE / 2.0)
                    .top(y - cm::WIP_NODE / 2.0)
                    .size(cm::WIP_NODE)
                    .rounded_full()
                    .border_2()
                    .border_dashed()
                    .border_color(w.border)
                    .bg(if w.selected {
                        tokens.accent_soft
                    } else {
                        tokens.bg
                    })
                    .shadow(selected_shadow)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tab_index(0)
                    .focus_ring(tokens)
                    .child(Icon::new(w.icon()).size(cm::WIP_ICON).color(w.icon_color))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| app.select_wip())
                    .into_any_element(),
            );
            kids.push(
                div()
                    .id("wip-label")
                    .debug_selector(|| "wip-label".to_owned())
                    .absolute()
                    .left(x + cm::WIP_LABEL_X)
                    .top(y - (cm::WIP_TITLE_LINE + cm::WIP_SUB_LINE) / 2.0)
                    .flex()
                    .flex_col()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(font::CODE)
                            .line_height(cm::WIP_TITLE_LINE)
                            .font_weight(font::SEMIBOLD)
                            .text_color(if w.rebase { tokens.del } else { tokens.text })
                            .child(w.title.clone()),
                    )
                    .child(
                        div()
                            .font_family(fonts::MONO)
                            .text_size(font::CAPTION)
                            .line_height(cm::WIP_SUB_LINE)
                            .text_color(tokens.muted)
                            .child(w.sub.clone()),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| app2.select_wip())
                    .into_any_element(),
            );
        }

        let thumbs = Thumbs {
            x: (metrics.width > vp.width).then(|| {
                let content = metrics.scroll_width(vp.width);
                #[expect(clippy::cast_possible_truncation, reason = "shares of the track")]
                let share = |v: f64| (v / content) as f32;
                (share(vp.x), share(vp.width))
            }),
            y: {
                let content = metrics.height + SCROLLBAR_BAND;
                (content > vp.height).then(|| {
                    #[expect(clippy::cast_possible_truncation, reason = "shares of the track")]
                    let share = |v: f64| (v / content) as f32;
                    (share(vp.y), share(vp.height))
                })
            },
        };
        // The vertical scrollbar's thumb can be dragged (a pointer convenience: J/K and Ctrl+G
        // are the keyboard path, so it takes no focus).
        if let Some((start, len)) = thumbs.y {
            let track = vp.height - f64::from(f32::from(scrollbar::THUMB_INSET)) * 2.0;
            let content = metrics.height + SCROLLBAR_BAND;
            let ratio = if track > 0.0 { content / track } else { 1.0 };
            let top = f64::from(f32::from(scrollbar::THUMB_INSET)) + track * f64::from(start);
            kids.push(
                div()
                    .id("lane-scrollbar")
                    .debug_selector(|| "lane-scrollbar".to_owned())
                    .role(Role::ScrollBar)
                    .aria_label("Branches scrollbar")
                    .absolute()
                    .right_0()
                    .top(pxf(top))
                    .w(scrollbar::WIDTH)
                    .h(pxf(track * f64::from(len)))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.hide_tip(cx);
                            this.thumb = Some(ThumbDrag {
                                start_y: ev.position.y,
                                scroll_y: this.scroll_y,
                                ratio,
                            });
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }

        let bounds_cell = Rc::clone(&self.canvas_bounds);
        let view: WeakEntity<Self> = cx.weak_entity();
        let panning = self.pan.is_some();
        let dragging_thumb = self.thumb.is_some();
        let painted = *tokens;
        let measured = view.clone();
        let painter = canvas(
            move |bounds, _window, cx| {
                if bounds_cell.get() != Some(bounds) {
                    bounds_cell.set(Some(bounds));
                    // The first frame (or a resize) planned with an estimate: plan again.
                    // `Window::refresh` does nothing while a frame is drawn, so the view asks
                    // for the next frame once this one is done (the notification dirties the
                    // window outside the draw).
                    cx.defer(move |cx| {
                        let _ = measured.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            move |bounds, (), window, cx| {
                paint_frame(&plan, bounds, thumbs, &painted, window, cx);
                if dragging_thumb {
                    let moves = view.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = moves.update(cx, |this, cx| this.on_thumb_move(ev, cx));
                        }
                    });
                    let ups = view.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = ups.update(cx, Self::on_thumb_end);
                        }
                    });
                }
                if panning {
                    let moves = view.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = moves.update(cx, |this, cx| this.on_pan_move(ev, cx));
                        }
                    });
                    let ups = view.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = ups.update(cx, Self::on_pan_end);
                        }
                    });
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let grabbing = self.panning();
        // Only the visible commits have an element (§15.3); the list reports the whole loaded
        // history as its size and each item its place in it (§15.5), as virtualised lists do.
        let commit_count = self.cache.index.len();
        div()
            .id("graph-canvas")
            .debug_selector(|| "graph-canvas".to_owned())
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::List)
            .aria_label("Commit graph")
            .aria_size_of_set(commit_count)
            .aria_description(
                "Time flows to the right. Down and Up go to the next older and newer commit, with Shift on the same branch, Left and Right to the lane beside it, Home and End to the branch's newest and oldest commit, Ctrl+G goes to a branch, Shift+F10 opens the commit menu.",
            )
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(grabbing, gpui::Styled::cursor_grabbing)
            .when(!grabbing, gpui::Styled::cursor_grab)
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pan_start))
            .on_key_down(cx.listener(Self::on_key))
            .child(painter)
            .children(kids)
    }

    /// The transparent, interactive target over a painted star (TS `.star` button): at least
    /// 24 px wide, inside its row and beside its chip ([`StarPlan::target_top`]).
    fn star_target(star: &StarPlan, vp: Viewport, cx: &mut Context<'_, Self>) -> AnyElement {
        let (d, height) = (star.target_size(), star.target_height);
        let left = pxf(star.cx - d / 2.0 - vp.x);
        let top = pxf(star.target_top - vp.y);
        let local = Bounds::new(point(left, top), gpui::size(pxf(d), pxf(height)));
        let id = star.id.clone();
        let (hover_id, click_id, menu_id) = (id.clone(), id.clone(), id.clone());
        let selector = format!("star-{id}");
        div()
            .id(ElementId::Name(format!("star-{id}").into()))
            .debug_selector(move || selector)
            // One row of the commit list (§15.5); the selected one is the list's active
            // descendant, so a screen reader announces it while the canvas has focus.
            .role(Role::ListItem)
            .aria_label(star.name.clone())
            .aria_description(star.description.clone())
            .aria_selected(star.selected)
            .aria_position_in_set(star.rank)
            .when(star.selected, gpui::StatefulInteractiveElement::aria_active_descendant)
            .absolute()
            .left(left)
            .top(top)
            .w(pxf(d))
            .h(pxf(height))
            .rounded_full()
            .cursor_pointer()
            .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                this.on_star_hover(&hover_id, local, *hovered, cx);
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.on_star_click(&click_id, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.open_commit_menu(&menu_id, ev.position, cx);
                }),
            )
            .into_any_element()
    }

    /// The chip of a merge with folded work: clicking it (or Enter on it) selects the merge and
    /// lists the folded commits in the details panel (Rust addition).
    fn fold_chip(
        &self,
        star: &StarPlan,
        chip: &crate::plan::ChipPlan,
        vp: Viewport,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let app = self.app(cx);
        let merge = chip.merge.clone();
        let selector = format!("fold-chip-{}", chip.merge);
        let selected = star.selected;
        div()
            .absolute()
            .left(pxf(chip.cx - chip.width / 2.0 - vp.x))
            .top(pxf(chip.top - vp.y))
            .w(pxf(chip.width))
            .flex()
            .justify_center()
            .opacity(star.opacity)
            .child(
                div()
                    .id(ElementId::Name(selector.clone().into()))
                    .debug_selector(move || selector)
                    .role(Role::Button)
                    .aria_label(chip.title.clone())
                    .tooltip(tooltip(chip.title.clone()))
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(pm::GAP)
                    .h(pm::CHIP_HEIGHT)
                    .px(pm::CHIP_PADDING_X)
                    .rounded(radius::XS)
                    .border_1()
                    .border_color(if selected { t.accent } else { t.line2 })
                    .bg(if selected { t.accent_soft } else { t.raised })
                    .text_color(t.text)
                    .font_family(fonts::MONO)
                    .font_weight(font::MEDIUM)
                    .text_size(font::PILL)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    // The chip reacts alone, not the star's area or the canvas under it too.
                    .block_mouse_except_scroll()
                    .tab_index(0)
                    .focus_ring(t)
                    .child(
                        Icon::new(IconName::CallMerge)
                            .size(pm::CHIP_ICON)
                            .color(t.muted),
                    )
                    .when(!chip.name.is_empty(), |d| {
                        d.child(div().min_w_0().truncate().child(chip.name.clone()))
                    })
                    .child(div().flex_none().child(chip.tail.clone()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, _| app.open_fold(&merge)),
            )
            .into_any_element()
    }

    /// The floating card of the hovered star (TS `tip`, portalled to `document.body`).
    fn tooltip_card(&self, s: &AppState, window: &Window, t: &Theme) -> Option<AnyElement> {
        let anchor = self.tip.shown()?;
        let content = tip_content(s, &anchor.id, wall_clock_ms())?;
        let size = window.viewport_size();
        let at = tooltip_position(anchor, f32::from(size.width), f32::from(size.height));
        let card = tooltip_card(&content, t).with_animation(
            ElementId::Name(format!("tip-{}", anchor.id).into()),
            Animation::new(TIP_FADE),
            |el, delta| el.opacity(delta).mt(px(tm::FADE_SHIFT * (1.0 - delta))),
        );
        Some(
            deferred(
                anchored()
                    .position(point(px(at.left), px(at.top)))
                    .child(card),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

/// The card's content (TS `.tooltip` children).
fn tooltip_card(content: &TipContent, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let avatar_color = css_color(&content.author_color, t).unwrap_or(palette::UNKNOWN_AUTHOR);
    let churn = match &content.churn {
        TipChurn::Note(note) => div().text_color(t.muted).child(note.clone()),
        TipChurn::Lines {
            add,
            del,
            add_share,
            del_share,
            files,
        } => div()
            .flex()
            .items_center()
            .gap(space::PX8)
            .child(div().text_color(t.add).child(add.clone()))
            .child(div().text_color(t.del).child(del.clone()))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .h(tm::BAR_HEIGHT)
                    .rounded(radius::HAIRLINE)
                    .overflow_hidden()
                    .bg(t.line)
                    .child(div().h_full().w(relative(*add_share)).bg(t.add))
                    .child(div().h_full().w(relative(*del_share)).bg(t.del)),
            )
            .child(div().text_color(t.muted).child(files.clone())),
    };
    div()
        .id("graph-tooltip")
        .debug_selector(|| "graph-tooltip".to_owned())
        .role(Role::Tooltip)
        .aria_label(content.text())
        .w(px(crate::tooltip::TIP_WIDTH))
        .px(space::PX12)
        .py(space::PX10)
        .rounded(radius::CARD)
        .bg(t.raised)
        .border_1()
        .border_color(t.line2)
        .shadow(t.shadow())
        .flex()
        .flex_col()
        .gap(space::PX6)
        .text_color(t.text)
        .child(
            div()
                .text_size(tm::MESSAGE_FONT)
                .font_weight(font::SEMIBOLD)
                .line_height(relative(line_height::TITLE))
                .child(content.msg.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX6)
                .text_size(font::SMALL)
                .text_color(t.muted)
                .child(
                    Avatar::new(content.initials.clone(), avatar_color)
                        .size(tm::AVATAR)
                        .font_size(tm::AVATAR_FONT),
                )
                .child(content.byline.clone()),
        )
        .child(
            div()
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::LABEL)
                .child(churn),
        )
        .child(
            div()
                .font_family(fonts::MONO)
                .text_size(font::LABEL)
                .text_color(t.faint)
                .child(content.footer.clone()),
        )
}

/// The one-line size label under a star (TS `.star-label` / `.star-stat`).
fn star_label(
    star: &StarPlan,
    label: &crate::plan::StarLabel,
    vp: Viewport,
    t: &Theme,
) -> AnyElement {
    let w = label.width.max(0.0);
    // One line that ends in an ellipsis when the column is too narrow (`.star-stat`).
    let stat = match &label.stat {
        StarStat::Merge => StyledText::new("merge"),
        StarStat::Churn { add, del } => {
            let text = format!("{add} {del}");
            let style = |color: gpui::Rgba| HighlightStyle {
                color: Some(color.into()),
                ..HighlightStyle::default()
            };
            StyledText::new(text.clone()).with_highlights(vec![
                (0..add.len(), style(t.add)),
                (add.len() + 1..text.len(), style(t.del)),
            ])
        }
        StarStat::Empty => StyledText::new(""),
    };
    div()
        .absolute()
        .left(pxf(label.cx - w / 2.0 - vp.x))
        .top(pxf(label.top - vp.y))
        .w(pxf(w))
        .flex()
        .flex_col()
        .items_center()
        .overflow_hidden()
        .opacity(star.opacity)
        .child(
            div()
                .max_w_full()
                .truncate()
                .rounded(radius::RUN)
                .when(label.over_edge, |d| d.bg(ground(t)))
                .font_family(fonts::MONO)
                .font_weight(font::SEMIBOLD)
                .text_size(font::CAPTION)
                .line_height(line_height::STAR_STAT)
                .text_color(t.text)
                .child(stat),
        )
        .into_any_element()
}

/// The ground of text on the canvas: the background, dense enough to keep the text readable
/// over an edge.
fn ground(t: &Theme) -> gpui::Rgba {
    gpui::Rgba {
        a: GROUND_ALPHA,
        ..t.bg
    }
}

/// The ref pills above a star (TS `.ref-pills`).
fn pill_row(star: &StarPlan, vp: Viewport, t: &Theme) -> AnyElement {
    let cut = star.pills_cut().then(|| star.pills.len() - 1);
    div()
        .absolute()
        .left(pxf(star.pills_left - vp.x))
        .top(pxf(star.pills_top - vp.y))
        .w(pxf(star.pills_width))
        .flex()
        .justify_center()
        .gap(pm::GAP)
        .opacity(star.opacity)
        .children(star.pills.iter().enumerate().map(|(k, p)| {
            let (bg, fg, bd) = p.kind.colors(t);
            let cut = cut == Some(k);
            div()
                .flex()
                .flex_none()
                .when(cut, |d| d.flex_initial().min_w_0())
                .items_center()
                .gap(pm::GAP)
                .h(pm::HEIGHT)
                .px(pm::PADDING_X)
                .rounded(radius::XS)
                .border_1()
                .border_color(bd)
                .bg(ground(t).blend(bg))
                .text_color(fg)
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::PILL)
                .whitespace_nowrap()
                .child(Icon::new(p.kind.icon()).size(pm::ICON).color(fg))
                .map(|d| {
                    if cut {
                        d.child(div().min_w_0().truncate().child(p.text.clone()))
                    } else {
                        d.child(p.text.clone())
                    }
                })
        }))
        .into_any_element()
}

/// Whether lanes `lanes_height` tall do not fit a canvas `height` tall (the horizontal
/// scrollbar's band and a pixel of rounding left out), so the wheel moves through them.
pub(crate) fn lanes_taller_than(lanes_height: f64, height: f64) -> bool {
    lanes_height - height > 0.5
}

/// The vertical scroll that keeps a lane's row centre `y` in view: unchanged while the row
/// sits inside the viewport with half a lane of margin, else the row centred.
pub(crate) fn keep_in_view(scroll_y: f64, y: f64, lh: f64, height: f64) -> f64 {
    let (top, bottom) = (scroll_y + lh / 2.0, scroll_y + height - lh / 2.0);
    if top <= bottom && (top..=bottom).contains(&y) {
        scroll_y
    } else {
        y - height / 2.0
    }
}

/// The vertical scroll after the viewport's height went from `before` to `height`: a row (its
/// centre `y`, `lh` high) that was in view stays whole above the horizontal scrollbar. One that
/// was out of view stays there, because it was scrolled away.
pub(crate) fn still_in_view(scroll_y: f64, y: f64, lh: f64, before: f64, height: f64) -> f64 {
    if (scroll_y..=scroll_y + before).contains(&y) {
        scroll_y.max(y + lh / 2.0 + SCROLLBAR_BAND - height)
    } else {
        scroll_y
    }
}

/// The colour of lane `lane` (the drag preview and the lane bar).
pub(crate) fn lane_rgba(s: &AppState, lane: usize, t: &Theme) -> gpui::Rgba {
    crate::plan::lane_color(s, lane, t)
}

/// Debug name of a lane row, by its position among the visible lanes (TS `rows[k]`).
pub(crate) fn lane_row_selector(k: usize) -> String {
    format!("lane-row-{k}")
}
