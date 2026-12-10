//! [`ArchDiagram`]: what the chosen tab shows (ui-spec.md sections 4, 5, 10 and 15): the
//! Overview's cards, the canvas of the five diagram tabs with its corner controls, or the
//! Flows tab.
//!
//! The canvas draws `ArchView::layout`, or, while a transition moves it, the frame
//! `arch_frame` gives for the store's time. Every part is a card element at its rectangle
//! times the zoom being drawn (GPUI has no scale transform), with its opacity from
//! `highlight_frame`; the links are painted on one canvas under the cards from paths built once
//! per layout. The zoom is the state's; the pan offset is this view's. Fit, the zoom buttons
//! and keys and scrolling to a part glide (`glide_frame`); wheel zoom and dragging follow the
//! hand. While a fade, a transition or a glide runs, each render asks for the next frame.
//!
//! This view is embedded cached: the dots' timer never renders it.

mod card;
mod flows;
mod overview;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::analysis::Move;
use gitaverse_ui_model::architecture::{
    ArchEdge, ArchLayout, ArchModel, ArchNode, ArchView, Diagram, EDGE_LIT_WIDTH, EDGE_WIDTH,
    ElementId, FrameRef, LABELS_TOOLTIP, NODE_STEPPED, Rect, Shape, Status, Strength, Viewport,
    arch_frame, canvas_name, edge_strength, glide_frame, highlight, highlight_frame, label_shown,
    level_of_detail, motion_on, node_strength, placeholder_text,
};
use gitaverse_ui_model::{ARCH_ZOOM_MAX, ARCH_ZOOM_MIN, AppState, AppStore};
use gitaverse_ui_theme::metrics::{control, font, radius, space};
use gitaverse_ui_theme::widgets::{Button, ChipButton, IconButton, empty_state, static_text};
use gitaverse_ui_theme::{IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, Role, ScrollWheelEvent, SharedString,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};

use crate::labels::{FIT, LABELS, ZOOM_GROUP, ZOOM_IN, ZOOM_OUT};
use crate::paint::{EdgePath, Mapping, Stroke, alpha, layer_fill, paint_edge};
use crate::sizes::{
    CORNER_INSET, LABEL_BOX, LABEL_HEIGHT, LINK_ALPHA, LINK_LIT_ALPHA, PAN_THRESHOLD,
    REMOVED_ALPHA, REMOVED_LINK_WIDTH, STATUS_LINK_WIDTH, WHEEL_LINE, WHEEL_ZOOM, ZOOM_TEXT,
    f32_of, zoomed,
};

use self::card::{CardSpec, card};

/// The largest zoom Fit chooses (the mock's `fitView`): a small diagram is not blown up.
const FIT_MAX: f64 = 1.25;
/// How far from the canvas's edge a part is kept when the picture scrolls to it (the mock's
/// `reveal_`).
const REVEAL_MARGIN: f32 = 12.0;
/// Where a picture larger than the canvas starts after Fit (the mock's `fitView`).
const FIT_EDGE: f32 = 8.0;

/// A glide of the picture (ui-spec.md section 15.7): from where it was on screen to the state's
/// zoom and the offset `(to_x, to_y)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Glide {
    from: Viewport,
    to_x: f32,
    to_y: f32,
    started_ms: i64,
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
    paths: Option<(Arc<ArchLayout>, Rc<Vec<EdgePath>>)>,
    paths_built: usize,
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
            paths: None,
            paths_built: 0,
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

    /// The opacity the last render painted the card of `key` with; `None` when it drew no such
    /// card.
    pub fn card_opacity(&self, key: &str) -> Option<f32> {
        self.drawn.opacity.get(key).copied()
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
            Some(g) => {
                glide_frame(
                    g.from,
                    Viewport {
                        zoom,
                        x: g.to_x,
                        y: g.to_y,
                    },
                    g.started_ms,
                    now_ms,
                )
                .0
            }
            None => Viewport {
                zoom,
                x: self.offset.0,
                y: self.offset.1,
            },
        }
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
        let (w, h) = self.size().unwrap_or((0.0, 0.0));
        self.glide_to(
            AppStore::reset_arch_zoom,
            move |zoom, from| about(from, zoom, w / 2.0, h / 2.0),
            cx,
        );
    }

    /// Fit (the corner button and `0`): the zoom at which the whole picture fits the canvas,
    /// and the picture centred.
    fn fit(&mut self, cx: &mut Context<'_, Self>) {
        let Some((w, h)) = self.size() else {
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
        let (lw, lh) = (layout.width.max(1.0), layout.height.max(1.0));
        let fit = (f64::from(w) / lw)
            .min(f64::from(h) / lh)
            .clamp(ARCH_ZOOM_MIN, FIT_MAX.min(ARCH_ZOOM_MAX));
        let fit = (fit * 100.0).floor() / 100.0;
        self.glide_to(
            move |s| s.set_arch_zoom(fit),
            move |zoom, _| {
                let (pw, ph) = (f32_of(lw * zoom), f32_of(lh * zoom));
                let x = if pw > w { FIT_EDGE } else { (w - pw) / 2.0 };
                let y = if ph > h { FIT_EDGE } else { (h - ph) / 2.0 };
                (x, y)
            },
            cx,
        );
    }

    /// Scrolls the picture so that `rect` is on the canvas (the keyboard's part, a part chosen
    /// in the outline): a glide of the offset with motion on.
    fn reveal(&mut self, rect: Rect, view: &ArchView, motion: bool, now: i64) {
        let Some((width, height)) = self.size() else {
            return;
        };
        let from = self.viewport(view.zoom, now);
        let zoom = view.zoom;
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
        if (to.0 - from.x).abs() < f32::EPSILON && (to.1 - from.y).abs() < f32::EPSILON {
            return;
        }
        if motion {
            self.glide = Some(Glide {
                from,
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
        let ks = &e.keystroke;
        let m = ks.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let store = self.app_store(cx);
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
                let selected = store
                    .state()
                    .active_architecture()
                    .is_some_and(|v| v.selection.is_some());
                if !selected {
                    return;
                }
                store.select_arch_element(None);
            }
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
            self.offset = (self.offset.0 + dx, self.offset.1 + dy);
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
        if dx.abs() > PAN_THRESHOLD || dy.abs() > PAN_THRESHOLD {
            pan.moved = true;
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

    /// A click on a part: selects it, or opens or closes a group node; nothing at the end of a
    /// drag.
    fn click_part(&mut self, node: &ArchNode, cx: &mut Context<'_, Self>) {
        if self.suppress_click {
            self.suppress_click = false;
            return;
        }
        let store = self.app_store(cx);
        match (&node.id, node.shape) {
            (_, Shape::Group) => store.toggle_arch_group(&node.key),
            (Some(id), _) => store.select_arch_element(Some(id.clone())),
            (None, _) => {}
        }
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
                let (vp, done) = glide_frame(
                    g.from,
                    Viewport {
                        zoom: v.zoom,
                        x: g.to_x,
                        y: g.to_y,
                    },
                    g.started_ms,
                    now,
                );
                if done {
                    self.glide = None;
                    self.offset = (g.to_x, g.to_y);
                } else {
                    window.request_animation_frame();
                }
                vp
            }
            None => Viewport {
                zoom: v.zoom,
                x: self.offset.0,
                y: self.offset.1,
            },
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
        let lod = level_of_detail(zoom);
        let focused = self.focus.is_focused(window);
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
        let bounds_cell = Rc::clone(&self.bounds);
        let view: WeakEntity<Self> = cx.weak_entity();
        let panning = self.pan.is_some();
        let measured = view.clone();
        let painted_paths = Rc::clone(&paths);
        let links = canvas(
            move |bounds, _window, cx| {
                if bounds_cell.get() != Some(bounds) {
                    bounds_cell.set(Some(bounds));
                    // Fit and the centre of a zoom need the canvas's size: the first frame
                    // asks for the next one once it knows it.
                    cx.defer(move |cx| {
                        let _ = measured.update(cx, |_, cx| cx.notify());
                    });
                }
            },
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

        // Components: the tinted background of each layer, with its label.
        let layers = layout.groups.iter().map(|g| {
            let (x, y, w, h) = place(g.rect);
            let debug = format!("arch-layer-{}", g.key);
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
                        .pl(zoomed(space::PX10, zoom))
                        .pt(zoomed(space::PX4, zoom))
                        .text_size(zoomed(font::CAPTION, zoom))
                        .font_weight(font::SEMIBOLD)
                        .text_color(t.muted)
                        .child(g.label.to_uppercase()),
                )
        });
        // The lanes' headings.
        let heads = layout
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.label.is_empty())
            .map(|(i, l)| {
                let (x, y, w, _) = place(l.rect);
                static_text(
                    SharedString::from(format!("arch-lane-{i}")),
                    l.label.to_uppercase(),
                )
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .truncate()
                .text_size(zoomed(font::CAPTION, zoom))
                .font_weight(font::SEMIBOLD)
                .text_color(t.muted)
            });

        // The cards.
        self.drawn = Drawn {
            zoom,
            offset: (vp.x, vp.y),
            opacity: HashMap::new(),
        };
        let mut cards = Vec::with_capacity(nodes.len());
        for d in &nodes {
            let (x, y, w, h) = place(d.rect);
            let dim = if d.node.dimmed { NODE_STEPPED } else { 1.0 };
            let opacity = d.opacity * dim;
            self.drawn.opacity.insert(d.node.key.clone(), opacity);
            let selected = d.node.id.is_some() && d.node.id == v.selection;
            let active = focused && d.node.id.is_some() && d.node.id == v.cursor;
            let strength = d.index.map_or(Strength::Normal, |i| node_strength(&hl, i));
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
                lod,
            };
            let node = d.node.clone();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.click_part(&node, cx);
            });
            cards.push(card(&spec, &t, &store, click));
        }

        // The labels, above the cards, at each link's middle.
        let labels = edges
            .iter()
            .filter_map(|d| {
                let k = d.index?;
                if !label_shown(v, &hl, k) || d.edge.label.is_empty() || d.opacity <= 0.0 {
                    return None;
                }
                let mid = paths.get(d.path)?.mid;
                Some((d, mid))
            })
            .map(|(d, (mx, my))| {
                let prefix = match d.edge.status {
                    Some(Status::New) => "+ ",
                    Some(Status::Removed) => "− ",
                    Some(Status::Changed) => "~ ",
                    _ if d.edge.approximate => "≈ ",
                    _ => "",
                };
                let text = format!("{prefix}{}", d.edge.label);
                let box_w = zoomed(LABEL_BOX, zoom);
                let h = zoomed(LABEL_HEIGHT, zoom);
                let x = px(vp.x + mx * f32_of(zoom)) - box_w / 2.0;
                let y = px(vp.y + my * f32_of(zoom)) - h / 2.0;
                let relation = d.edge.relation.clone();
                let pick = Arc::clone(&store);
                let debug = format!("arch-label-{}", d.edge.key);
                div()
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
                            .items_center()
                            .h(h)
                            .px(zoomed(space::PX6, zoom))
                            .rounded(zoomed(radius::PILL, zoom))
                            .border(zoomed(px(1.0), zoom))
                            .border_color(t.line2)
                            .bg(t.panel)
                            .text_size(zoomed(font::CAPTION, zoom))
                            .text_color(t.text)
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .child(text)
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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_pan_start))
            .on_key_down(cx.listener(Self::on_key))
            .children(layers)
            .children(heads)
            .child(links)
            .children(cards)
            .children(labels)
            .when(focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .border_2()
                        .border_color(t.focus),
                )
            });
        div()
            .relative()
            .size_full()
            .child(tab_group(1).size_full().child(canvas_el))
            .child(
                tab_group(3)
                    .absolute()
                    .right(CORNER_INSET)
                    .bottom(CORNER_INSET)
                    .child(Self::corner(v, &store, &t, cx)),
            )
            .into_any_element()
    }

    /// The four controls in the canvas's bottom right corner: Labels, zoom out, the zoom in
    /// percent, zoom in and Fit.
    fn corner(
        v: &ArchView,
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
        let percent = format!("{:.0}%", v.zoom * 100.0);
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
            .bg(t.panel)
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
                    .debug_selector(move || format!("arch-zoom-percent-{percent}"))
                    .w(ZOOM_TEXT)
                    .text_center()
                    .font_family(fonts::MONO)
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(format!("{:.0}%", v.zoom * 100.0)),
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
    }
}

/// A group of the view's Tab order (ui-spec.md section 15.9: the pane head, the canvas, the
/// legend, the corner controls, the outline, Details): its own place, not a stop itself.
pub(crate) fn tab_group(index: isize) -> gpui::Div {
    div().tab_index(index).tab_group().tab_stop(false)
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
        let body = match v.diagram {
            Diagram::Overview => first(overview::overview_tab(&model, v, &store, &t)),
            Diagram::Flows => first(flows::flows(&model, &t)),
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
