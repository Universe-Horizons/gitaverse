//! What moves in Architecture, as values for a moment (ui-spec.md sections 15.7 and 15.8).
//!
//! Every animation is a pure function of the view model and the store's clock: the frame of a
//! transition between two layouts ([`arch_frame`]), the glow of a part that pulses
//! ([`pulse_glow`]), the cross-fade of a badge ([`badge_fade`]), the glide of Fit and the zoom
//! keys ([`glide_frame`]) and the dots that run along the links ([`flow_marks`]). A view asks
//! for the value of a moment and paints it on elements whose ids never change.
//!
//! Reduced motion is a branch of this code: [`motion_on`] is false when the system asks for it
//! or the Motion chip is off, and then the store makes no transition and no fade, and
//! [`flow_level`] is 0.0, so no dot is returned. The dots rest, too: they run for
//! [`FLOW_REST_MS`] after the last touch of the diagram and then stop, so a diagram nobody
//! touches keeps no timer and redraws nothing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::graph::Point;
use crate::state::AppState;

use super::highlight::{Highlight, LinkMark, Strength, draws_label, edge_strength, label_frac};
use super::layout::{ArchLayout, Orientation, Rect};
use super::routes::{LaneCards, Route, point_at, route};
use super::texts::{MOTION_REDUCED_TOOLTIP, MOTION_TOOLTIP};
use super::{ArchView, Status, Tone};

/// How long a transition between two layouts moves.
pub const TRANSITION_MS: u32 = 440;
/// Where the leaving parts are gone, as a share of the transition.
pub const LEAVE_END: f32 = 0.32;
/// Where the staying parts start to move.
pub const MOVE_START: f32 = 0.10;
/// Where they are in place.
pub const MOVE_END: f32 = 0.82;
/// Where the arriving parts start to appear (they are in place at the end).
pub const ARRIVE_START: f32 = 0.45;
/// How far an arriving part rises into its place, in pixels at 100 %.
pub const ARRIVE_RISE: f64 = 10.0;
/// How long a new part's pulse lasts.
pub const PULSE_MS: u32 = 900;
/// The glow at the top of a pulse.
pub const PULSE_PEAK: f32 = 0.95;
/// The share of the pulse its glow takes to rise.
pub const PULSE_RISE: f32 = 0.35;
/// How long a change of highlight fades.
pub const HIGHLIGHT_MS: u32 = 140;
/// How long Fit, the zoom buttons and keys and scrolling to a part glide.
pub const GLIDE_MS: u32 = 220;
/// How long a badge takes to change.
pub const BADGE_MS: u32 = 200;
/// One run of a dot along a link at rest.
pub const FLOW_CALM_MS: u32 = 3_600;
/// One run of a dot along a lit link.
pub const FLOW_LIT_MS: u32 = 1_800;
/// The share of the way over which a dot fades in, and out again at the end.
pub const FLOW_FADE: f32 = 0.12;
/// Above this many drawn links only the lit links carry dots.
pub const FLOW_MAX_LINKS: usize = 40;
/// The most frames a second the dots are drawn at.
pub const FLOW_FPS: u32 = 30;
/// How long the dots run after the last touch of the diagram.
pub const FLOW_REST_MS: u32 = 10_000;
/// Over how much of the end of that time they fade out.
pub const FLOW_REST_FADE_MS: u32 = 1_000;
/// The radius of a dot on a lit link (5.6 px across).
pub const FLOW_LIT_RADIUS: f32 = 2.8;
/// The radius of a dot on a link at rest (4 px across).
pub const FLOW_CALM_RADIUS: f32 = 2.0;
/// The opacity of a dot on a link at rest.
pub const FLOW_CALM_OPACITY: f32 = 0.8;
/// The share of their opacity the dots of an approximate link keep.
pub const FLOW_APPROXIMATE: f32 = 0.6;

/// Whether anything moves in `view`: its Motion switch is on and the system does not ask for
/// reduced motion.
pub fn motion_on(state: &AppState, view: &ArchView) -> bool {
    view.motion && !state.reduce_motion
}

/// The Motion chip at the right end of a diagram's bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MotionChip {
    /// Shown pressed.
    pub on: bool,
    /// It can be pressed (not while the system asks for reduced motion).
    pub enabled: bool,
    /// Its tooltip.
    pub tooltip: &'static str,
}

/// The Motion chip of `view`: off and disabled while the system asks for reduced motion.
pub fn motion_chip(state: &AppState, view: &ArchView) -> MotionChip {
    if state.reduce_motion {
        MotionChip {
            on: false,
            enabled: false,
            tooltip: MOTION_REDUCED_TOOLTIP,
        }
    } else {
        MotionChip {
            on: view.motion,
            enabled: true,
            tooltip: MOTION_TOOLTIP,
        }
    }
}

// ------------------------------------------------------------------ easing

/// The cubic ease-in-out of `t`, clamped to 0..1.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let u = -2.0 * t + 2.0;
        1.0 - u * u * u / 2.0
    }
}

/// The cubic ease-out of `t`, clamped to 0..1.
pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u
}

fn clamp01(t: f32) -> f32 {
    if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
}

/// `x` as an `f32`: a share of 0..1 or a few pixels, which an `f32` holds.
#[expect(
    clippy::cast_possible_truncation,
    reason = "shares of 0..1 and small pixel values: an f32 holds them"
)]
pub(crate) fn narrow(x: f64) -> f32 {
    x as f32
}

/// How far `elapsed_ms` is through `duration_ms`, clamped to 0..1 (1.0 for no duration).
pub(crate) fn unit(elapsed_ms: i64, duration_ms: u32) -> f32 {
    if duration_ms == 0 {
        return 1.0;
    }
    let d = i64::from(duration_ms);
    let e = u32::try_from(elapsed_ms.clamp(0, d)).unwrap_or(duration_ms);
    narrow(f64::from(e) / f64::from(duration_ms))
}

/// Where `p` is between `start` and `end`, clamped to 0..1.
fn phase(p: f32, start: f32, end: f32) -> f32 {
    if end <= start {
        return if p >= end { 1.0 } else { 0.0 };
    }
    clamp01((p - start) / (end - start))
}

// ------------------------------------------------------------------ the transition

/// A move from one layout of a diagram to the next (ui-spec.md section 15.7, "Baseline
/// transition"): parts that leave fade out, parts that stay slide to their new places, parts
/// that arrive fade in while rising into place.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchTransition {
    /// Its id: the store's timer ends it only while it is the view's.
    pub id: u64,
    /// When it started (the store's clock).
    pub started_ms: i64,
    /// How long it moves ([`TRANSITION_MS`]).
    pub duration_ms: u32,
    /// The layout it leaves.
    pub from: Arc<ArchLayout>,
    /// The layout it arrives at.
    pub to: Arc<ArchLayout>,
    /// The keys of the parts that pulse once (wave 4: a part that has just become new).
    pub pulses: BTreeSet<String>,
}

impl ArchTransition {
    /// How long it lasts: its move, or [`PULSE_MS`] when something pulses, because a pulse
    /// outlives the move.
    pub fn lasts_ms(&self) -> u32 {
        if self.pulses.is_empty() {
            self.duration_ms
        } else {
            self.duration_ms.max(PULSE_MS)
        }
    }
}

/// Which layout a frame's part or link is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameRef {
    /// The index of a node or an edge of [`ArchTransition::from`].
    From(usize),
    /// The index of a node or an edge of [`ArchTransition::to`].
    To(usize),
}

/// A part in a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeFrame {
    /// The node it draws.
    pub node: FrameRef,
    /// Its rectangle at that moment.
    pub rect: Rect,
    /// Its opacity.
    pub opacity: f32,
}

/// A link in a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeFrame {
    /// The edge it draws.
    pub edge: FrameRef,
    /// Its route at that moment.
    pub route: Route,
    /// Its opacity.
    pub opacity: f32,
}

/// Every part's place and opacity and every link's route and opacity for a moment of a
/// transition.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchFrame {
    /// How far the move is (0 to 1).
    pub progress: f32,
    /// The move is over: the frame is the target layout.
    pub done: bool,
    /// The parts: those of the target first, in its order, then those that leave.
    pub nodes: Vec<NodeFrame>,
    /// The links: those of the target first, in its order, then those that leave.
    pub edges: Vec<EdgeFrame>,
}

/// The frame of `t` at `now_ms`.
///
/// Parts are matched by [`ArchNode::key`](super::ArchNode::key) and links by
/// [`ArchEdge::key`](super::ArchEdge::key). A part only in `from` leaves: it keeps its place and
/// fades from 1 to 0 over progress 0 to [`LEAVE_END`], linearly. A part in both stays: its
/// rectangle goes from the old one to the new one with [`ease_in_out_cubic`] over
/// [`MOVE_START`] to [`MOVE_END`]. A part only in `to` arrives: opacity 0 to 1 and a rise of
/// [`ARRIVE_RISE`] pixels into place with [`ease_out_cubic`] over [`ARRIVE_START`] to 1. The
/// links of `to` are routed between the rectangles of that moment; one that is new, or has an
/// arriving end, fades in like an arriving part. A link that leaves, or has a leaving end, keeps
/// its route and fades out like a leaving part. Before `started_ms` the frame is `from`; from
/// progress 1 on it is `to` exactly, and `done`.
pub fn arch_frame(t: &ArchTransition, now_ms: i64) -> ArchFrame {
    let elapsed = now_ms.saturating_sub(t.started_ms);
    if elapsed < 0 {
        return still(&t.from, FrameRef::From, 0.0, false);
    }
    let p = unit(elapsed, t.duration_ms);
    if p >= 1.0 {
        return still(&t.to, FrameRef::To, 1.0, true);
    }
    let (from, to) = (&*t.from, &*t.to);
    let from_nodes: HashMap<&str, usize> = from
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.key.as_str(), i))
        .collect();
    let to_nodes: HashSet<&str> = to.nodes.iter().map(|n| n.key.as_str()).collect();
    let from_edges: HashSet<&str> = from.edges.iter().map(|e| e.key.as_str()).collect();
    let to_edges: HashSet<&str> = to.edges.iter().map(|e| e.key.as_str()).collect();
    let leave = 1.0 - phase(p, 0.0, LEAVE_END);
    let moved = f64::from(ease_in_out_cubic(phase(p, MOVE_START, MOVE_END)));
    let arrive = ease_out_cubic(phase(p, ARRIVE_START, 1.0));
    let rise = ARRIVE_RISE * f64::from(1.0 - arrive);

    let mut nodes = Vec::with_capacity(to.nodes.len() + from.nodes.len());
    let mut rects = Vec::with_capacity(to.nodes.len());
    for (j, n) in to.nodes.iter().enumerate() {
        let old = from_nodes
            .get(n.key.as_str())
            .and_then(|i| from.nodes.get(*i));
        let (rect, opacity) = match old {
            Some(o) => (lerp_rect(o.rect, n.rect, moved), 1.0),
            None => (
                Rect {
                    y: n.rect.y + rise,
                    ..n.rect
                },
                arrive,
            ),
        };
        rects.push(rect);
        nodes.push(NodeFrame {
            node: FrameRef::To(j),
            rect,
            opacity,
        });
    }
    for (i, n) in from.nodes.iter().enumerate() {
        if !to_nodes.contains(n.key.as_str()) {
            nodes.push(NodeFrame {
                node: FrameRef::From(i),
                rect: n.rect,
                opacity: leave,
            });
        }
    }

    let lanes = moving_lanes(from, to, &rects, moved);
    let stays = |key: &str| from_nodes.contains_key(key);
    let mut edges = Vec::with_capacity(to.edges.len() + from.edges.len());
    for (k, e) in to.edges.iter().enumerate() {
        let (Some(a), Some(b), Some(na), Some(nb)) = (
            rects.get(e.from),
            rects.get(e.to),
            to.nodes.get(e.from),
            to.nodes.get(e.to),
        ) else {
            continue;
        };
        let staying = from_edges.contains(e.key.as_str()) && stays(&na.key) && stays(&nb.key);
        edges.push(EdgeFrame {
            edge: FrameRef::To(k),
            route: route(*a, *b, na.lane, nb.lane, &lanes, to.orientation),
            opacity: if staying { 1.0 } else { arrive },
        });
    }
    for (k, e) in from.edges.iter().enumerate() {
        let ends_stay = [e.from, e.to].iter().all(|i| {
            from.nodes
                .get(*i)
                .is_some_and(|n| to_nodes.contains(n.key.as_str()))
        });
        if !to_edges.contains(e.key.as_str()) || !ends_stay {
            edges.push(EdgeFrame {
                edge: FrameRef::From(k),
                route: e.route.clone(),
                opacity: leave,
            });
        }
    }
    ArchFrame {
        progress: p,
        done: false,
        nodes,
        edges,
    }
}

/// The fraction of a frame's link's route where its label or its status mark stands, so that
/// nothing jumps when the transition ends: a link of the target layout ([`FrameRef::To`]) stands
/// where [`label_frac`] puts it in that layout for the highlight `hl` of `view`; a link that
/// leaves where the layout it comes from put its mark ([`LabelPlaces::all`]). Nothing is placed
/// per frame.
///
/// [`LabelPlaces::all`]: super::LabelPlaces::all
pub fn frame_label_frac(
    view: &ArchView,
    t: &ArchTransition,
    hl: &Highlight,
    edge: FrameRef,
) -> f64 {
    match edge {
        FrameRef::To(k) => label_frac(view, &t.to, hl, k),
        FrameRef::From(k) => t.from.labels.all.get(k).copied().unwrap_or(0.5),
    }
}

/// The point of the frame's link `ef` where its label stands: [`point_at`] of that frame's route
/// at [`frame_label_frac`].
pub fn frame_label_point(
    view: &ArchView,
    t: &ArchTransition,
    hl: &Highlight,
    ef: &EdgeFrame,
) -> Point {
    point_at(&ef.route, frame_label_frac(view, t, hl, ef.edge))
}

/// The status marks of a frame of `t` (as [`link_marks`](super::link_marks) gives them for a
/// layout): one for every new, changed or removed link of `frame` whose label does not show
/// (a link that leaves shows none), each at its mark's fraction of that frame's route. A mark's
/// `edge` is an index of `frame.edges`.
pub fn frame_link_marks(
    view: &ArchView,
    t: &ArchTransition,
    frame: &ArchFrame,
    hl: &Highlight,
) -> Vec<LinkMark> {
    frame
        .edges
        .iter()
        .enumerate()
        .filter_map(|(p, ef)| {
            let (layout, k, shows) = match ef.edge {
                FrameRef::To(k) => (&*t.to, k, draws_label(view, &t.to, hl, k)),
                FrameRef::From(k) => (&*t.from, k, false),
            };
            let status = layout
                .edges
                .get(k)?
                .status
                .filter(|s| !shows && *s != Status::Unchanged)?;
            let f = layout.labels.all.get(k).copied().unwrap_or(0.5);
            Some(LinkMark {
                edge: p,
                at: point_at(&ef.route, f),
                status,
            })
        })
        .collect()
}

/// `layout` as it is, every part and link at full strength.
fn still(layout: &ArchLayout, side: fn(usize) -> FrameRef, progress: f32, done: bool) -> ArchFrame {
    ArchFrame {
        progress,
        done,
        nodes: layout
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| NodeFrame {
                node: side(i),
                rect: n.rect,
                opacity: 1.0,
            })
            .collect(),
        edges: layout
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| EdgeFrame {
                edge: side(i),
                route: e.route.clone(),
                opacity: 1.0,
            })
            .collect(),
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn lerp_rect(a: Rect, b: Rect, t: f64) -> Rect {
    Rect {
        x: lerp(a.x, b.x, t),
        y: lerp(a.y, b.y, t),
        w: lerp(a.w, b.w, t),
        h: lerp(a.h, b.h, t),
    }
}

/// The lanes of `to` for routing at a moment: their extents moving from those of `from` when
/// both have as many lanes, and the cards at `rects` (the parts of `to` at that moment).
fn moving_lanes(from: &ArchLayout, to: &ArchLayout, rects: &[Rect], moved: f64) -> Vec<LaneCards> {
    let extent = |r: Rect| match to.orientation {
        Orientation::Columns => (r.x, r.right()),
        Orientation::Bands => (r.y, r.bottom()),
    };
    let same_lanes = from.lanes.len() == to.lanes.len();
    to.lanes
        .iter()
        .enumerate()
        .map(|(l, lane)| {
            let (mut start, mut end) = extent(lane.rect);
            if same_lanes && let Some(old) = from.lanes.get(l) {
                let (s0, e0) = extent(old.rect);
                start = lerp(s0, start, moved);
                end = lerp(e0, end, moved);
            }
            let mut cards: Vec<(f64, f64)> = lane
                .nodes
                .iter()
                .filter_map(|i| rects.get(*i))
                .map(|r| match to.orientation {
                    Orientation::Columns => (r.y, r.bottom()),
                    Orientation::Bands => (r.x, r.right()),
                })
                .collect();
            cards.sort_by(|a, b| a.0.total_cmp(&b.0));
            LaneCards { start, end, cards }
        })
        .collect()
}

/// The strength of a part's glow at `now_ms` of `t`. `rest` is the glow of its age step (0.0
/// without one). A part that does not pulse keeps `rest`; one that does rises linearly to
/// [`PULSE_PEAK`] over the first [`PULSE_RISE`] of [`PULSE_MS`] and settles back to `rest` with
/// [`ease_out_cubic`] over the remainder. Before the start and from [`PULSE_MS`] on it is
/// `rest`.
pub fn pulse_glow(t: &ArchTransition, key: &str, rest: f32, now_ms: i64) -> f32 {
    if !t.pulses.contains(key) {
        return rest;
    }
    let elapsed = now_ms.saturating_sub(t.started_ms);
    if elapsed < 0 || elapsed >= i64::from(PULSE_MS) {
        return rest;
    }
    let p = unit(elapsed, PULSE_MS);
    if p <= PULSE_RISE {
        rest + (PULSE_PEAK - rest) * (p / PULSE_RISE)
    } else {
        let u = (p - PULSE_RISE) / (1.0 - PULSE_RISE);
        PULSE_PEAK + (rest - PULSE_PEAK) * ease_out_cubic(u)
    }
}

/// The opacity of a part's new status badge at `now_ms` of `t`: 0.0 at the start, rising
/// linearly to 1.0 at [`BADGE_MS`] and staying there; the old badge's is one minus it.
pub fn badge_fade(t: &ArchTransition, now_ms: i64) -> f32 {
    unit(now_ms.saturating_sub(t.started_ms), BADGE_MS)
}

// ------------------------------------------------------------------ the glide

/// Where the picture is: its zoom and the offset of its top left corner on the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// The zoom (1.0 is 100 %).
    pub zoom: f64,
    /// The offset across, in screen pixels.
    pub x: f32,
    /// The offset down, in screen pixels.
    pub y: f32,
}

/// Where the picture is at `now_ms` of a glide from `from` to `to` that started at
/// `started_ms` (Fit, the zoom buttons and keys, scrolling to a part): each of the three values
/// goes its way with [`ease_out_cubic`] over [`GLIDE_MS`], so that zoom and offset on one
/// straight path keep the anchor of a zoom still. The flag says the glide is over; from then on
/// the result is `to` exactly. Before `started_ms` it is `from`.
pub fn glide_frame(from: Viewport, to: Viewport, started_ms: i64, now_ms: i64) -> (Viewport, bool) {
    let elapsed = now_ms.saturating_sub(started_ms);
    if elapsed < 0 {
        return (from, false);
    }
    let t = unit(elapsed, GLIDE_MS);
    if t >= 1.0 {
        return (to, true);
    }
    let e = ease_out_cubic(t);
    (
        Viewport {
            zoom: lerp(from.zoom, to.zoom, f64::from(e)),
            x: from.x + (to.x - from.x) * e,
            y: from.y + (to.y - from.y) * e,
        },
        false,
    )
}

// ------------------------------------------------------------------ the dots

/// How strongly the dots of `view` show at `now_ms`: 0.0 when motion is off and while a
/// transition moves the links; otherwise 1.0 until [`FLOW_REST_MS`] − [`FLOW_REST_FADE_MS`]
/// have passed since the last touch of the diagram, then falling linearly to 0.0 at
/// [`FLOW_REST_MS`], and 0.0 after it.
pub fn flow_level(state: &AppState, view: &ArchView, now_ms: i64) -> f32 {
    if !motion_on(state, view) || view.transition.is_some() {
        return 0.0;
    }
    let idle = now_ms.saturating_sub(view.flow_since_ms);
    let full = i64::from(FLOW_REST_MS - FLOW_REST_FADE_MS);
    if idle <= full {
        return 1.0;
    }
    1.0 - unit(idle - full, FLOW_REST_FADE_MS)
}

/// A dot on a link, or on a message of a sequence, at a moment.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowMark {
    /// The link: an index of [`ArchLayout::edges`]. In a sequence mark
    /// ([`sequence_marks`](super::sequence_marks)), the index of the message's row in
    /// [`FlowLayout::rows`](super::FlowLayout::rows).
    pub edge: usize,
    /// Where it is (in a sequence mark, on the message's row in the sequence's layout units).
    pub at: Point,
    /// Its radius in pixels at 100 %.
    pub radius: f32,
    /// Its opacity.
    pub opacity: f32,
    /// Its colour: the tone of the part the link leaves; `None` paints it `muted`.
    pub tone: Option<Tone>,
    /// The link's status: a new link's dots are painted in `add` (a removed link has none).
    pub status: Option<Status>,
}

/// How a link's dots run: how many, one run, the radius, the opacity and the tone.
struct Run {
    count: u32,
    period_ms: u32,
    radius: f32,
    opacity: f32,
    tone: Option<Tone>,
}

/// How the dots of the link `k` run, or `None` when it carries none: a lit link two, a link at
/// rest one (only with at most [`FLOW_MAX_LINKS`] links drawn), a link that steps back or is
/// removed none.
fn run_of(layout: &ArchLayout, hl: &Highlight, k: usize) -> Option<Run> {
    let e = layout.edges.get(k)?;
    if e.status == Some(Status::Removed) {
        return None;
    }
    let mut run = match edge_strength(hl, layout, k) {
        Strength::Lit => Run {
            count: 2,
            period_ms: FLOW_LIT_MS,
            radius: FLOW_LIT_RADIUS,
            opacity: 1.0,
            tone: layout.nodes.get(e.from).map(|n| n.tone),
        },
        Strength::Normal if layout.edges.len() <= FLOW_MAX_LINKS => Run {
            count: 1,
            period_ms: FLOW_CALM_MS,
            radius: FLOW_CALM_RADIUS,
            opacity: FLOW_CALM_OPACITY,
            tone: None,
        },
        Strength::Normal | Strength::Stepped => return None,
    };
    if e.approximate {
        run.opacity *= FLOW_APPROXIMATE;
    }
    Some(run)
}

/// The FNV-1a hash of `bytes`.
fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
    })
}

/// Where a link's dots start in their period: a stable hash of its key, scaled to 0..1, so that
/// links never run in step.
fn phase_of(key: &str) -> f64 {
    f64::from(fnv1a(key.as_bytes())) / 4_294_967_296.0
}

/// The dots of `layout` at `now_ms` for the highlight `hl` and the level `level`
/// ([`flow_level`]); none when `level` is 0.0 (ui-spec.md section 15.8).
///
/// A lit link carries two dots half a period apart, period [`FLOW_LIT_MS`], radius
/// [`FLOW_LIT_RADIUS`], in the tone of the part it leaves. A link at rest carries one, period
/// [`FLOW_CALM_MS`], radius [`FLOW_CALM_RADIUS`], no tone, opacity [`FLOW_CALM_OPACITY`], and
/// only when the layout draws at most [`FLOW_MAX_LINKS`] links. A link that steps back or is
/// removed carries none; a mark carries its link's status, so a new link's dots say so. An approximate link's dots keep [`FLOW_APPROXIMATE`] of their opacity.
/// A dot's place on its way is `((now mod period) / period + phase + k / n) mod 1`, the phase
/// being a stable hash of the link's key; it fades in over the first [`FLOW_FADE`] of the way and
/// out over the last, and every opacity is multiplied by `level`.
pub fn flow_marks(layout: &ArchLayout, hl: &Highlight, level: f32, now_ms: i64) -> Vec<FlowMark> {
    if level <= 0.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (k, e) in layout.edges.iter().enumerate() {
        let Some(run) = run_of(layout, hl, k) else {
            continue;
        };
        let period = i64::from(run.period_ms);
        let into = u32::try_from(now_ms.rem_euclid(period)).unwrap_or(0);
        let start = f64::from(into) / f64::from(run.period_ms) + phase_of(&e.key);
        for i in 0..run.count {
            let place = (start + f64::from(i) / f64::from(run.count)).rem_euclid(1.0);
            let fade = narrow(place.min(1.0 - place)) / FLOW_FADE;
            out.push(FlowMark {
                edge: k,
                at: point_at(&e.route, place),
                radius: run.radius,
                opacity: run.opacity * fade.clamp(0.0, 1.0) * level,
                tone: run.tone,
                status: e.status,
            });
        }
    }
    out
}

/// `marks` without the dots whose centre lies in one of `boxes` (the shown labels' boxes,
/// [`shown_label_boxes`](super::shown_label_boxes)): the dots pass under the labels.
pub fn outside_labels(marks: Vec<FlowMark>, boxes: &[Rect]) -> Vec<FlowMark> {
    marks
        .into_iter()
        .filter(|m| !boxes.iter().any(|b| b.contains(m.at)))
        .collect()
}

/// Whether any dot runs in `layout` for `hl` at `level`: the view keeps its timer only then.
pub fn flow_running(layout: &ArchLayout, hl: &Highlight, level: f32) -> bool {
    level > 0.0 && (0..layout.edges.len()).any(|k| run_of(layout, hl, k).is_some())
}

#[cfg(test)]
#[path = "motion_tests.rs"]
mod tests;
