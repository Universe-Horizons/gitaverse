//! [`ArchDots`]: the dots that run along the links in the direction of each call (ui-spec.md
//! section 15.8), a small view of its own laid over the diagram beside it.
//!
//! Its timer is the only one of the Architecture view: a `Task` that notifies this view and
//! nothing else, `FLOW_FPS` times a second at most, kept only while dots run
//! (`flow_running`), the window is active and the view is shown. GPUI renders a notified view
//! again together with the views above it and reuses the cached ones beside it, so a tick
//! draws the dots and the thin shell, never the outline, the diagram's cards or Details. The
//! view model rests the dots ten seconds after the last touch of the diagram; then this view
//! drops its timer and an idle diagram redraws nothing. The overlay has no hitbox, so the
//! pointer reaches the cards under it. The dots pass under the labels: none is painted inside a
//! shown label's box (`shown_label_boxes`). A dot is drawn at its radius times the zoom, never
//! under [`DOT_MIN_SCALE`] of it.
//!
//! On the Flows tab the dots are `sequence_marks`: one dot along the lit messages of the
//! sequence, in the sequence's own coordinates (layout units are pixels at 100 %), mapped onto
//! the bounds its canvas was painted at, with no viewport and no zoom; none is painted outside
//! the part of the sequence that is on screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_ui_model::AppStore;
use gitaverse_ui_model::architecture::{
    Diagram, FLOW_FPS, FlowMark, Status, Viewport, flow_level, flow_marks, flow_running, highlight,
    is_canvas, outside_labels, sequence_highlight, sequence_marks, shown_label_boxes,
};
use gitaverse_ui_theme::{StoreHandle, theme};
use gpui::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Window, canvas, div, fill, point, px, size,
};

use crate::diagram::{ArchDiagram, PlaceCell};
use crate::labels::color_tag;
use crate::paint::{Mapping, alpha};
use crate::sizes::{DOT_MIN_SCALE, f32_of};

/// A dot as it was painted: its centre in the window, its radius and its colour's tag.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintedDot {
    /// Its centre, across.
    pub x: f32,
    /// Its centre, down.
    pub y: f32,
    /// Its radius in pixels.
    pub radius: f32,
    /// Its colour ([`crate::color_tag`]).
    pub color: String,
}

/// The running timer: its task, and whether its loop still runs.
struct Timer {
    _task: Task<()>,
    live: Rc<Cell<bool>>,
}

/// Where the marks of one frame are painted.
#[derive(Clone, Copy)]
enum Place {
    /// Nowhere: no dot.
    None,
    /// On a canvas diagram, through its viewport.
    Canvas(Viewport),
    /// On the Flows tab's sequence, where its canvas was painted.
    Sequence,
}

/// The dots over the diagram of the active tab's Architecture.
pub struct ArchDots {
    store: Entity<StoreHandle>,
    diagram: Entity<ArchDiagram>,
    sequence: PlaceCell,
    timer: Option<Timer>,
    renders: usize,
    painted: Rc<RefCell<Vec<PaintedDot>>>,
    _subscriptions: Vec<Subscription>,
}

impl ArchDots {
    /// The dots over `diagram`, for `store`. They render again when the store changes, when
    /// the diagram moves the picture (a pan, a glide) and when the window becomes active, which
    /// is a touch of the diagram: the dots wake.
    pub fn new(
        store: Entity<StoreHandle>,
        diagram: Entity<ArchDiagram>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&diagram, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.app_store(cx).wake_arch_flow();
                }
                cx.notify();
            }),
        ];
        let sequence = diagram.read(cx).sequence_place();
        Self {
            store,
            diagram,
            sequence,
            timer: None,
            renders: 0,
            painted: Rc::new(RefCell::new(Vec::new())),
            _subscriptions: subscriptions,
        }
    }

    /// How many times this view rendered (tests: each tick of the timer renders it).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// Whether the view holds a running timer.
    pub fn holds_timer(&self) -> bool {
        self.timer.as_ref().is_some_and(|t| t.live.get())
    }

    /// The dots the last paint drew.
    pub fn painted(&self) -> Vec<PaintedDot> {
        self.painted.borrow().clone()
    }

    fn app_store(&self, cx: &gpui::App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// Starts the timer unless it runs: every 1000 / `FLOW_FPS` ms it notifies this view, until
    /// a render drops it (or the view is gone).
    fn start_timer(&mut self, cx: &mut Context<'_, Self>) {
        if self.holds_timer() {
            return;
        }
        let live = Rc::new(Cell::new(true));
        let flag = Rc::clone(&live);
        let step = Duration::from_millis(u64::from(1_000 / FLOW_FPS.max(1)));
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(step).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
            flag.set(false);
        });
        self.timer = Some(Timer { _task: task, live });
    }
}

impl Render for ArchDots {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.renders += 1;
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let now = self.app_store(cx).now_ms();
        let reduce = cx.reduce_motion();
        let drawn = self.diagram.read(cx).showing();
        let shown = s
            .active_architecture()
            .filter(|v| v.shown && is_canvas(v.diagram) && !reduce && drawn);
        let flows = s
            .active_architecture()
            .filter(|v| v.shown && v.diagram == Diagram::Flows && !reduce);
        let (marks, running, place): (Vec<FlowMark>, bool, Place) = if let Some((v, layout)) =
            shown.and_then(|v| v.layout.clone().map(|l| (v, l)))
        {
            let hl = highlight(v, &layout);
            let level = flow_level(&s, v, now);
            let running = flow_running(&layout, &hl, level) && window.is_window_active();
            let vp = self.diagram.read(cx).viewport(v.zoom, now);
            // The dots pass under the labels: none is painted inside a shown label.
            let boxes = shown_label_boxes(v, &layout, &hl, vp.zoom);
            let marks = outside_labels(flow_marks(&layout, &hl, level, now), &boxes);
            (marks, running, Place::Canvas(vp))
        } else if let Some((v, layout)) = flows.and_then(|v| v.flows.layout.clone().map(|l| (v, l)))
        {
            // The sequence's dot runs while a participant or a message is lit; between two
            // runs it rests for a step, and the timer keeps running then.
            let level = flow_level(&s, v, now);
            match sequence_highlight(v, &layout).filter(|h| !h.lit.is_empty()) {
                Some(hl) if level > 0.0 => (
                    sequence_marks(&layout, &hl, level, v.flow_since_ms, now),
                    window.is_window_active(),
                    Place::Sequence,
                ),
                _ => (Vec::new(), false, Place::None),
            }
        } else {
            (Vec::new(), false, Place::None)
        };
        if running {
            self.start_timer(cx);
        } else {
            self.timer = None;
        }
        let muted = t.muted;
        let dots: Vec<_> = marks
            .iter()
            .map(|m| {
                // A new link's dots say so in `add` (ui-spec.md section 15.8).
                let color = if m.status == Some(Status::New) {
                    t.add
                } else {
                    m.tone.map_or(muted, |tone| t.arch_color(tone))
                };
                (m.at, m.radius, m.opacity, color)
            })
            .collect();
        let count = dots.len();
        let painted = Rc::clone(&self.painted);
        let sequence = Rc::clone(&self.sequence);
        let layer = canvas(
            |_, _, _| {},
            move |bounds: Bounds<gpui::Pixels>, (), window, _cx| {
                let mut out = painted.borrow_mut();
                out.clear();
                // A canvas diagram maps through its viewport; the sequence is drawn at 100 %
                // where its canvas was painted (in this frame: the diagram paints first), and a
                // dot outside what is on screen of it is not painted.
                let (map, grow, clip) = match place {
                    Place::None => return,
                    Place::Canvas(vp) => {
                        let map = Mapping::new(bounds, vp.x, vp.y, vp.zoom);
                        // A dot never goes under three quarters of its size, so that at a small
                        // zoom it stays larger than the background's stars.
                        (map, map.zoom.max(DOT_MIN_SCALE), None)
                    }
                    Place::Sequence => {
                        let Some(at) = sequence.get() else {
                            return;
                        };
                        let map = Mapping::new(at.bounds, 0.0, 0.0, 1.0);
                        (map, 1.0, Some(at.visible.intersect(&bounds)))
                    }
                };
                for (at, radius, opacity, color) in &dots {
                    let c = map.at((f32_of(at.x), f32_of(at.y)));
                    if clip.is_some_and(|b| !b.contains(&c)) {
                        continue;
                    }
                    let r = radius * grow;
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(c.x - px(r), c.y - px(r)),
                                size(px(2.0 * r), px(2.0 * r)),
                            ),
                            alpha(*color, *opacity),
                        )
                        .corner_radii(px(r)),
                    );
                    out.push(PaintedDot {
                        x: f32::from(c.x),
                        y: f32::from(c.y),
                        radius: r,
                        color: color_tag(*color),
                    });
                }
            },
        )
        .size_full();
        div()
            .debug_selector(|| "arch-dots".to_owned())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .absolute()
                    .size_0()
                    .debug_selector(move || format!("arch-dots-count-{count}")),
            )
            .child(layer)
    }
}
