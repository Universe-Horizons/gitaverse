//! [`ArchDiagram`]: what the chosen tab shows (ui-spec.md sections 4, 5, 10 and 15): the
//! Overview's cards, the canvas of the five diagram tabs with its corner controls, or the
//! Flows tab.
//!
//! The canvas draws `ArchView::layout`, or, while a transition moves it, the frame
//! `arch_frame` gives for the store's time. Every part is a card element at its rectangle
//! times the zoom being drawn (GPUI has no scale transform), with its opacity from
//! `highlight_frame`; the links are painted on one canvas under the cards from paths built once
//! per layout. The zoom is the state's; the pan offset is this view's.
//!
//! A diagram opens fitted to its canvas (the mock's `fitView`): the first time a tab's diagram
//! is drawn, whenever the shown tab or diagram changes, whenever the canvas's size changes and
//! when the shown diagram's layout is replaced, for as long as the user has not moved its view.
//! Dragging, the wheel, a zoom and scrolling to a part move it; from then on the view is the
//! user's until Fit or `0`. A diagram the user zoomed comes back at that zoom
//! (`ArchView::user_zoom`). Until the canvas knows its size nothing is drawn on it, so the
//! first frame with cards is the fitted one; the fitted zoom is drawn at once and handed to the
//! store in a deferred update. Fit, the zoom buttons and keys and scrolling to a part glide
//! (`glide_frame`), and so does a fit that follows a new layout of the same diagram; wheel zoom
//! and dragging follow the hand, and so does a pinch. While a fade, a transition or a glide
//! runs, each render asks for the next frame. Until the canvas is first used on a tab (a press,
//! the wheel, a pinch or a key) its bottom left corner shows how to move around.
//!
//! This view is embedded cached: the dots' timer never renders it.

mod card;
mod flows;
mod overview;
mod sequence;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::analysis::Move;
use gitaverse_ui_model::architecture::{
    AgeStep, ArchEdge, ArchLayout, ArchModel, ArchNode, ArchView, CANVAS_HINT, Diagram,
    EDGE_LIT_WIDTH, EDGE_WIDTH, ElementId, FlowLayout, FrameRef, LABEL_H, LABELS_TOOLTIP, LANE_GAP,
    LinkMark, NODE_STEPPED, Rect, Shape, Status, StatusFilter, Strength, Viewport, arch_frame,
    badge_fade, canvas_name, draws_label, edge_strength, frame_label_point, frame_link_marks,
    glide_frame, highlight, highlight_frame, is_canvas, label_point, label_scale, label_text,
    level_of_detail, link_marks, motion_on, node_strength, placeholder_text, pulse_glow,
    status_word,
};
use gitaverse_ui_model::{ARCH_ZOOM_MAX, ARCH_ZOOM_MIN, AppState, AppStore};
use gitaverse_ui_theme::metrics::{control, font, radius, space};
use gitaverse_ui_theme::widgets::{Button, ChipButton, IconButton, empty_state, static_text};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PinchEvent, Pixels, Point, Render, Role, ScrollHandle, ScrollWheelEvent,
    SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, canvas,
    div, prelude::FluentBuilder as _, px,
};

use crate::labels::{FIT, LABELS, ZOOM_GROUP, ZOOM_IN, ZOOM_OUT};
use crate::paint::{
    EdgePath, Mapping, Stroke, alpha, layer_fill, paint_edge, solid, status_color, status_glyph,
};
use crate::sizes::{
    BORDER, CORNER_CLEAR, CORNER_INSET, HEADING_GAP_SPARE, HEADING_LINE, HINT_GAP, LABEL_BOX,
    LINK_ALPHA, LINK_LIT_ALPHA, LINK_MARK, LINK_MARK_ICON, LINK_MARK_MIN_ZOOM, PAN_THRESHOLD,
    REMOVED_ALPHA, REMOVED_LINK_WIDTH, STATUS_LINK_WIDTH, WHEEL_LINE, WHEEL_ZOOM, ZOOM_TEXT,
    f32_of, heading_font, scaled, zoomed,
};

use self::card::{CardSpec, card};
pub(crate) use self::sequence::PlaceCell;
use self::sequence::SequenceGeometry;
use crate::view::text_width;

/// The largest zoom Fit chooses (the mock's `fitView`): a small diagram is not blown up.
const FIT_MAX: f64 = 1.25;
/// How far from the canvas's edge a part is kept when the picture scrolls to it (the mock's
/// `reveal_`).
const REVEAL_MARGIN: f32 = 12.0;
/// Where a picture larger than the canvas starts after Fit (the mock's `fitView`).
const FIT_EDGE: f32 = 8.0;
/// The smallest zoom the automatic fit chooses (the mock's floor), so that names still read;
/// Fit and `0` go down to the real fit.
const AUTO_FIT_MIN: f64 = 0.50;

/// A glide of the picture (ui-spec.md section 15.7): from where it was on screen to the zoom
/// `to_zoom` and the offset `(to_x, to_y)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Glide {
    from: Viewport,
    to_zoom: f64,
    to_x: f32,
    to_y: f32,
    started_ms: i64,
}

impl Glide {
    fn to(self) -> Viewport {
        Viewport {
            zoom: self.to_zoom,
            x: self.to_x,
            y: self.to_y,
        }
    }
}

/// Who places a diagram's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// The view fits it by itself, with the mock's floor.
    Fit,
    /// The view fits it by itself exactly, as Fit did last (no floor): a resize does not jump
    /// to 50 %.
    ExactFit,
    /// The user moved it (a drag, the wheel, a zoom, a scroll to a part): it stays where they
    /// left it until Fit.
    User,
}

/// What the picture was last placed for: the tab (its key), the diagram, the layout, the
/// canvas's size and the corner controls' size.
#[derive(Debug, Clone)]
struct Placed {
    tab: Option<String>,
    diagram: Diagram,
    layout: Arc<ArchLayout>,
    size: (f32, f32),
    corner: (f32, f32),
}

/// A drag of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pan {
    start: Point<Pixels>,
    offset: (f32, f32),
    moved: bool,
}

/// What the last render drew, for the tests (the test platform reads no pixels back).
#[derive(Debug, Clone, Default, PartialEq)]
struct Drawn {
    zoom: f64,
    offset: (f32, f32),
    opacity: HashMap<String, f32>,
    /// The opacity each link was painted at, by its key.
    links: HashMap<String, f32>,
    /// The zoom and the offset of the first frame with cards since the diagram was shown.
    first: Option<(f64, (f32, f32))>,
}

/// A part to draw at one moment.
struct DrawNode<'a> {
    node: &'a ArchNode,
    /// Its index in the view's layout; `None` for a part that only leaves.
    index: Option<usize>,
    rect: Rect,
    opacity: f32,
}

/// A link to draw at one moment.
struct DrawEdge<'a> {
    edge: &'a ArchEdge,
    index: Option<usize>,
    path: usize,
    opacity: f32,
}

/// The diagram of the active tab's Architecture.
pub struct ArchDiagram {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    details_focus: FocusHandle,
    offset: (f32, f32),
    glide: Option<Glide>,
    pan: Option<Pan>,
    suppress_click: bool,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The corner controls' bounds, measured in the same frames as the canvas: a fit keeps the
    /// cards clear of them.
    corner: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The tab and diagram the canvas's size was last measured for: a diagram that comes on
    /// screen measures its canvas before it draws anything.
    measured_for: Option<(Option<String>, Diagram)>,
    placed: Option<Placed>,
    /// Who places the shown diagram's view.
    hold: Hold,
    /// A zoom this view chose and handed to the store in a deferred update: drawn until the
    /// state agrees.
    pending_zoom: Option<f64>,
    /// The last render drew the picture (the canvas knew its size): the dots draw only then.
    showing: bool,
    paths: Option<(Arc<ArchLayout>, Rc<Vec<EdgePath>>)>,
    paths_built: usize,
    /// The Flows tab: the shapes of the shown sequence's lines, built once per laid-out
    /// sequence.
    sequence: Option<(Arc<FlowLayout>, Rc<SequenceGeometry>)>,
    sequences_built: usize,
    /// Where the sequence's canvas was last painted, for the dots.
    sequence_place: PlaceCell,
    /// How far the shown sequence is scrolled across, and the flow it is for.
    sequence_scroll: (Option<ElementId>, ScrollHandle),
    renders: usize,
    revealed: (Option<ElementId>, Option<ElementId>),
    drawn: Drawn,
    _subscriptions: Vec<Subscription>,
}

impl ArchDiagram {
    /// The diagram over `store`; a second Enter on the canvas moves the focus to
    /// `details_focus` (the details panel).
    pub fn new(
        store: Entity<StoreHandle>,
        details_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, |this, _, cx| {
                this.app_store(cx).set_arch_canvas_focus(true);
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.app_store(cx).set_arch_canvas_focus(false);
            }),
        ];
        Self {
            store,
            focus,
            details_focus,
            offset: (0.0, 0.0),
            glide: None,
            pan: None,
            suppress_click: false,
            bounds: Rc::new(Cell::new(None)),
            corner: Rc::new(Cell::new(None)),
            measured_for: None,
            placed: None,
            hold: Hold::Fit,
            pending_zoom: None,
            showing: false,
            paths: None,
            paths_built: 0,
            sequence: None,
            sequences_built: 0,
            sequence_place: Rc::new(Cell::new(None)),
            sequence_scroll: (None, ScrollHandle::new()),
            renders: 0,
            revealed: (None, None),
            drawn: Drawn::default(),
            _subscriptions: subscriptions,
        }
    }

    /// How many times this view rendered (tests: the dots' ticks never render it).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// How many times the links' paths were built from a layout's routes (once per layout:
    /// hover, selection and zoom never build them again).
    pub fn paths_built(&self) -> usize {
        self.paths_built
    }

    /// How many times the shapes of a sequence's lines were built (once per laid-out sequence:
    /// hover, focus, selection and the keyboard never build them again).
    pub fn sequences_built(&self) -> usize {
        self.sequences_built
    }

    /// The scroll handle of the shown sequence: how far it is scrolled across and how far it
    /// can be (its `max_offset` is zero while the whole sequence fits the pane).
    pub fn sequence_scroll(&self) -> ScrollHandle {
        self.sequence_scroll.1.clone()
    }

    /// The cell the sequence's canvas writes where it was painted into (the dots read it).
    pub(crate) fn sequence_place(&self) -> PlaceCell {
        Rc::clone(&self.sequence_place)
    }

    /// The canvas's focus handle (the keyboard's part is its active descendant).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The zoom the last render drew the cards at (during a glide, the glide's).
    pub fn drawn_zoom(&self) -> f64 {
        self.drawn.zoom
    }

    /// The pan offset the last render drew the picture at.
    pub fn drawn_offset(&self) -> (f32, f32) {
        self.drawn.offset
    }

    /// The zoom and the pan offset of the first frame that drew cards since the shown diagram
    /// came on screen; `None` before.
    pub fn first_drawn(&self) -> Option<(f64, (f32, f32))> {
        self.drawn.first
    }

    /// Whether the user moved the shown diagram's view (it is no longer fitted by itself).
    pub fn user_moved(&self) -> bool {
        self.hold == Hold::User
    }

    /// The opacity the last render painted the card of `key` with; `None` when it drew no such
    /// card.
    pub fn card_opacity(&self, key: &str) -> Option<f32> {
        self.drawn.opacity.get(key).copied()
    }

    /// The opacity the last render painted the link of `key` at (the highlight's strength times
    /// a transition's); `None` when it drew no such link.
    pub fn link_opacity(&self, key: &str) -> Option<f32> {
        self.drawn.links.get(key).copied()
    }

    /// Whether a glide is under way.
    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// Where the picture is at `now_ms` with the state's zoom `zoom`: the glide's frame while
    /// one runs, else the zoom and the pan offset. The dots draw at it, so that they follow a
    /// pan and a glide in the same frame as the cards.
    pub fn viewport(&self, zoom: f64, now_ms: i64) -> Viewport {
        match self.glide {
            Some(g) => glide_frame(g.from, g.to(), g.started_ms, now_ms).0,
            None => Viewport {
                zoom: self.pending_zoom.unwrap_or(zoom),
                x: self.offset.0,
                y: self.offset.1,
            },
        }
    }

    /// Whether the last render drew the picture: before the canvas knows its size it draws
    /// nothing, and neither do the dots.
    pub fn showing(&self) -> bool {
        self.showing
    }

    /// The user moved the view: it is theirs until Fit.
    fn moved_by_user(&mut self) {
        self.hold = Hold::User;
        self.pending_zoom = None;
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// The paths of `layout`'s links, built once per layout.
    fn paths_of(&mut self, layout: &Arc<ArchLayout>) -> Rc<Vec<EdgePath>> {
        if let Some((l, p)) = &self.paths
            && Arc::ptr_eq(l, layout)
        {
            return Rc::clone(p);
        }
        let p = Rc::new(
            layout
                .edges
                .iter()
                .map(|e| EdgePath::of(&e.route))
                .collect::<Vec<_>>(),
        );
        self.paths = Some((Arc::clone(layout), Rc::clone(&p)));
        self.paths_built += 1;
        p
    }

    /// Ends a glide at once: the picture is where it was going.
    fn drop_glide(&mut self) {
        if let Some(g) = self.glide.take() {
            self.offset = (g.to_x, g.to_y);
        }
    }

    /// The canvas's size, once it has been drawn.
    fn size(&self) -> Option<(f32, f32)> {
        self.bounds
            .get()
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    /// The corner controls' size, once they have been drawn.
    fn corner_size(&self) -> Option<(f32, f32)> {
        self.corner
            .get()
            .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
    }

    /// Changes the zoom through `change` (a store action) and moves the picture to the offset
    /// `target` gives for the new zoom and where the picture was: over [`GLIDE_MS`] with motion
    /// on, at once without (ui-spec.md section 15.7).
    ///
    /// [`GLIDE_MS`]: gitaverse_ui_model::architecture::GLIDE_MS
    fn glide_to(
        &mut self,
        change: impl FnOnce(&AppStore),
        target: impl FnOnce(f64, Viewport) -> (f32, f32),
        cx: &mut Context<'_, Self>,
    ) {
        let store = self.app_store(cx);
        let s = store.state();
        let Some(v) = s.active_architecture() else {
            return;
        };
        let now = store.now_ms();
        let motion = motion_on(&s, v) && !cx.reduce_motion();
        let from = self.viewport(v.zoom, now);
        drop(s);
        change(&store);
        let zoom = store
            .state()
            .active_architecture()
            .map_or(from.zoom, |v| v.zoom);
        let (x, y) = target(zoom, from);
        if motion {
            self.glide = Some(Glide {
                from,
                to_zoom: zoom,
                to_x: x,
                to_y: y,
                started_ms: now,
            });
        } else {
            self.glide = None;
            self.offset = (x, y);
        }
        cx.notify();
    }

    /// A zoom step around the canvas's centre (the buttons, `+` and `-`).
    fn zoom_step(&mut self, zoom_in: bool, cx: &mut Context<'_, Self>) {
        self.moved_by_user();
        let (w, h) = self.size().unwrap_or((0.0, 0.0));
        self.glide_to(
            |s| {
                if zoom_in {
                    s.arch_zoom_in();
                } else {
                    s.arch_zoom_out();
                }
            },
            move |zoom, from| about(from, zoom, w / 2.0, h / 2.0),
            cx,
        );
    }

    /// 100 % around the canvas's centre (`1`).
    fn zoom_reset(&mut self, cx: &mut Context<'_, Self>) {
        self.moved_by_user();
        let (w, h) = self.size().unwrap_or((0.0, 0.0));
        self.glide_to(
            AppStore::reset_arch_zoom,
            move |zoom, from| about(from, zoom, w / 2.0, h / 2.0),
            cx,
        );
    }

    /// Fit (the corner button and `0`): the zoom at which the whole picture fits the canvas
    /// (down to [`ARCH_ZOOM_MIN`]), and the picture centred, clear of the corner controls
    /// ([`fit_view`]); the view is fitted by itself again from then on, exactly.
    fn fit(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(size), Some(corner)) = (self.size(), self.corner_size()) else {
            return;
        };
        let Some(layout) = self
            .store
            .read(cx)
            .state()
            .active_architecture()
            .and_then(|v| v.layout.clone())
        else {
            return;
        };
        let (fit, at) = fit_view(&layout, size, corner, ARCH_ZOOM_MIN);
        self.hold = Hold::ExactFit;
        self.pending_zoom = None;
        self.glide_to(
            move |s| s.fit_arch_zoom(fit),
            move |zoom, _| {
                if (zoom - fit).abs() < 1e-9 {
                    at
                } else {
                    place_at(&layout, zoom, size, corner)
                }
            },
            cx,
        );
    }

    /// Where the shown diagram goes when it comes on screen, when the size of the canvas or of
    /// its corner controls changes and when its layout is replaced: fitted ([`fit_view`]),
    /// unless the user moved its view; a diagram with a zoom the user chose comes at that zoom,
    /// placed as a fit places it ([`place_at`]). The zoom it chooses is drawn at once and handed
    /// to the store after this render.
    #[expect(
        clippy::too_many_arguments,
        reason = "the view's state, the tab, its view, the layout, the sizes, motion and the time"
    )]
    fn place(
        &mut self,
        tab: Option<String>,
        v: &ArchView,
        layout: &Arc<ArchLayout>,
        (size, corner): ((f32, f32), (f32, f32)),
        motion: bool,
        now: i64,
        cx: &mut Context<'_, Self>,
    ) {
        let previous = self.placed.take();
        let same = previous
            .as_ref()
            .is_some_and(|p| p.tab == tab && p.diagram == v.diagram);
        let chosen = v.user_zoom.contains_key(&v.diagram);
        let mut fit_to: Option<(f64, bool)> = None;
        if !same {
            // A diagram comes on screen: at the zoom the user chose for it, or fitted.
            self.glide = None;
            self.pending_zoom = None;
            self.hold = if chosen { Hold::User } else { Hold::Fit };
            self.drawn.first = None;
            if chosen {
                self.offset = place_at(layout, v.zoom, size, corner);
            } else {
                fit_to = Some((self.fit_floor(), false));
            }
        } else if let Some(p) = previous.as_ref() {
            if self.hold != Hold::User && chosen {
                // The zoom was chosen elsewhere (a store action): the view is the user's.
                self.moved_by_user();
            }
            let relaid = !Arc::ptr_eq(&p.layout, layout);
            if self.hold != Hold::User && (relaid || p.size != size || p.corner != corner) {
                fit_to = Some((self.fit_floor(), relaid && motion));
            }
        }
        if let Some((floor, glide)) = fit_to {
            let (zoom, to) = fit_view(layout, size, corner, floor);
            if glide {
                let from = self.viewport(v.zoom, now);
                self.glide = Some(Glide {
                    from,
                    to_zoom: zoom,
                    to_x: to.0,
                    to_y: to.1,
                    started_ms: now,
                });
            } else {
                self.glide = None;
                self.offset = to;
            }
            if (zoom - v.zoom).abs() < 1e-9 {
                self.pending_zoom = None;
            } else {
                self.pending_zoom = Some(zoom);
                let store = self.app_store(cx);
                cx.defer(move |_| store.fit_arch_zoom(zoom));
            }
        }
        self.placed = Some(Placed {
            tab,
            diagram: v.diagram,
            layout: Arc::clone(layout),
            size,
            corner,
        });
    }

    /// The floor of the automatic fit: the mock's, or none after Fit.
    fn fit_floor(&self) -> f64 {
        match self.hold {
            Hold::ExactFit => ARCH_ZOOM_MIN,
            Hold::Fit | Hold::User => AUTO_FIT_MIN,
        }
    }

    /// Scrolls the picture so that `rect` is on the canvas (the keyboard's part, a part chosen
    /// in the outline), clear of the corner controls: when it would end under them, the picture
    /// goes up by what they cover. A glide of the offset with motion on.
    fn reveal(&mut self, rect: Rect, view: &ArchView, motion: bool, now: i64) {
        let Some((width, height)) = self.size() else {
            return;
        };
        let from = self.viewport(view.zoom, now);
        let zoom = from.zoom;
        let (left, top) = (
            from.x + f32_of(rect.x * zoom),
            from.y + f32_of(rect.y * zoom),
        );
        let (rw, rh) = (f32_of(rect.w * zoom), f32_of(rect.h * zoom));
        let mut to = (from.x, from.y);
        if left < REVEAL_MARGIN {
            to.0 += REVEAL_MARGIN - left;
        } else if left + rw > width - REVEAL_MARGIN {
            to.0 -= left + rw - width + REVEAL_MARGIN;
        }
        if top < REVEAL_MARGIN {
            to.1 += REVEAL_MARGIN - top;
        } else if top + rh > height - REVEAL_MARGIN {
            to.1 -= top + rh - height + REVEAL_MARGIN;
        }
        if let Some(corner) = self.corner_size() {
            let clear = corner_clearance((width, height), corner);
            let at = (
                left + to.0 - from.x,
                top + to.1 - from.y,
                left + to.0 - from.x + rw,
                top + to.1 - from.y + rh,
            );
            if overlaps(at, clear) {
                to.1 -= at.3 - clear.1;
            }
        }
        if (to.0 - from.x).abs() < f32::EPSILON && (to.1 - from.y).abs() < f32::EPSILON {
            return;
        }
        self.moved_by_user();
        if motion {
            self.glide = Some(Glide {
                from,
                to_zoom: from.zoom,
                to_x: to.0,
                to_y: to.1,
                started_ms: now,
            });
        } else {
            self.glide = None;
            self.offset = to;
        }
    }

    // ------------------------------------------------------------------ events

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let store = self.app_store(cx);
        // A key on the canvas is a use of it: its hint goes.
        store.dismiss_arch_hint();
        let ks = &e.keystroke;
        let m = ks.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        match ks.key.as_str() {
            "up" => store.move_arch_cursor(Move::Up),
            "down" => store.move_arch_cursor(Move::Down),
            "left" => store.move_arch_cursor(Move::Left),
            "right" => store.move_arch_cursor(Move::Right),
            "home" => store.arch_cursor_first(),
            "end" => store.arch_cursor_last(),
            key @ ("enter" | "space") => {
                let (cursor, selection) = store
                    .state()
                    .active_architecture()
                    .map(|v| (v.cursor.clone(), v.selection.clone()))
                    .unwrap_or_default();
                let Some(cursor) = cursor else {
                    store.arch_cursor_first();
                    cx.stop_propagation();
                    return;
                };
                if key == "enter" && selection.as_ref() == Some(&cursor) {
                    window.focus(&self.details_focus, cx);
                } else {
                    store.select_arch_element(Some(cursor));
                }
            }
            "escape" => {
                let (selected, filtered) = store
                    .state()
                    .active_architecture()
                    .map_or((false, false), |v| {
                        (v.selection.is_some(), v.status_filter != StatusFilter::All)
                    });
                // Escape clears the selection; pressed again, the status filter (section 5.4).
                if selected {
                    store.select_arch_element(None);
                } else if filtered {
                    store.set_arch_status_filter(StatusFilter::All);
                } else {
                    return;
                }
            }
            "]" => store.arch_next_change(true),
            "[" => store.arch_next_change(false),
            "+" | "=" => self.zoom_step(true, cx),
            "-" => self.zoom_step(false, cx),
            "0" => self.fit(cx),
            "1" => self.zoom_reset(cx),
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn on_wheel(
        &mut self,
        ev: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.drop_glide();
        self.app_store(cx).dismiss_arch_hint();
        let d = ev.delta.pixel_delta(WHEEL_LINE);
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if ev.modifiers.control || ev.modifiers.platform {
            if dy == 0.0 {
                return;
            }
            let store = self.app_store(cx);
            let Some(z0) = store.state().active_architecture().map(|v| v.zoom) else {
                return;
            };
            // GPUI's wheel delta is positive towards the top: zoom in.
            let factor = if dy > 0.0 {
                WHEEL_ZOOM
            } else {
                1.0 / WHEEL_ZOOM
            };
            self.moved_by_user();
            store.set_arch_zoom(((z0 * factor) * 100.0).round() / 100.0);
            let z1 = store.state().active_architecture().map_or(z0, |v| v.zoom);
            if let Some(b) = self.bounds.get() {
                let p = (
                    f32::from(ev.position.x - b.origin.x),
                    f32::from(ev.position.y - b.origin.y),
                );
                let k = f32_of(z1 / z0);
                self.offset = (
                    p.0 - (p.0 - self.offset.0) * k,
                    p.1 - (p.1 - self.offset.1) * k,
                );
            }
        } else {
            self.moved_by_user();
            self.offset = (self.offset.0 + dx, self.offset.1 + dy);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A pinch on the trackpad zooms by `1 + delta` around the pinch's centre, clamped as the
    /// wheel's zoom is; it is the user's view from then on.
    fn on_pinch(&mut self, ev: &PinchEvent, _window: &mut Window, cx: &mut Context<'_, Self>) {
        self.drop_glide();
        let store = self.app_store(cx);
        store.dismiss_arch_hint();
        let Some(z0) = store.state().active_architecture().map(|v| v.zoom) else {
            return;
        };
        let factor = 1.0 + f64::from(ev.delta);
        if factor.is_nan() || (factor - 1.0).abs() < f64::EPSILON {
            return;
        }
        self.moved_by_user();
        store.set_arch_zoom(z0 * factor);
        let z1 = store.state().active_architecture().map_or(z0, |v| v.zoom);
        if let Some(b) = self.bounds.get() {
            let p = (
                f32::from(ev.position.x - b.origin.x),
                f32::from(ev.position.y - b.origin.y),
            );
            let k = f32_of(z1 / z0);
            self.offset = (
                p.0 - (p.0 - self.offset.0) * k,
                p.1 - (p.1 - self.offset.1) * k,
            );
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_pan_start(
        &mut self,
        ev: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.drop_glide();
        // A press on the canvas is a use of it: its hint goes.
        self.app_store(cx).dismiss_arch_hint();
        self.pan = Some(Pan {
            start: ev.position,
            offset: self.offset,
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
        let dx = f32::from(ev.position.x - pan.start.x);
        let dy = f32::from(ev.position.y - pan.start.y);
        if !pan.moved && (dx.abs() > PAN_THRESHOLD || dy.abs() > PAN_THRESHOLD) {
            pan.moved = true;
            self.moved_by_user();
        }
        if pan.moved {
            self.offset = (pan.offset.0 + dx, pan.offset.1 + dy);
            cx.notify();
        }
        self.pan = Some(pan);
    }

    fn on_pan_end(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(pan) = self.pan.take() {
            self.suppress_click = pan.moved;
            if pan.moved {
                // The end of a pan is a touch of the diagram: the dots run again.
                self.app_store(cx).wake_arch_flow();
            }
            cx.notify();
        }
    }

    /// Whether a click is the end of a drag (which neither selects nor clears): the click can
    /// arrive before the pan's mouse-up handler, so a pan that moved counts as well.
    fn end_of_drag(&mut self) -> bool {
        let dragged = self.suppress_click || self.pan.is_some_and(|p| p.moved);
        self.suppress_click = false;
        dragged
    }

    /// A click on a part: selects it and makes it the keyboard's part (the arrow keys go on
    /// from it), or opens or closes a group node; nothing at the end of a drag. The click stops
    /// here, or the canvas would clear what it just selected.
    fn click_part(&mut self, node: &ArchNode, cx: &mut Context<'_, Self>) {
        cx.stop_propagation();
        if self.end_of_drag() {
            return;
        }
        let store = self.app_store(cx);
        match (&node.id, node.shape) {
            (_, Shape::Group) => store.toggle_arch_group(&node.key),
            (Some(id), _) => {
                store.select_arch_element(Some(id.clone()));
                store.set_arch_cursor(Some(id.clone()));
            }
            (None, _) => {}
        }
    }

    /// A click on the empty canvas clears the selection and the keyboard's part (the mock's
    /// `select(null)`); nothing at the end of a drag.
    fn click_canvas(&mut self, cx: &mut Context<'_, Self>) {
        if self.end_of_drag() {
            return;
        }
        let store = self.app_store(cx);
        store.select_arch_element(None);
        store.set_arch_cursor(None);
    }

    // ------------------------------------------------------------------ render

    #[expect(
        clippy::too_many_lines,
        reason = "one frame of the canvas: the frame, the strengths, the links, the cards, the labels and the controls, in paint order"
    )]
    #[expect(
        clippy::many_single_char_names,
        reason = "the views' names: s state, v view, t theme, d drawn part or link, f frame"
    )]
    fn canvas(
        &mut self,
        s: &AppState,
        v: &ArchView,
        layout: &Arc<ArchLayout>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let store = self.app_store(cx);
        let now = store.now_ms();
        let motion = motion_on(s, v) && !cx.reduce_motion();
        if !motion {
            self.drop_glide();
        }
        if self.pending_zoom.is_some_and(|z| (z - v.zoom).abs() < 1e-9) {
            self.pending_zoom = None;
        }
        // A diagram that comes on screen measures its canvas first, and the corner controls in
        // the same frame: until both know their sizes nothing is drawn on it, so the first
        // frame with cards is the fitted one.
        let tab = s.architecture_key();
        let here = (tab.clone(), v.diagram);
        let arriving = self
            .placed
            .as_ref()
            .is_none_or(|p| p.tab != here.0 || p.diagram != here.1);
        if arriving && self.measured_for.as_ref() != Some(&here) {
            self.bounds.set(None);
            self.measured_for = Some(here);
        }
        let (Some(size), Some(corner)) = (self.size(), self.corner_size()) else {
            self.showing = false;
            return self.unmeasured(v, layout, &store, &t, cx);
        };
        self.showing = true;
        self.place(tab, v, layout, (size, corner), motion, now, cx);
        // Scroll to a part the keyboard or the outline chose.
        let target = (v.selection.clone(), v.cursor.clone());
        if target != self.revealed {
            let moved = if target.1 == self.revealed.1 {
                target.0.clone()
            } else {
                target.1.clone()
            };
            self.revealed = target;
            if let Some(rect) = moved
                .as_ref()
                .and_then(|id| layout.node_of(id))
                .and_then(|i| layout.nodes.get(i))
                .map(|n| n.rect)
            {
                self.reveal(rect, v, motion, now);
            }
        }
        let vp = match self.glide {
            Some(g) => {
                let (vp, done) = glide_frame(g.from, g.to(), g.started_ms, now);
                if done {
                    self.glide = None;
                    self.offset = (g.to_x, g.to_y);
                } else {
                    window.request_animation_frame();
                }
                vp
            }
            None => self.viewport(v.zoom, now),
        };
        let zoom = vp.zoom;
        let hl = highlight(v, layout);
        let hf = highlight_frame(v, layout, &hl, motion, now);
        if !hf.done {
            window.request_animation_frame();
        }
        // With motion off (GPUI's reduced motion included) a transition shows its end at once.
        let frame = v
            .transition
            .as_ref()
            .filter(|_| motion)
            .map(|tr| (tr, arch_frame(tr, now)));
        if frame.is_some() {
            window.request_animation_frame();
        }
        let focused = self.focus.is_focused(window);
        // The focus marks follow the keyboard, as the theme's focus ring does.
        let focus_visible = focused && window.last_input_was_keyboard();
        let node_op = |i: Option<usize>| i.and_then(|i| hf.nodes.get(i).copied()).unwrap_or(1.0);
        let edge_op = |i: Option<usize>| i.and_then(|i| hf.edges.get(i).copied()).unwrap_or(1.0);

        // What this moment draws: the layout, or the transition's frame.
        let (nodes, edges, paths): (Vec<DrawNode<'_>>, Vec<DrawEdge<'_>>, Rc<Vec<EdgePath>>) =
            if let Some((tr, f)) = &frame {
                {
                    let nodes = f
                        .nodes
                        .iter()
                        .filter_map(|nf| {
                            let (node, index) = match nf.node {
                                FrameRef::To(j) => (tr.to.nodes.get(j)?, Some(j)),
                                FrameRef::From(i) => (tr.from.nodes.get(i)?, None),
                            };
                            Some(DrawNode {
                                node,
                                index,
                                rect: nf.rect,
                                opacity: nf.opacity * node_op(index),
                            })
                        })
                        .collect();
                    let paths: Vec<EdgePath> =
                        f.edges.iter().map(|ef| EdgePath::of(&ef.route)).collect();
                    let edges = f
                        .edges
                        .iter()
                        .enumerate()
                        .filter_map(|(p, ef)| {
                            let (edge, index) = match ef.edge {
                                FrameRef::To(k) => (tr.to.edges.get(k)?, Some(k)),
                                FrameRef::From(k) => (tr.from.edges.get(k)?, None),
                            };
                            Some(DrawEdge {
                                edge,
                                index,
                                path: p,
                                opacity: ef.opacity * edge_op(index),
                            })
                        })
                        .collect();
                    (nodes, edges, Rc::new(paths))
                }
            } else {
                {
                    let nodes = layout
                        .nodes
                        .iter()
                        .enumerate()
                        .map(|(i, n)| DrawNode {
                            node: n,
                            index: Some(i),
                            rect: n.rect,
                            opacity: node_op(Some(i)),
                        })
                        .collect();
                    let edges = layout
                        .edges
                        .iter()
                        .enumerate()
                        .map(|(k, e)| DrawEdge {
                            edge: e,
                            index: Some(k),
                            path: k,
                            opacity: edge_op(Some(k)),
                        })
                        .collect();
                    (nodes, edges, self.paths_of(layout))
                }
            };

        // The links, on one canvas under the cards.
        let strokes: Vec<(usize, Stroke)> = edges
            .iter()
            .filter(|d| d.opacity > 0.0)
            .map(|d| {
                let strength = d
                    .index
                    .map_or(Strength::Normal, |k| edge_strength(&hl, layout, k));
                let (width, color, a) = match d.edge.status {
                    Some(Status::New) => (STATUS_LINK_WIDTH, t.add, 1.0),
                    Some(Status::Changed) => (STATUS_LINK_WIDTH, t.warn, 1.0),
                    Some(Status::Removed) => (REMOVED_LINK_WIDTH, t.del, REMOVED_ALPHA),
                    _ if strength == Strength::Lit => (EDGE_LIT_WIDTH, t.text, LINK_LIT_ALPHA),
                    _ => (EDGE_WIDTH, t.muted, LINK_ALPHA),
                };
                (
                    d.path,
                    Stroke {
                        width,
                        color: alpha(color, a * d.opacity),
                        dashed: d.edge.approximate,
                    },
                )
            })
            .collect();
        let view: WeakEntity<Self> = cx.weak_entity();
        let panning = self.pan.is_some();
        let painted_paths = Rc::clone(&paths);
        let measure = Self::measure(&self.bounds, cx);
        let links = canvas(
            move |bounds, window, cx| measure(bounds, window, cx),
            move |bounds, (), window, _cx| {
                let map = Mapping::new(bounds, vp.x, vp.y, zoom);
                for (p, stroke) in &strokes {
                    if let Some(path) = painted_paths.get(*p) {
                        paint_edge(window, map, path, *stroke);
                    }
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

        let place = |r: Rect| {
            (
                vp.x + f32_of(r.x * zoom),
                vp.y + f32_of(r.y * zoom),
                f32_of(r.w * zoom),
                f32_of(r.h * zoom),
            )
        };

        // Components: the tinted background of each layer, with its label. A layer's label and a
        // lane's heading keep a readable size (`heading_font`): never under 9 px at the zooms
        // the app chooses, as small as the room above the first card's badge asks below them.
        let lod = level_of_detail(zoom);
        let layers = layout.groups.iter().map(|g| {
            let (x, y, w, h) = place(g.rect);
            let debug = format!("arch-layer-{}", g.key);
            let (pad, top) = (zoomed(space::PX10, zoom), zoomed(space::PX4, zoom));
            let size = heading_font(zoom, lod, top);
            let marker = format!("arch-layer-{}-font-{:.2}", g.key, f32::from(size));
            div()
                .debug_selector(move || debug)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .rounded(zoomed(radius::CARD, zoom))
                .bg(layer_fill(&t, g.tone))
                .child(
                    div()
                        .debug_selector(move || marker)
                        .w(px(w))
                        .px(pad)
                        .pt(top)
                        .truncate()
                        .text_size(size)
                        .line_height(size * HEADING_LINE)
                        .font_weight(font::SEMIBOLD)
                        .text_color(t.muted)
                        .child(g.label.to_uppercase()),
                )
        });
        // The lanes' headings, each of which may run into the gap beside its lane.
        let heads = layout
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.label.is_empty())
            .map(|(i, l)| {
                let (x, y, _, _) = place(l.rect);
                let w = scaled(l.rect.w + LANE_GAP - HEADING_GAP_SPARE, zoom);
                let size = heading_font(zoom, lod, px(0.0));
                let marker = format!("arch-lane-{i}-font-{:.2}", f32::from(size));
                static_text(
                    SharedString::from(format!("arch-lane-{i}")),
                    l.label.to_uppercase(),
                )
                .debug_selector(move || format!("arch-lane-{i}"))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(w)
                .truncate()
                .text_size(size)
                .line_height(size * HEADING_LINE)
                .font_weight(font::SEMIBOLD)
                .text_color(t.muted)
                .child(div().debug_selector(move || marker).absolute().size_0())
            });

        // The cards.
        self.drawn = Drawn {
            zoom,
            offset: (vp.x, vp.y),
            opacity: HashMap::new(),
            links: edges
                .iter()
                .map(|d| (d.edge.key.clone(), d.opacity))
                .collect(),
            first: self.drawn.first.or(Some((zoom, (vp.x, vp.y)))),
        };
        // A change of Since cross-fades the badges of a part whose status changed, and a part
        // that has just become new pulses (section 15.7): values of the view model for this
        // moment, painted on the same cards.
        let transition = frame.as_ref().map(|(tr, _)| *tr);
        let left: HashMap<&str, Option<Status>> = transition
            .map(|tr| {
                tr.from
                    .nodes
                    .iter()
                    .map(|n| (n.key.as_str(), n.status))
                    .collect()
            })
            .unwrap_or_default();
        let fade = transition.map(|tr| badge_fade(tr, now));
        let mut cards = Vec::with_capacity(nodes.len());
        for d in &nodes {
            let (x, y, w, h) = place(d.rect);
            let dim = if d.node.dimmed { NODE_STEPPED } else { 1.0 };
            let opacity = d.opacity * dim;
            self.drawn.opacity.insert(d.node.key.clone(), opacity);
            let selected = d.node.id.is_some() && d.node.id == v.selection;
            let active = focused && d.node.id.is_some() && d.node.id == v.cursor;
            let hovered = d.node.id.is_some() && d.node.id == v.hover;
            let ring = active && focus_visible;
            let strength = d.index.map_or(Strength::Normal, |i| node_strength(&hl, i));
            let rest = d
                .node
                .age
                .as_ref()
                .and_then(|a| a.step)
                .map_or(0.0, AgeStep::glow);
            let glow = transition.map_or(rest, |tr| pulse_glow(tr, &d.node.key, rest, now));
            let old = d
                .index
                .and_then(|_| left.get(d.node.key.as_str()).copied())
                .unwrap_or(d.node.status);
            let badges = match fade {
                Some(f) if f < 1.0 && old != d.node.status => old
                    .map(|s| (s, 1.0 - f))
                    .into_iter()
                    .chain(d.node.status.map(|s| (s, f)))
                    .collect(),
                _ => d.node.status.map(|s| (s, 1.0)).into_iter().collect(),
            };
            let spec = CardSpec {
                node: d.node,
                x,
                y,
                w,
                h,
                zoom,
                opacity,
                strength,
                selected,
                active,
                hovered,
                ring,
                lod,
                glow,
                badges,
            };
            let node = d.node.clone();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.click_part(&node, cx);
            });
            cards.push(card(&spec, &t, &store, click));
        }

        // The labels, above the cards, where the view model placed them on each link's route
        // (the frame's route while a transition moves the links).
        let labelled = |d: &DrawEdge<'_>| {
            d.index.is_some_and(|k| draws_label(v, layout, &hl, k)) && d.opacity > 0.0
        };
        let label_at = |d: &DrawEdge<'_>| match &frame {
            Some((tr, f)) => f
                .edges
                .get(d.path)
                .map(|ef| frame_label_point(v, tr, &hl, ef)),
            None => d.index.map(|k| label_point(v, layout, &hl, k)),
        };
        // The round status marks of new, changed and removed links whose labels do not show (a
        // shown label carries the status itself), where the view model placed them.
        let mark_list = match &frame {
            Some((tr, f)) => frame_link_marks(v, tr, f, &hl),
            None => link_marks(v, layout, &hl),
        };
        let marks = link_mark_elements(&edges, &mark_list, vp, zoom, &t);
        // Below 86 % a label is drawn larger than the zoom, so that its text stays at 9 px.
        let ls = zoom * label_scale(zoom);
        let labels = edges
            .iter()
            .filter(|d| labelled(d))
            .filter_map(|d| Some((d, label_at(d)?)))
            .map(|(d, at)| {
                let text = label_text(d.edge);
                let box_w = zoomed(LABEL_BOX, ls);
                let h = scaled(LABEL_H, ls);
                let x = px(vp.x + f32_of(at.x * zoom)) - box_w / 2.0;
                let y = px(vp.y + f32_of(at.y * zoom)) - h / 2.0;
                let relation = d.edge.relation.clone();
                let pick = Arc::clone(&store);
                let debug = format!("arch-label-{}", d.edge.key);
                // Opaque, so that what lies under a label never shows through it.
                let fill = solid(&t, t.panel);
                let solid_marker =
                    (fill.a >= 1.0).then(|| format!("arch-label-{}-solid", d.edge.key));
                let size = zoomed(font::CAPTION, ls);
                let font_marker = format!("arch-label-{}-font-{:.2}", d.edge.key, f32::from(size));
                let border = match d.edge.status {
                    Some(Status::Removed) => alpha(t.del, REMOVED_ALPHA),
                    s => status_color(&t, s).unwrap_or(t.line2).into(),
                };
                div()
                    .debug_selector(move || font_marker)
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(box_w)
                    .h(h)
                    .flex()
                    .justify_center()
                    .opacity(d.opacity)
                    .child(
                        div()
                            .id(SharedString::from(format!("arch-label-{}", d.edge.key)))
                            .debug_selector(move || debug)
                            .role(Role::Button)
                            .aria_label(text.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(h)
                            .px(zoomed(space::PX6, ls))
                            .rounded(zoomed(radius::PILL, ls))
                            .border(zoomed(px(1.0), ls))
                            .border_color(border)
                            .bg(fill)
                            .text_size(size)
                            .text_color(t.text)
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .child(text)
                            .children(
                                solid_marker
                                    .map(|m| div().debug_selector(move || m).absolute().size_0()),
                            )
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                if let Some(r) = &relation {
                                    pick.select_arch_element(Some(r.clone()));
                                }
                            }),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let name = canvas_name(v.diagram, layout.nodes.len(), layout.edges.len());
        let grabbing = self.pan.is_some_and(|p| p.moved);
        let canvas_el = div()
            .id("arch-canvas")
            .debug_selector(|| "arch-canvas".to_owned())
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(name)
            .relative()
            .size_full()
            .overflow_hidden()
            .when(grabbing, Styled::cursor_grabbing)
            .when(!grabbing, Styled::cursor_grab)
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .on_pinch(cx.listener(Self::on_pinch))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pan_start))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.click_canvas(cx)))
            .on_key_down(cx.listener(Self::on_key))
            .children(layers)
            .children(heads)
            .child(links)
            .children(marks)
            .children(cards)
            .children(labels)
            .when(focus_visible, |d| {
                d.child(
                    div()
                        .debug_selector(|| "arch-canvas-focus-frame".to_owned())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .border_2()
                        .border_color(t.focus),
                )
            });
        let hint = self.hint(v, &t, window);
        div()
            .relative()
            .size_full()
            .child(tab_group(1).size_full().child(canvas_el))
            .children(hint)
            .child(self.corner_controls(v, &store, &t, cx))
            .into_any_element()
    }

    /// The canvas's hint at its bottom left (the mock's `.hint`, the owner's decision D8 of
    /// 2026-12-17): "Drag to pan · …" in `muted` on `panel` with a 1 px `line` border, until the
    /// canvas is first used on the tab. Static text a screen reader reaches, never interactive,
    /// and drawn only when it fits whole beside the corner controls, measured as they and the
    /// canvas were in the last frame: never cut.
    fn hint(&self, v: &ArchView, t: &Theme, window: &Window) -> Option<AnyElement> {
        if v.hint_dismissed {
            return None;
        }
        let ((width, _), (corner, _)) = (self.size()?, self.corner_size()?);
        let text = text_width(CANVAS_HINT, font::CAPTION, window) + (space::PX7 + BORDER) * 2.0;
        let room = width - f32::from(CORNER_INSET) * 2.0 - corner - f32::from(HINT_GAP);
        if f32::from(text) > room {
            return None;
        }
        Some(
            static_text("arch-hint", CANVAS_HINT)
                .debug_selector(|| "arch-hint".to_owned())
                .absolute()
                .left(CORNER_INSET)
                .bottom(CORNER_INSET)
                .px(space::PX7)
                .py(space::PX2)
                .rounded(radius::SM)
                .border_1()
                .border_color(t.line)
                .bg(t.panel)
                .whitespace_nowrap()
                .text_size(font::CAPTION)
                .text_color(t.muted)
                .into_any_element(),
        )
    }

    /// The corner controls at the canvas's bottom right corner, with the element that measures
    /// them.
    fn corner_controls(
        &self,
        v: &ArchView,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let measure = Self::measure(&self.corner, cx);
        tab_group(3)
            .absolute()
            .right(CORNER_INSET)
            .bottom(CORNER_INSET)
            .child(Self::corner(
                v,
                self.pending_zoom.unwrap_or(v.zoom),
                store,
                t,
                cx,
            ))
            // The group is as large as the controls' outer box, their border included.
            .child(
                canvas(
                    move |bounds, window, cx| measure(bounds, window, cx),
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }

    /// The prepaint of an element that measures the canvas or the corner controls into `cell`:
    /// new bounds are kept, and the view renders again with them (fitting and the centre of a
    /// zoom need them).
    fn measure(
        cell: &Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<'_, Self>,
    ) -> impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        let cell = Rc::clone(cell);
        let view: WeakEntity<Self> = cx.weak_entity();
        move |bounds, _window, cx| {
            if cell.get() != Some(bounds) {
                cell.set(Some(bounds));
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        }
    }

    /// The canvas before it knows its size: the element that measures it and the corner
    /// controls (measured in the same frame), no card and no link.
    fn unmeasured(
        &mut self,
        v: &ArchView,
        layout: &Arc<ArchLayout>,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let measure = Self::measure(&self.bounds, cx);
        let name = canvas_name(v.diagram, layout.nodes.len(), layout.edges.len());
        div()
            .relative()
            .size_full()
            .child(
                tab_group(1).size_full().child(
                    div()
                        .id("arch-canvas")
                        .debug_selector(|| "arch-canvas".to_owned())
                        .track_focus(&self.focus)
                        .role(Role::Group)
                        .aria_label(name)
                        .relative()
                        .size_full()
                        .overflow_hidden()
                        .child(
                            canvas(
                                move |bounds, window, cx| measure(bounds, window, cx),
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                ),
            )
            .child(self.corner_controls(v, store, t, cx))
            .into_any_element()
    }

    /// The four controls in the canvas's bottom right corner: Labels, zoom out, the zoom in
    /// percent (`zoom`: the state's, or the fit this view chose before the state has it), zoom
    /// in and Fit.
    fn corner(
        v: &ArchView,
        zoom: f64,
        store: &Arc<AppStore>,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let labels = {
            let store = Arc::clone(store);
            let on = v.labels_always;
            ChipButton::new("arch-labels", LABELS)
                .on(on)
                .title(LABELS_TOOLTIP)
                .on_click(move |_, _, _| store.set_arch_labels_always(!on))
        };
        let percent = format!("{:.0}%", zoom * 100.0);
        // Opaque, so that no card, label or star shows through the controls.
        let fill = solid(t, t.panel);
        div()
            .id("arch-zoom")
            .debug_selector(|| "arch-zoom".to_owned())
            .role(Role::Group)
            .aria_label(ZOOM_GROUP)
            .flex()
            .items_center()
            .gap(space::PX4)
            .p(space::PX3)
            .rounded(radius::FIELD)
            .bg(fill)
            .border_1()
            .border_color(t.line2)
            .shadow(t.shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(labels)
            .child(
                IconButton::new("arch-zoom-out", IconName::Remove, ZOOM_OUT)
                    .title(ZOOM_OUT)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_step(false, cx))),
            )
            .child(
                div()
                    .debug_selector({
                        let selector = format!("arch-zoom-percent-{percent}");
                        move || selector
                    })
                    .w(ZOOM_TEXT)
                    .text_center()
                    .font_family(fonts::MONO)
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(percent),
            )
            .child(
                IconButton::new("arch-zoom-in", IconName::Add, ZOOM_IN)
                    .title(ZOOM_IN)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_step(true, cx))),
            )
            .child(
                Button::new("arch-fit", FIT)
                    .small()
                    .icon(IconName::FilterCenterFocus)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fit(cx))),
            )
            .h(control::BUTTON_HEIGHT + space::PX6)
            .when(fill.a >= 1.0, |d| {
                d.child(
                    div()
                        .debug_selector(|| "arch-zoom-solid".to_owned())
                        .absolute()
                        .size_0(),
                )
            })
    }
}

/// The round status marks `marks` (ui-spec.md section 5.2), each at the point the view model
/// gave it on its link: the status icon in `ink` on the status colour, at the link's strength,
/// [`LINK_MARK`] across times the zoom, never under [`LINK_MARK_MIN_ZOOM`]. A mark's link is the
/// drawn link whose path it names.
fn link_mark_elements(
    edges: &[DrawEdge<'_>],
    marks: &[LinkMark],
    vp: Viewport,
    zoom: f64,
    t: &Theme,
) -> Vec<AnyElement> {
    let z = f32_of(zoom);
    let grow = f32_of(zoom.max(LINK_MARK_MIN_ZOOM));
    let size = LINK_MARK * grow;
    marks
        .iter()
        .filter_map(|m| {
            let drawn = edges.iter().find(|d| d.path == m.edge && d.opacity > 0.0)?;
            let color = status_color(t, Some(m.status))?;
            let strength = if m.status == Status::Removed {
                REMOVED_ALPHA
            } else {
                1.0
            };
            let (x, y) = (vp.x + f32_of(m.at.x) * z, vp.y + f32_of(m.at.y) * z);
            let debug = format!(
                "arch-link-mark-{}-{}",
                drawn.edge.key,
                status_word(m.status).to_lowercase()
            );
            Some(
                div()
                    .debug_selector(move || debug)
                    .absolute()
                    .left(px(x - size / 2.0))
                    .top(px(y - size / 2.0))
                    .size(px(size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(alpha(color, strength * drawn.opacity))
                    .child(
                        Icon::new(status_glyph(m.status))
                            .size(px(LINK_MARK_ICON * grow))
                            .color(alpha(t.ink, drawn.opacity)),
                    )
                    .into_any_element(),
            )
        })
        .collect()
}

/// A group of the view's Tab order (ui-spec.md section 15.9: the pane head, the canvas, the
/// legend, the corner controls, the outline, Details): its own place, not a stop itself.
pub(crate) fn tab_group(index: isize) -> gpui::Div {
    div().tab_index(index).tab_group().tab_stop(false)
}

/// The zoom at which `layout` fits a canvas of `size` (the mock's `fitView`): the smaller of
/// the two ratios, clamped to `floor`..=[`FIT_MAX`] and cut down to a whole per cent.
fn fit_zoom(layout: &ArchLayout, (w, h): (f32, f32), floor: f64) -> f64 {
    let (lw, lh) = (layout.width.max(1.0), layout.height.max(1.0));
    let fit = (f64::from(w) / lw)
        .min(f64::from(h) / lh)
        .clamp(floor, FIT_MAX.min(ARCH_ZOOM_MAX));
    // A hair of tolerance, so that a ratio of exactly 0.57 is not cut down to 0.56.
    ((fit * 100.0 + 1e-9).floor() / 100.0).max(floor)
}

/// Where `layout` drawn at `zoom` stands on a canvas of `size`: centred on each axis, or
/// [`FIT_EDGE`] from the edge on an axis where it is larger than the canvas.
fn fit_offset(layout: &ArchLayout, zoom: f64, (w, h): (f32, f32)) -> (f32, f32) {
    let (pw, ph) = (f32_of(layout.width * zoom), f32_of(layout.height * zoom));
    let x = if pw > w { FIT_EDGE } else { (w - pw) / 2.0 };
    let y = if ph > h { FIT_EDGE } else { (h - ph) / 2.0 };
    (x, y)
}

/// Where a fit puts `layout` on a canvas of `size` with the corner controls (`corner`: their
/// width and height) at its bottom right corner: its zoom and offset. First the plain fit
/// ([`fit_zoom`] with `floor`, [`fit_offset`]); when the whole picture fits the canvas at that
/// zoom and a card would come near the controls ([`covers_corner`]), the picture is fitted again
/// into the canvas less a strip at its bottom as high as the controls and twice their inset,
/// and centred in what is left. A picture larger than the canvas even at the floor stays where
/// the plain fit puts it.
fn fit_view(
    layout: &ArchLayout,
    size: (f32, f32),
    corner: (f32, f32),
    floor: f64,
) -> (f64, (f32, f32)) {
    let zoom = fit_zoom(layout, size, floor);
    let at = fit_offset(layout, zoom, size);
    if !covers_corner(layout, zoom, at, size, corner) {
        return (zoom, at);
    }
    let rest = above_corner(size, corner);
    let zoom = fit_zoom(layout, rest, floor);
    (zoom, fit_offset(layout, zoom, rest))
}

/// Where `layout` drawn at the zoom `zoom` (one the user chose) stands by the rule of
/// [`fit_view`], without changing its zoom: centred on the canvas, or in the canvas above the
/// corner controls' strip when a card would come near them.
fn place_at(layout: &ArchLayout, zoom: f64, size: (f32, f32), corner: (f32, f32)) -> (f32, f32) {
    let at = fit_offset(layout, zoom, size);
    if covers_corner(layout, zoom, at, size, corner) {
        fit_offset(layout, zoom, above_corner(size, corner))
    } else {
        at
    }
}

/// The canvas of `size` less the strip at its bottom that the corner controls (`corner`) take:
/// their height and twice their inset.
fn above_corner((w, h): (f32, f32), corner: (f32, f32)) -> (f32, f32) {
    (w, (h - corner.1 - 2.0 * f32::from(CORNER_INSET)).max(1.0))
}

/// The rectangle (left, top, right, bottom) a card keeps out of on a canvas of `size`: the corner
/// controls' (`corner`: their size), grown by [`CORNER_CLEAR`].
fn corner_clearance((w, h): (f32, f32), (cw, ch): (f32, f32)) -> (f32, f32, f32, f32) {
    let inset = f32::from(CORNER_INSET);
    (
        w - inset - cw - CORNER_CLEAR,
        h - inset - ch - CORNER_CLEAR,
        w - inset + CORNER_CLEAR,
        h - inset + CORNER_CLEAR,
    )
}

/// Whether two rectangles (left, top, right, bottom) share some area.
fn overlaps(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// Whether `layout` at the zoom `zoom` and the offset `at` fits a canvas of `size` whole and a
/// card of it comes near the corner controls (`corner`: their size).
fn covers_corner(
    layout: &ArchLayout,
    zoom: f64,
    at: (f32, f32),
    size: (f32, f32),
    corner: (f32, f32),
) -> bool {
    let (pw, ph) = (f32_of(layout.width * zoom), f32_of(layout.height * zoom));
    if pw > size.0 || ph > size.1 {
        return false;
    }
    let clear = corner_clearance(size, corner);
    layout.nodes.iter().any(|n| {
        let (x, y) = (
            at.0 + f32_of(n.rect.x * zoom),
            at.1 + f32_of(n.rect.y * zoom),
        );
        overlaps(
            (
                x,
                y,
                x + f32_of(n.rect.w * zoom),
                y + f32_of(n.rect.h * zoom),
            ),
            clear,
        )
    })
}

/// The offset that keeps the point `(cx, cy)` of the canvas still while the zoom goes from
/// `from.zoom` to `zoom`.
fn about(from: Viewport, zoom: f64, cx: f32, cy: f32) -> (f32, f32) {
    let k = if from.zoom > 0.0 {
        f32_of(zoom / from.zoom)
    } else {
        1.0
    };
    (cx - (cx - from.x) * k, cy - (cy - from.y) * k)
}

impl Render for ArchDiagram {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders += 1;
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let store = self.app_store(cx);
        let empty = || div().id("arch-diagram").size_full().into_any_element();
        let Some(v) = s.active_architecture().filter(|v| v.shown) else {
            return empty();
        };
        let Some(model): Option<Arc<ArchModel>> = v.model.clone() else {
            return empty();
        };
        // The tab's content is the second stop of the view's Tab order, after the pane head
        // (ui-spec.md section 15.9); the canvas places its own groups.
        let first =
            |content: AnyElement| tab_group(1).size_full().child(content).into_any_element();
        if !is_canvas(v.diagram) || v.layout.as_ref().is_none_or(|l| l.nodes.is_empty()) {
            // No picture: the next one that comes on screen is placed afresh.
            self.placed = None;
            self.measured_for = None;
            self.showing = false;
        }
        if v.diagram != Diagram::Flows {
            // No sequence: the dots paint none.
            self.sequence_place.set(None);
        }
        let body = match v.diagram {
            Diagram::Overview => first(overview::overview_tab(v, store.now_ms(), &store, &t)),
            Diagram::Flows => {
                let tab = self.flows_tab(&s, v, &model, window, cx);
                first(tab)
            }
            d => match v.layout.clone() {
                Some(layout) if !layout.nodes.is_empty() => self.canvas(&s, v, &layout, window, cx),
                layout => {
                    let text = layout
                        .and_then(|l| l.placeholder.clone())
                        .unwrap_or_else(|| placeholder_text(d).to_owned());
                    first(
                        empty_state(&t)
                            .size_full()
                            .child(
                                static_text("arch-placeholder", text.clone())
                                    .debug_selector(move || format!("arch-placeholder:{text}")),
                            )
                            .into_any_element(),
                    )
                }
            },
        };
        div()
            .id("arch-diagram")
            .debug_selector(|| "arch-diagram".to_owned())
            .size_full()
            .min_h_0()
            .child(body)
            .into_any_element()
    }
}
