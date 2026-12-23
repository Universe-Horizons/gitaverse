//! The `Universe` view: the commit graph of a repository.
//!
//! Time runs from top to bottom, one row per commit, the newest on top. The text of a commit
//! stands at the left (time, author, summary, names) and beside it one vertical line per branch,
//! with commits drawn as stars sized by how much they changed. The view reads the store's state
//! once per render, plans the visible rows ([`crate::plan`]) over the store's
//! [`History`], paints lines, glows and star bodies on a GPUI canvas (the private `paint` module)
//! and lays out elements only for what is on screen: the rows ([`rows`]), their pills
//! ([`pills`]), the stars' hover areas and the line of titles ([`titles`]).
//!
//! A row is an item of the list "Commit graph": a click picks it, a right-click opens the
//! commit's menu, and dragging pans. Only pointing at a star lights its lineage and, after
//! [`GRAPH_TIP_DELAY`], shows its card; pointing at a line names its branch. The wheel moves
//! through time, Shift with the wheel moves the lanes when they don't all fit, Ctrl or ⌘ with the
//! wheel zooms on the pointer. The store's view hooks (bring a commit into view, focus the
//! search, copy text) are registered by this view; `gitaverse-desktop` registers none of its own.

pub mod header;
pub mod pills;
pub mod rows;
mod scroll;
pub mod titles;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gitaverse_kernel::Release;
use gitaverse_ui_model::graph::{churn_known, clamp_zoom};
use gitaverse_ui_model::history::days::Clock;
use gitaverse_ui_model::history::geometry::{HistoryLayout, Scroll, row_height};
use gitaverse_ui_model::history::{History, Row, Standing};
use gitaverse_ui_model::{
    AppState, AppStore, ContextMenu, Selection, Shared, ToastAction, ToastOptions, ViewHooks,
};
use gitaverse_ui_theme::metrics::{font, frame, line_height, radius, scrollbar, space};
use gitaverse_ui_theme::widgets::{DelayedShow, GRAPH_TIP_DELAY, MeasuredWidth};
use gitaverse_ui_theme::{Avatar, Icon, StoreHandle, Theme, css_color, fonts, palette, theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClickEvent,
    ClipboardItem, Context, DragMoveEvent, ElementId, Entity, FocusHandle, Focusable, Font,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, Role, ScrollWheelEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TextRun,
    WeakEntity, Window, anchored, canvas, deferred, div, linear_color_stop, linear_gradient, point,
    px, relative,
};
use gpui_component::input::{InputEvent, InputState};

use self::pills::LaneDrag;
use self::scroll::{Thumb, centred, edge_speed, nearest, still_in_view};
use crate::index::GraphIndex;
use crate::mailbox::{HookRequest, Mailbox};
use crate::metrics::{rows as rm, tip as tm};
use crate::names::{NameKind, TextRole};
use crate::paint::{Thumbs, paint_frame, pxf};
use crate::plan::{
    FramePlan, PlanInput, RowKind, View, layout_of, line_title, now_for, plan_frame, row_count,
};
use crate::tooltip::{TipAnchor, TipChurn, TipContent, TipOf, tip_content, tooltip_position};

/// The rows a panel beside or below the graph always leaves in view.
const LEAST_ROWS: f32 = 4.0;

/// The least height the graph keeps when the pane below it grows: its header, the line of titles
/// and four rows at `zoom`.
pub fn least_height(zoom: f64) -> Pixels {
    frame::PANE_HEAD + rm::TITLES + pxf(row_height(zoom)) * LEAST_ROWS
}
/// A pointer drag pans once it moved this far (TS `Math.abs(dx) > 4`).
const PAN_THRESHOLD: f32 = 4.0;
/// Zoom factor of one wheel step with Ctrl or ⌘ (TS `1.1`).
const WHEEL_ZOOM: f64 = 1.1;
/// Zoom factor of the zoom buttons (TS `1.2`).
const BUTTON_ZOOM: f64 = 1.2;
/// The halo pulses with this period (TS `gaHalo 2.2s`).
const HALO_PERIOD: Duration = Duration::from_millis(2200);
/// The tooltip fades in over this time (TS `gaFadeIn 0.12s`).
const TIP_FADE: Duration = Duration::from_millis(120);
/// Pixels per wheel line when the platform reports lines.
const WHEEL_LINE: f32 = 20.0;
/// A star is pointed at in at least this many pixels, however small it is drawn.
const MIN_TARGET: f64 = 16.0;
/// A line is pointed at this far from its middle.
const LINE_REACH: f64 = 5.0;
/// While a pill is dragged near an edge, the list moves once per this time.
const EDGE_TICK: Duration = Duration::from_millis(16);
/// The lanes shown beyond a star that was brought into view sideways.
const LANES_BEYOND: f64 = 2.0;
/// How much of the starry background the ground behind the text covers.
const TEXT_GROUND_ALPHA: f32 = 0.85;
/// Where that ground starts to fade out, of its width.
const TEXT_GROUND_FADE: f32 = 0.8;

/// The rows rest this long before the sizes that are missing near them are asked for.
const SIZES_PAUSE: Duration = Duration::from_millis(150);

/// Minutes east of UTC at a time in milliseconds since the Unix epoch.
type OffsetMinutes = Rc<dyn Fn(i64) -> i64>;

/// A pointer drag on the canvas, like a map.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pan {
    start: gpui::Point<Pixels>,
    scroll: Scroll,
    moved: bool,
}

/// What to bring into view in the next frame.
#[derive(Debug, Clone, PartialEq)]
struct Reveal {
    target: Selection,
    /// Also its row, else only its star, sideways.
    row: bool,
}

/// Where the pointer rests to light a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaneSpot {
    /// The pill of a lane.
    Pill(usize),
    /// The mark over a lane.
    Mark {
        /// The lane.
        lane: usize,
        /// The mark's column.
        column: usize,
    },
}

impl LaneSpot {
    fn lane(self) -> usize {
        let (Self::Pill(lane) | Self::Mark { lane, .. }) = self;
        lane
    }

    /// Whether the spot is on screen.
    fn is_in(self, plan: &FramePlan) -> bool {
        match self {
            Self::Pill(lane) => plan.rows.iter().any(|row| {
                row.names
                    .shown
                    .iter()
                    .any(|n| matches!(n.name.kind, NameKind::Own { lane: li, .. } if li == lane))
            }),
            Self::Mark { lane, column } => plan
                .marks
                .iter()
                .any(|m| (m.lane, m.column) == (lane, column)),
        }
    }
}

/// Which scrollbar is dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Rows,
    Lanes,
}

/// A drag of a scrollbar's thumb: the pointer's start, the scroll then, and the content pixels
/// one pixel of the track stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ThumbDrag {
    axis: Axis,
    start: gpui::Point<Pixels>,
    scroll: Scroll,
    ratio: f64,
}

/// The rows on screen: while they are the same, no size near them is looked for again.
struct SeenRows {
    tab: Option<String>,
    history: Arc<History>,
    rows: Range<usize>,
}

impl SeenRows {
    fn is(&self, s: &AppState, history: &Arc<History>, rows: &Range<usize>) -> bool {
        self.rows == *rows
            && Arc::ptr_eq(&self.history, history)
            && self.tab.as_deref() == s.active_tab().map(|t| t.id.as_str())
    }
}

/// What the view keeps between renders that only depends on the history: the index, the
/// lineage of the hovered commit and the search count.
#[derive(Default)]
struct Cache {
    src: Option<Arc<AppState>>,
    index: Arc<GraphIndex>,
    history: Arc<History>,
    lineage: Option<(String, Arc<Vec<bool>>)>,
    count: Option<(String, String)>,
}

impl Cache {
    /// Rebuilds the index when the commits changed since the last render. The commits are a
    /// copy-on-write list (`Shared`): a state change that did not touch them keeps the same
    /// list, recognised by pointer without walking the history (a hover or a keystroke with
    /// 100,000 commits, and a selection or a size load: those go to `AppState::extras`); a new
    /// list with the same commits (a refresh that changed nothing) still keeps the index.
    fn refresh(&mut self, s: &Arc<AppState>, history: Arc<History>) {
        let same = self.src.as_ref().is_some_and(|prev| {
            Arc::ptr_eq(prev, s)
                || ((Shared::ptr_eq(&prev.commits, &s.commits) || prev.commits == s.commits)
                    && (Shared::ptr_eq(&prev.folds, &s.folds) || prev.folds == s.folds))
        });
        if !same {
            self.index = Arc::new(GraphIndex::new(&s.commits, &s.folds));
            self.lineage = None;
            self.count = None;
        }
        self.history = history;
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
    search_hint: SharedString,
    /// The width of the search input, which its hint follows.
    search_width: MeasuredWidth,
    focus: FocusHandle,
    tip: DelayedShow<TipAnchor>,
    cache: Cache,
    /// The local time zone, for the Time column.
    offset: OffsetMinutes,
    scroll: Scroll,
    /// The tab the rows of the last frame belong to: another one starts at its top.
    tab: Option<String>,
    reveal: Option<Reveal>,
    /// Set while a click on a row picks: the list then stays where it is.
    picking: Arc<AtomicBool>,
    /// The branch whose pill had the last click.
    clicked: Option<String>,
    /// The pill or the mark under the pointer, and the short pause before it lights its branch.
    lane_spot: Option<LaneSpot>,
    lane_pause: Option<Task<()>>,
    /// The columns of the last frame, and the height of its rows' area once it was measured.
    layout: Option<HistoryLayout>,
    height: Option<f64>,
    /// The rows' area in the last frame, in window pixels.
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The view's own width, which the header's words follow.
    width: MeasuredWidth,
    pan: Option<Pan>,
    thumb: Option<ThumbDrag>,
    suppress_click: bool,
    /// Zooming keeps the time at this height of the view in place; the top one otherwise.
    zoom_at: f64,
    /// The branch line under the pointer.
    line: Option<Standing>,
    /// Moves the list while a pill is dragged near its top or bottom edge.
    edge: Option<Task<()>>,
    edge_speed: f64,
    /// The rows whose sizes were looked at, and the short pause before the missing ones load.
    seen: Option<SeenRows>,
    sizes_pause: Option<Task<()>>,
    mailbox: Arc<Mailbox>,
    _registration: Release,
    _hooks: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl std::fmt::Debug for Universe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Universe")
            .field("scroll", &self.scroll)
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

/// Measures texts with the fonts the rows are drawn in.
fn measurer(window: &Window) -> impl Fn(TextRole, &str) -> f64 {
    move |role, text| {
        let (family, weight, size) = match role {
            TextRole::Summary => (fonts::SANS, FontWeight::NORMAL, font::BODY),
            TextRole::Title => (fonts::SANS, font::SEMIBOLD, font::BODY),
            TextRole::Folder => (fonts::SANS, FontWeight::NORMAL, font::CODE),
            TextRole::Name => (fonts::SANS, font::SEMIBOLD, font::CODE),
            TextRole::Mono => (fonts::MONO, font::MEDIUM, font::CAPTION),
            TextRole::Head => (fonts::MONO, font::SEMIBOLD, font::PILL),
        };
        let run = TextRun {
            len: text.len(),
            font: Font {
                weight,
                ..gpui::font(family)
            },
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().layout_line(text, size, &[run], None);
        f64::from(f32::from(line.width))
    }
}

/// The id of the tab `s` shows.
fn tab_of(s: &AppState) -> Option<String> {
    s.active_tab().map(|t| t.id.clone())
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
        let search = cx.new(|cx| InputState::new(window, cx));
        let on_search = cx.subscribe(&search, |this: &mut Self, input, ev: &InputEvent, cx| {
            // The narrowest header makes room for the search while it has the focus.
            if matches!(ev, InputEvent::Focus | InputEvent::Blur) {
                cx.notify();
            }
            if let InputEvent::PressEnter { shift, .. } = ev {
                this.store.read(cx).store().step_match(!shift);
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
        let picking = Arc::new(AtomicBool::new(false));
        let hooks = {
            let scroll = Arc::clone(&mailbox);
            let picking = Arc::clone(&picking);
            let focus = Arc::clone(&mailbox);
            let copy = Arc::clone(&mailbox);
            ViewHooks {
                scroll_to: Some(Arc::new(move |target| {
                    let target = target.clone();
                    scroll.send(if picking.load(Ordering::Relaxed) {
                        HookRequest::ShowStar(target)
                    } else {
                        HookRequest::ScrollTo(target)
                    });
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
            tab: tab_of(&store.read(cx).state()),
            store,
            search,
            search_hint: SharedString::default(),
            search_width: MeasuredWidth::default(),
            focus: cx.focus_handle(),
            tip: DelayedShow::new(),
            cache: Cache::default(),
            offset: Rc::new(|_| 0),
            scroll: Scroll::default(),
            reveal: None,
            picking,
            clicked: None,
            lane_spot: None,
            lane_pause: None,
            layout: None,
            height: None,
            canvas_bounds: Rc::new(Cell::new(None)),
            width: MeasuredWidth::default(),
            pan: None,
            thumb: None,
            suppress_click: false,
            zoom_at: 0.0,
            line: None,
            edge: None,
            edge_speed: 0.0,
            seen: None,
            sizes_pause: None,
            mailbox,
            _registration: registration,
            _hooks: hooks_task,
            _subscriptions: vec![on_search],
        }
    }

    /// Sets the local time zone of the Time column: minutes east of UTC at a time in
    /// milliseconds since the Unix epoch. Without it the times are in UTC.
    pub fn set_utc_offset(
        &mut self,
        offset: impl Fn(i64) -> i64 + 'static,
        cx: &mut Context<'_, Self>,
    ) {
        self.offset = Rc::new(offset);
        cx.notify();
    }

    /// The commit whose card shows, if any.
    pub fn tooltip_commit(&self) -> Option<&str> {
        match &self.tip.shown()?.of {
            TipOf::Commit(id) => Some(id),
            TipOf::Line(_) => None,
        }
    }

    /// The name of the branch line whose tooltip shows, if any.
    pub fn tooltip_line(&self) -> Option<&str> {
        match &self.tip.shown()?.of {
            TipOf::Commit(_) => None,
            TipOf::Line(title) => Some(title),
        }
    }

    /// Whether a tooltip waits for its delay.
    pub fn tooltip_pending(&self) -> bool {
        self.tip.is_pending()
    }

    /// How far the graph is scrolled.
    pub fn scroll(&self) -> Scroll {
        self.scroll
    }

    /// The columns of the last frame.
    pub fn layout(&self) -> Option<&HistoryLayout> {
        self.layout.as_ref()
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

    /// The size of the rows' area: the last frame's bounds, or the window before the first frame
    /// (an upper bound, so nothing that may show is left out).
    fn viewport_size(&self, window: &Window) -> (f64, f64) {
        let size = self
            .canvas_bounds
            .get()
            .map_or_else(|| window.viewport_size(), |b| b.size);
        (
            f64::from(f32::from(size.width)),
            f64::from(f32::from(size.height)),
        )
    }

    /// `at` inside the rows' area.
    fn local(&self, at: gpui::Point<Pixels>) -> (f64, f64) {
        let origin = self.origin();
        (
            f64::from(f32::from(at.x - origin.x)),
            f64::from(f32::from(at.y - origin.y)),
        )
    }

    fn origin(&self) -> gpui::Point<Pixels> {
        self.canvas_bounds
            .get()
            .map_or(point(px(0.0), px(0.0)), |b| b.origin)
    }

    fn hide_tip(&mut self, cx: &mut Context<'_, Self>) {
        self.line = None;
        if self.tip.hide() {
            cx.notify();
        }
    }

    /// Zooms by `factor`, keeping the time under `pointer` (window y) or at the top in place.
    fn zoom_by(&mut self, factor: f64, pointer: Option<Pixels>, cx: &mut Context<'_, Self>) {
        let app = self.app(cx);
        let z0 = app.state().zoom;
        let z = clamp_zoom(z0 * factor);
        if (z - z0).abs() < 0.001 {
            return;
        }
        self.zoom_at = pointer.map_or(0.0, |y| self.local(point(px(0.0), y)).1);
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
                HookRequest::ScrollTo(target) => {
                    self.reveal = Some(Reveal { target, row: true });
                    cx.notify();
                }
                HookRequest::ShowStar(target) => {
                    self.reveal = Some(Reveal { target, row: false });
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

    /// Settles where the view stands for this frame: another tab starts at its top, zooming
    /// keeps its anchor, new commits push nothing away, and what was asked for comes into view.
    fn settle(
        &mut self,
        s: &Arc<AppState>,
        history: Arc<History>,
        clock: &Clock<'_>,
        window: &Window,
    ) -> View {
        let (width, height) = self.viewport_size(window);
        let layout = layout_of(s, &history, clock, width);
        let tab = tab_of(s);
        if self.tab != tab {
            self.tab = tab;
            self.scroll = Scroll::default();
            self.reveal = Some(Reveal {
                target: s.sel.clone(),
                row: true,
            });
        } else if let Some(before) = self.layout {
            self.keep_rows(s, &history, before.row);
            if (before.row - layout.row).abs() > f64::EPSILON {
                let at = std::mem::take(&mut self.zoom_at);
                self.scroll.rows = (self.scroll.rows + at) / before.row * layout.row - at;
            }
        }
        self.cache.refresh(s, history);
        let history = &self.cache.history;

        let picked = match &s.sel {
            Selection::Wip => history.wip_place(),
            Selection::Commit(id) => self
                .cache
                .index
                .position(s.drawn_id(id))
                .and_then(|pos| history.place(pos)),
        };
        // A panel that opens below, or its divider dragged up, does not cover the picked row.
        let measured = self.canvas_bounds.get().is_some();
        let before = std::mem::replace(&mut self.height, measured.then_some(height));
        if let (Some(before), Some(place)) = (before, picked)
            && height < before
        {
            let top = layout.row_y(place.row, 0.0) - layout.row / 2.0;
            self.scroll.rows = still_in_view(self.scroll.rows, top, layout.row, before, height);
        }
        if measured && let Some(Reveal { target, row }) = self.reveal.take() {
            let place = match &target {
                Selection::Wip => {
                    // The working changes are at the top, and so is a repository that has just been
                    // opened, also with HEAD's branch hidden.
                    if row {
                        self.scroll.rows = 0.0;
                    }
                    history.wip_place()
                }
                Selection::Commit(id) => self
                    .cache
                    .index
                    .position(s.drawn_id(id))
                    .and_then(|pos| history.place(pos)),
            };
            if let Some(place) = place {
                if row {
                    let top = layout.row_y(place.row, 0.0) - layout.row / 2.0;
                    self.scroll.rows = centred(self.scroll.rows, top, layout.row, height);
                }
                // The eye follows the lines: they move no further than it takes.
                let x = layout.column_x(place.column, 0.0) - layout.lanes.x;
                self.scroll.lanes = nearest(
                    self.scroll.lanes,
                    x - layout.star / 2.0,
                    layout.star,
                    layout.lanes.width,
                    LANES_BEYOND * layout.gap,
                );
            }
        }
        let count = row_count(s, &self.cache.history);
        self.scroll = Scroll {
            rows: self
                .scroll
                .rows
                .clamp(0.0, layout.max_scroll(height - lanes_bar(&layout), count)),
            lanes: self.scroll.lanes.clamp(0.0, layout.max_lanes_scroll()),
        };
        self.layout = Some(layout);
        View {
            scroll: self.scroll,
            width,
            height,
        }
    }

    /// With a changed history, keeps the commits on screen where they are. At the top it stays at
    /// the top, where the new ones come in.
    fn keep_rows(&mut self, s: &AppState, history: &Arc<History>, row: f64) {
        if self.scroll.rows <= 0.0 || Arc::ptr_eq(&self.cache.history, history) {
            return;
        }
        let Some(old) = self.cache.src.as_ref() else {
            return;
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a scroll position is above zero and far below 2^52"
        )]
        let first = (self.scroll.rows / row) as usize;
        let rows = self.cache.history.rows();
        let kept = (first..rows.len()).find_map(|at| match rows.get(at)? {
            Row::Commit(pos) => {
                let id = &old.commits.get(*pos)?.id;
                let place = history.place(history.position(s.drawn_id(id))?)?;
                Some((at, place.row))
            }
            _ => None,
        });
        if let Some((before, after)) = kept {
            #[expect(clippy::cast_precision_loss, reason = "rows are far below 2^52")]
            let moved = after as f64 - before as f64;
            self.scroll.rows += moved * row;
        }
    }

    /// Lets go of what the pointer rested on when the frame no longer has it: an element that is
    /// gone does not say that the pointer left it, and the rest of the graph would stay dimmed.
    fn forget_unseen(&mut self, s: &AppState, plan: &FramePlan, cx: &App) {
        if let Some(id) = &s.hover_node
            && !plan.stars.iter().any(|star| star.id == *id)
        {
            self.tip.hide();
            self.app(cx).update(|s| s.hover_node.take().is_some());
        }
        if self.lane_spot.is_some_and(|spot| !spot.is_in(plan)) {
            self.leave_lane(cx);
        }
    }

    /// When other rows are on screen, stops loading the sizes that are no longer near them. Those
    /// that are missing load once the rows rest: the background load has only the newest commits.
    fn look_for_sizes(&mut self, s: &AppState, plan: &FramePlan, cx: &mut Context<'_, Self>) {
        // Before the first frame the height is a guess.
        if self.height.is_none() || s.repo.is_none() {
            return;
        }
        let history = &self.cache.history;
        let rows = plan.layout.rows_in(
            plan.view.scroll.rows,
            plan.view.height,
            history.rows().len(),
        );
        if self.seen.as_ref().is_some_and(|l| l.is(s, history, &rows)) {
            return;
        }
        let near = without_size(s, history, &rows);
        self.seen = Some(SeenRows {
            tab: tab_of(s),
            history: Arc::clone(history),
            rows,
        });
        let app = self.app(cx);
        app.keep_sizes(&near);
        self.sizes_pause = app.misses_sizes(&near).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SIZES_PAUSE).await;
                let _ = this.update(cx, |this, cx| {
                    this.sizes_pause = None;
                    this.app(cx).load_sizes(&near);
                });
            })
        });
    }

    fn on_wheel(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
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
                self.zoom_by(factor, Some(ev.position.y), cx);
            }
        } else if dx.abs() > dy.abs() {
            self.scroll.lanes -= dx;
        } else if ev.modifiers.shift {
            // macOS sends Shift with the wheel as a sideways scroll, the others do not.
            self.scroll.lanes -= dy;
        } else {
            self.scroll.rows -= dy;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_pan_start(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.pan = Some(Pan {
            start: ev.position,
            scroll: self.scroll,
            moved: false,
        });
        self.suppress_click = false;
        self.clicked = None;
        cx.notify();
    }

    fn on_pan_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(mut pan) = self.pan else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let by = ev.position - pan.start;
        if f32::from(by.x).abs() > PAN_THRESHOLD || f32::from(by.y).abs() > PAN_THRESHOLD {
            pan.moved = true;
        }
        if pan.moved {
            self.hide_tip(cx);
            self.scroll = Scroll {
                rows: pan.scroll.rows - f64::from(f32::from(by.y)),
                lanes: pan.scroll.lanes - f64::from(f32::from(by.x)),
            };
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
        let by = ev.position - drag.start;
        match drag.axis {
            Axis::Rows => {
                self.scroll.rows = drag.scroll.rows + f64::from(f32::from(by.y)) * drag.ratio;
            }
            Axis::Lanes => {
                self.scroll.lanes = drag.scroll.lanes + f64::from(f32::from(by.x)) * drag.ratio;
            }
        }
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

    /// A pill moves over the rows: near the top or bottom edge the list moves along, also while
    /// the pointer rests there.
    fn on_drag_move(
        &mut self,
        ev: &DragMoveEvent<LaneDrag>,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let (_, y) = self.local(ev.event.position);
        let height = f64::from(f32::from(ev.bounds.size.height));
        self.edge_speed = if ev.bounds.contains(&ev.event.position) {
            edge_speed(y, height)
        } else {
            0.0
        };
        if self.edge_speed == 0.0 || self.edge.is_some() {
            return;
        }
        self.edge = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EDGE_TICK).await;
                let on = this.update(cx, |this, cx| {
                    let on = this.edge_speed != 0.0 && cx.has_active_drag();
                    if on {
                        this.scroll.rows += this.edge_speed;
                        // The pill under the pointer is another one now; the next move finds it.
                        this.app(cx).update(|s| s.drag_over.take().is_some());
                        cx.notify();
                    } else {
                        this.edge = None;
                    }
                    on
                });
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Opens the commit menu of `id` at a window position (TS `onContextMenu` of a star).
    fn open_commit_menu(&mut self, id: &str, at: gpui::Point<Pixels>, cx: &mut Context<'_, Self>) {
        self.hide_tip(cx);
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

    /// Shift+F10 on the focused graph opens the menu of the picked commit at its star.
    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let keystroke = &ev.keystroke;
        if !(keystroke.key == "f10" && keystroke.modifiers.shift) {
            return;
        }
        let s = self.store.read(cx).state();
        let Selection::Commit(id) = &s.sel else {
            return;
        };
        let place = self
            .cache
            .index
            .position(s.drawn_id(id))
            .and_then(|pos| self.cache.history.place(pos));
        let (Some(place), Some(layout)) = (place, self.layout) else {
            return;
        };
        let origin = self.origin();
        let at = point(
            origin.x + pxf(layout.column_x(place.column, self.scroll.lanes)),
            origin.y + pxf(layout.row_y(place.row, self.scroll.rows)),
        );
        self.open_commit_menu(id, at, cx);
        cx.stop_propagation();
    }

    /// The pointer moves over the rows: a branch's line between two stars says whose it is.
    fn on_pointer(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        if ev.pressed_button.is_some() {
            return;
        }
        let line = self.line_at(ev.position);
        if self.line == line {
            return;
        }
        self.line = line;
        let s = self.store.read(cx).state();
        let Some(at) = line else {
            // On a star its card is on the way: that one is left alone.
            if s.hover_node.is_none() && self.tip.hide() {
                cx.notify();
            }
            return;
        };
        let Some(l) = s.lanes.get(at.lane) else {
            return;
        };
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        #[expect(clippy::cast_possible_truncation, reason = "a few pixels")]
        let reach = LINE_REACH as f32;
        let anchor = TipAnchor {
            of: TipOf::Line(line_title(&s, &at, l)),
            left: x - reach,
            right: x + reach,
            top: y,
            bottom: y,
        };
        self.tip
            .schedule(anchor, GRAPH_TIP_DELAY, |v: &mut Self| &mut v.tip, cx);
    }

    /// Whether the lanes do not all fit and scroll sideways.
    fn lanes_overflow(&self) -> bool {
        self.layout.is_some_and(|l| lanes_bar(&l) > 0.0)
    }

    /// The branch whose line is at a window position, away from every star.
    fn line_at(&self, at: gpui::Point<Pixels>) -> Option<Standing> {
        let layout = self.layout?;
        let (x, y) = self.local(at);
        let column = layout.column_at(x, self.scroll.lanes)?;
        if (layout.column_x(column, self.scroll.lanes) - x).abs() > LINE_REACH {
            return None;
        }
        let row = layout.row_at(y, self.scroll.rows)?;
        let history = &self.cache.history;
        let star = match history.rows().get(row)? {
            Row::Wip => history.wip_place().map(|p| p.column),
            Row::Stash(i) => history.stash_column(*i),
            Row::Commit(pos) => history.place(*pos).map(|p| p.column),
        };
        if star == Some(column) {
            return None;
        }
        history.lane_at(column, row)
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
            let origin = self.origin();
            let anchor = TipAnchor {
                of: TipOf::Commit(id.to_owned()),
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

    /// The pointer comes to a pill or to a mark over a lane, or leaves it. When it rests there, the
    /// branch is lit and the others are dimmed; a pointer that only passes changes nothing.
    pub(crate) fn on_lane_hover(
        &mut self,
        spot: LaneSpot,
        hovered: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if !hovered {
            if self.lane_spot == Some(spot) {
                self.leave_lane(cx);
            }
            return;
        }
        self.leave_lane(cx);
        self.lane_spot = Some(spot);
        self.lane_pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GRAPH_TIP_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.app(cx).update(|s| {
                    s.hover_lane = Some(spot.lane());
                    true
                });
            });
        }));
    }

    fn leave_lane(&mut self, cx: &App) {
        self.lane_pause = None;
        if let Some(spot) = self.lane_spot.take() {
            // The left panel lights lanes too.
            self.app(cx)
                .update(|s| s.hover_lane.take_if(|li| *li == spot.lane()).is_some());
        }
    }

    /// Runs a pick that a click on a row, a star or a pill makes. The rows stay where they are: a
    /// list that moved would put another pill under the second click of a double-click.
    fn pick(&self, cx: &App, act: impl FnOnce(&AppStore)) {
        self.picking.store(true, Ordering::Relaxed);
        act(&self.app(cx));
        self.picking.store(false, Ordering::Relaxed);
    }

    /// Picks what a row shows.
    fn pick_row(&self, row: &RowKind, cx: &App) {
        self.pick(cx, |app| match row {
            RowKind::Wip => app.select_wip(),
            RowKind::Commit(id) => app.go_to_commit(id),
            RowKind::Stash(_) => {}
        });
    }

    /// Whether `ev` is the second click of a double-click on the pill of `branch`. The first one
    /// must have been on the same pill, whatever moved in between.
    fn is_second_click(&mut self, branch: &str, ev: &ClickEvent) -> bool {
        let first = self.clicked.take();
        // The keyboard checks a branch out from the left panel.
        if ev.is_keyboard() {
            return false;
        }
        if ev.click_count() >= 2 && first.as_deref() == Some(branch) {
            return true;
        }
        self.clicked = Some(branch.to_owned());
        false
    }

    /// Whether a click that ends now ended a pan: it picks nothing.
    fn click_was_pan(&self) -> bool {
        self.suppress_click || self.panning()
    }

    /// Offers to apply stash `i`.
    fn offer_stash(&self, i: usize, label: String, cx: &App) {
        let app = self.app(cx);
        let weak = Arc::downgrade(&app);
        app.toast(
            label,
            ToastOptions::default().and_actions(vec![ToastAction {
                label: "Apply".to_owned(),
                run: gitaverse_ui_model::Callback::new(move || {
                    if let Some(store) = weak.upgrade() {
                        store.pop(i);
                    }
                }),
            }]),
        );
    }
}

/// The commits of `rows` whose size is not known, then those of one screen below and above.
fn without_size(s: &AppState, history: &History, rows: &Range<usize>) -> Vec<String> {
    let all = history.rows();
    let screen = rows.len();
    let below = rows.end..(rows.end + screen).min(all.len());
    let above = rows.start.saturating_sub(screen)..rows.start;
    rows.clone()
        .chain(below)
        .chain(above.rev())
        .filter_map(|row| match all.get(row)? {
            Row::Commit(pos) => s.commits.get(*pos),
            _ => None,
        })
        .filter(|c| !churn_known(c, s.loaded_churn(&c.id)))
        .map(|c| c.id.clone())
        .collect()
}

/// The room the scrollbar of the lanes takes below the rows.
fn lanes_bar(layout: &HistoryLayout) -> f64 {
    if layout.max_lanes_scroll() > 0.5 {
        f64::from(f32::from(scrollbar::WIDTH))
    } else {
        0.0
    }
}

impl Render for Universe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let history = handle.store().history(&s);
        let t = *theme(cx);

        // Keep the search box in step with the state (Escape or the palette may change it).
        let typed = self.search.read(cx).value();
        if typed.as_ref() != s.search {
            let value = s.search.clone();
            self.search
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }

        let offset = Rc::clone(&self.offset);
        let clock = Clock {
            now_ms: now_for(&s, wall_clock_ms()),
            offset_minutes: &*offset,
        };
        let view = self.settle(&s, history, &clock, window);
        let related = self.cache.related(&s);
        let count = self.cache.count_label(&s);
        let plan = plan_frame(
            PlanInput {
                s: &s,
                history: &self.cache.history,
                index: &self.cache.index,
                related: related.as_deref().map(Vec::as_slice),
                theme: &t,
                clock,
                measure: &measurer(window),
            },
            view,
        );
        self.forget_unseen(&s, &plan, cx);
        self.look_for_sizes(&s, &plan, cx);

        let hint = header::search_hint(self.search_width.get(), &measurer(window));
        if self.search_hint != hint {
            self.search_hint = hint.clone();
            self.search
                .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        let head = header::header(self, &s, &count, &t, window, cx);
        let titles = titles::titles(self, &plan, &t, cx);
        let content = pxf(plan.layout.row) * as_f32(plan.count) + pxf(lanes_bar(&plan.layout));
        let graph = self.canvas_view(&s, plan, &t, cx);
        let tip = self.tooltip_card(&s, window, &t);

        // As tall as its rows, or as the room it gets (`StackPane`).
        div()
            .id("universe")
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .w_full()
            .min_h_0()
            .child(head)
            .child(titles)
            .child(
                div()
                    .id("graph-area")
                    .debug_selector(|| "graph-area".to_owned())
                    .flex()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_h_0()
                    .h(content)
                    .overflow_hidden()
                    .child(graph),
            )
            .children(tip)
    }
}

#[expect(clippy::cast_precision_loss, reason = "a height in pixels")]
fn as_f32(n: usize) -> f32 {
    n as f32
}

impl Universe {
    /// The rows with the painted lanes over them and the stars' hover areas on top.
    fn canvas_view(
        &mut self,
        s: &AppState,
        plan: FramePlan,
        tokens: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<AnyElement> = plan
            .rows
            .iter()
            .map(|row| rows::row(self, row, &plan.layout, s, tokens, cx))
            .chain(
                plan.older
                    .map(|top| rows::older_row(top, &plan.layout, &self.app(cx), tokens)),
            )
            .collect();
        let over = Self::lanes_view(s.zoom, &plan, tokens, cx);

        let (view, layout) = (plan.view, plan.layout);
        let inset = f64::from(f32::from(scrollbar::THUMB_INSET));
        let bar = lanes_bar(&plan.layout);
        let rows_thumb = Thumb::new(
            view.height - 2.0 * inset,
            view.height - bar,
            pxf64(plan.layout.row, plan.count),
            view.scroll.rows,
        );
        let lanes = plan.layout.lanes;
        let lanes_thumb = Thumb::new(
            lanes.width - 2.0 * inset,
            lanes.width,
            plan.layout.lanes_width,
            view.scroll.lanes,
        );
        let thumbs = Thumbs {
            rows: rows_thumb.map(|t| (inset + t.start, t.length)),
            lanes: lanes_thumb.map(|t| (lanes.x + inset + t.start, t.length)),
        };
        let bars = [
            (Axis::Rows, rows_thumb, thumbs.rows),
            (Axis::Lanes, lanes_thumb, thumbs.lanes),
        ]
        .into_iter()
        .filter_map(|(axis, thumb, at)| Some(Self::scrollbar(axis, thumb?.ratio, at?, cx)))
        .collect::<Vec<_>>();

        let bounds_cell = Rc::clone(&self.canvas_bounds);
        let entity: WeakEntity<Self> = cx.weak_entity();
        let panning = self.pan.is_some();
        let dragging_thumb = self.thumb.is_some();
        let painted = *tokens;
        let measured = entity.clone();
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
            move |bounds, (), window, _cx| {
                paint_frame(&plan, bounds, thumbs, &painted, window);
                if panning || dragging_thumb {
                    let moves = entity.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = moves.update(cx, |this, cx| {
                                this.on_thumb_move(ev, cx);
                                this.on_pan_move(ev, cx);
                            });
                        }
                    });
                    let ups = entity.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, cx| {
                        if phase == gpui::DispatchPhase::Bubble {
                            let _ = ups.update(cx, |this, cx| {
                                this.on_thumb_end(cx);
                                this.on_pan_end(cx);
                            });
                        }
                    });
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let ground = text_ground(&layout, tokens);
        let grabbing = self.panning();
        // Only the rows on screen have an element (§15.3); the list reports the whole loaded
        // history as its size and each item its place in it (§15.5), as virtualised lists do.
        let size = self.cache.history.rows().len();
        div()
            .id("graph-canvas")
            .debug_selector(|| "graph-canvas".to_owned())
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::List)
            .aria_label("Commit graph")
            .aria_size_of_set(size)
            .aria_description(
                "The newest commit is first. Down and Up go to the commit below and above, with Shift on the same branch, Left and Right to the lane beside it, Home and End to the branch's newest and oldest commit, Ctrl+Home and Ctrl+End to the graph's, Ctrl+G goes to a branch, Shift+F10 opens the commit menu.",
            )
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(grabbing, gpui::Styled::cursor_grabbing)
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pan_start))
            .on_mouse_move(cx.listener(Self::on_pointer))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !*inside && this.line.is_some() {
                    this.hide_tip(cx);
                }
            }))
            .on_drag_move::<LaneDrag>(cx.listener(Self::on_drag_move))
            .on_key_down(cx.listener(Self::on_key))
            .children(ground)
            .children(rows)
            .child(painter)
            .child(over)
            .children(bars)
    }

    /// What lies over the painted lanes: the ring of the working changes, the halo and the
    /// stars' hover areas. Nothing of it reaches over the text.
    fn lanes_view(
        zoom: f64,
        plan: &FramePlan,
        tokens: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let lanes = plan.layout.lanes;
        let halo = plan.halo.as_ref().map(|h| {
            let (x, y, base) = (pxf(h.cx - lanes.x), pxf(h.cy), pxf(h.size));
            let key = format!("halo-{}-{zoom}", h.id);
            div()
                .absolute()
                .rounded_full()
                .border_1()
                .border_color(h.color)
                .with_animation(
                    ElementId::Name(key.into()),
                    Animation::new(HALO_PERIOD)
                        .repeat()
                        .with_easing(css_ease_out),
                    move |el, delta| {
                        let d = base * (0.85 + 0.75 * delta);
                        el.w(d)
                            .h(d)
                            .left(x - d / 2.0)
                            .top(y - d / 2.0)
                            .opacity(0.9 * (1.0 - delta))
                    },
                )
        });
        let ring = plan.wip.map(|w| {
            let size = pxf(w.size);
            let band = |color: gpui::Rgba, spread| gpui::BoxShadow {
                color: color.into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: spread,
                inset: false,
            };
            div()
                .debug_selector(|| "wip-node".to_owned())
                .absolute()
                .left(pxf(w.cx - lanes.x) - size / 2.0)
                .top(pxf(w.cy) - size / 2.0)
                .size(size)
                .rounded_full()
                .border_1()
                .border_dashed()
                .border_color(w.color)
                .bg(if w.selected {
                    tokens.accent_soft
                } else {
                    tokens.bg
                })
                .when(w.selected, |d| {
                    d.shadow(vec![
                        band(tokens.accent, rm::WIP_RING_OUTER),
                        band(tokens.bg, rm::WIP_RING_INNER),
                    ])
                })
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(w.icon())
                        .size(size * rm::WIP_ICON_SHARE)
                        .color(w.color),
                )
        });
        let stashes = plan.stashes.iter().map(|st| {
            let name = format!("stash-{}", st.index);
            div()
                .debug_selector(move || name)
                .absolute()
                .left(pxf(st.cx - lanes.x) - rm::STASH_NODE / 2.0)
                .top(pxf(st.cy) - rm::STASH_NODE / 2.0)
                .size(rm::STASH_NODE)
        });
        let stars = plan.stars.iter().map(|star| {
            let d = star.drawn_size().max(MIN_TARGET);
            let at = Bounds::new(
                point(pxf(star.cx - d / 2.0), pxf(star.cy - d / 2.0)),
                gpui::size(pxf(d), pxf(d)),
            );
            let id = star.id.clone();
            let selector = format!("star-{id}");
            // Clicks go to the row below it.
            div()
                .id(ElementId::Name(selector.clone().into()))
                .debug_selector(move || selector)
                .absolute()
                .left(at.origin.x - pxf(lanes.x))
                .top(at.origin.y)
                .size(at.size.width)
                .rounded_full()
                .cursor_pointer()
                .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                    this.on_star_hover(&id, at, *hovered, cx);
                }))
        });
        div()
            .absolute()
            .left(pxf(lanes.x))
            .top_0()
            .w(pxf(lanes.width))
            .h_full()
            .overflow_hidden()
            .children(halo)
            .children(ring)
            .children(stashes)
            .children(stars)
            .into_any_element()
    }

    /// The area of a scrollbar's thumb that takes the pointer (a convenience: the keys reach
    /// every commit and every lane, so it takes no focus).
    fn scrollbar(
        axis: Axis,
        ratio: f64,
        (start, length): (f64, f64),
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let (id, label) = match axis {
            Axis::Rows => ("rows-scrollbar", "History scrollbar"),
            Axis::Lanes => ("lanes-scrollbar", "Branches scrollbar"),
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(Role::ScrollBar)
            .aria_label(label)
            .absolute()
            .map(|d| match axis {
                Axis::Rows => d
                    .right_0()
                    .top(pxf(start))
                    .w(scrollbar::WIDTH)
                    .h(pxf(length)),
                Axis::Lanes => d
                    .bottom_0()
                    .left(pxf(start))
                    .h(scrollbar::WIDTH)
                    .w(pxf(length)),
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.hide_tip(cx);
                    this.thumb = Some(ThumbDrag {
                        axis,
                        start: ev.position,
                        scroll: this.scroll,
                        ratio,
                    });
                    cx.notify();
                }),
            )
            // Letting go of it is no click on the row below.
            .on_click(|_, _, cx| cx.stop_propagation())
            .into_any_element()
    }

    /// The floating card of the hovered star, or the name of the line under the pointer.
    fn tooltip_card(&self, s: &AppState, window: &Window, t: &Theme) -> Option<AnyElement> {
        let anchor = self.tip.shown()?;
        let size = window.viewport_size();
        let (id, card, at) = match &anchor.of {
            TipOf::Commit(id) => {
                let content = tip_content(s, id, wall_clock_ms())?;
                let at = tooltip_position(anchor, f32::from(size.width), f32::from(size.height));
                (
                    id.clone(),
                    tooltip_card(&content, t),
                    point(px(at.left), px(at.top)),
                )
            }
            TipOf::Line(title) => (
                title.clone(),
                line_card(title, t),
                point(
                    px(anchor.right) + space::PX8,
                    px(anchor.bottom) + space::PX8,
                ),
            ),
        };
        let card = card.with_animation(
            ElementId::Name(format!("tip-{id}").into()),
            Animation::new(TIP_FADE),
            |el, delta| el.opacity(delta).mt(px(tm::FADE_SHIFT * (1.0 - delta))),
        );
        Some(
            deferred(anchored().position(at).child(card))
                .with_priority(2)
                .into_any_element(),
        )
    }
}

/// A ground behind the text that covers the dots of the starry background, which look like
/// punctuation between words. It fades out towards the lanes, where the stars belong.
fn text_ground(layout: &HistoryLayout, t: &Theme) -> Option<gpui::Div> {
    let stop = |alpha: f32, at: f32| {
        let a = t.bg.a * alpha;
        linear_color_stop(gpui::Rgba { a, ..t.bg }, at)
    };
    // Only the dark theme has dots.
    (t.star.a > 0.0).then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(pxf(layout.lanes.x))
            .bg(linear_gradient(
                90.0,
                stop(TEXT_GROUND_ALPHA, TEXT_GROUND_FADE),
                stop(0.0, 1.0),
            ))
    })
}

#[expect(clippy::cast_precision_loss, reason = "rows are far below 2^52")]
fn pxf64(row: f64, count: usize) -> f64 {
    row * count as f64
}

/// The name of a branch beside its line.
fn line_card(title: &str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("line-tooltip")
        .debug_selector(|| "line-tooltip".to_owned())
        .role(Role::Tooltip)
        .aria_label(title.to_owned())
        .max_w(gitaverse_ui_theme::metrics::overlay::TOOLTIP_WIDTH)
        .px(space::PX8)
        .py(space::PX4)
        .rounded(radius::ROW)
        .border_1()
        .border_color(t.line2)
        .bg(t.raised)
        .shadow(t.shadow())
        .text_color(t.text)
        .text_size(font::CODE)
        .child(title.to_owned())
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
