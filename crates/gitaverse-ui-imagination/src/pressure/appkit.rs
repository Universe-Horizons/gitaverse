//! `AppKit` tablet data as pen samples: the platform-independent half of the macOS source.
//!
//! `gitaverse-ui-macos-pen` copies each tablet `NSEvent` into a [`TabletEvent`] with `AppKit`'s own
//! values; [`TabletState`] turns them into [`TabletSample`]s that a [`SampleQueue`] pairs with
//! GPUI's pointer events, as on X11, each with the event's own timestamp. Nothing here calls `AppKit`, so it is unit-tested on every
//! platform:
//!
//! - **Position:** `AppKit`'s `locationInWindow` is in points from the bottom-left corner. GPUI
//!   flips it with the content view's height into points from the top-left; the samples are
//!   kept in physical pixels like X11's, so the flipped point is multiplied by the window's
//!   backing scale ([`window_position`]).
//! - **Pressure** is the tablet point's own (16 bits) while it is the same press as
//!   `NSEvent`'s, read finer, and `NSEvent`'s otherwise ([`PointEvent::pen_pressure`]): for a
//!   pen's mouse events `NSEvent` answers with the mouse event's pressure, which macOS keeps in
//!   8 bits (256 steps). A sample whose two pressures are more than one of those steps apart
//!   (a driver that shapes them differently) keeps `NSEvent`'s and is counted
//!   ([`PRESSURES_APART`]), so reading the tablet point never changes how a pen responds. The
//!   pressure is clamped to 0..=1 ([`normalize_pressure`]). **Tilt** is clamped to -1..=1 with
//!   y negated, so that positive y leans towards the user as on X11 ([`normalize_tilt`]). Tilt
//!   is stored only once the device has reported a non-zero tilt since it came near, so a pen
//!   without tilt sensors does not write `0, 0` into every point.
//! - **Proximity:** a pen is near between its entering and leaving proximity events. A tablet
//!   sample while nothing is near (the pen was already near when the editor opened) counts as
//!   the pen coming near; a plain mouse event means no pen drives the pointer (its leaving
//!   event can go to another application), unless a stroke is being drawn or a tablet sample
//!   came within [`PEN_MOUSE_GRACE`]: then it is only counted
//!   ([`SourceDiag::mouse_events_during_pen`]), because some drivers mix plain mouse events
//!   into a pen's stream and the stroke must not drop to simulated pressure. Which end is near
//!   comes from the proximity event's device type ([`pen_end`]).
//! - **Diagnostics:** every event is tallied by kind and sent to the pen trace
//!   ([`super::diag::trace`]); a tablet point's row holds both of its pressures as the event
//!   carried them ([`TraceRow::tablet`], [`TraceRow::nsevent`]) beside the one used, and ends
//!   its subtype with `apart` when the two were too far apart for the tablet point's to be
//!   used. Those samples are tallied a second time, as [`PRESSURES_APART`]. A tablet sample
//!   addressed to another window ([`TabletEvent::OtherWindow`]) is only tallied, as
//!   `"other window"`. Once any tablet sample or proximity event has arrived,
//!   [`TabletState::tablet_seen`] stays true, so the Pen popover's hints do not disappear when
//!   the popover is opened with a mouse.

use std::time::{Duration, Instant};

pub use gitaverse_ui_macos_pen::{
    MOUSE_PRESSURE_STEP, PointEvent, PressureChoice, ProximityEvent, TabletEvent, device_type,
};

use super::diag::{self, LiveSample, SourceDiag, TraceMatch, TraceRow, TraceSource};
use super::{EventClock, PenSample, SampleQueue, TabletSample};

/// A plain mouse event this soon after a tablet sample, or during a stroke, does not mean the
/// pen went away: it is only counted.
pub const PEN_MOUSE_GRACE: Duration = Duration::from_millis(250);

/// The kind under which [`SourceDiag::event_tally`] counts the tablet samples whose two
/// pressures were more than [`MOUSE_PRESSURE_STEP`] apart ([`PressureChoice::Apart`]): the
/// tablet point's own was not a finer reading of `NSEvent`'s, and `NSEvent`'s was used. Each
/// is counted as a `"point"` too.
pub const PRESSURES_APART: &str = "pressures apart";

/// Which device is near the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PenEnd {
    /// The pen's tip.
    Tip,
    /// The pen's eraser end.
    Eraser,
    /// A puck (tablet mouse).
    Puck,
    /// A device `AppKit` did not name (or a pen first seen through a sample).
    Unknown,
}

impl PenEnd {
    /// The status line's name for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tip => "pen tip",
            Self::Eraser => "eraser end (eraser tool)",
            Self::Puck => "puck",
            Self::Unknown => "pen",
        }
    }
}

/// The end for an `NSPointingDeviceType` value.
pub fn pen_end(device: usize) -> PenEnd {
    match device {
        device_type::PEN => PenEnd::Tip,
        device_type::ERASER => PenEnd::Eraser,
        device_type::CURSOR => PenEnd::Puck,
        _ => PenEnd::Unknown,
    }
}

/// The window position in physical pixels from the top-left corner, as X11 samples are, of
/// `AppKit`'s `location` (points from the bottom-left), for a content view `content_height`
/// points high and a backing scale of `backing_scale` pixels per point.
#[expect(
    clippy::cast_possible_truncation,
    reason = "window coordinates fit in f32"
)]
pub fn window_position(
    location: (f64, f64),
    content_height: f64,
    backing_scale: f64,
) -> (f32, f32) {
    let scale = if backing_scale.is_finite() && backing_scale > 0.0 {
        backing_scale
    } else {
        1.0
    };
    (
        (location.0 * scale) as f32,
        ((content_height - location.1) * scale) as f32,
    )
}

/// `AppKit`'s pressure, clamped to 0..=1 (0 when not a number).
pub fn normalize_pressure(pressure: f32) -> f32 {
    if pressure.is_nan() {
        0.0
    } else {
        pressure.clamp(0.0, 1.0)
    }
}

/// `AppKit`'s tilt in the drawing's convention: each axis -1..=1, x positive to the right and y
/// positive towards the user (`AppKit`'s y is positive away from the user, so it is negated).
#[expect(clippy::cast_possible_truncation, reason = "tilt is -1..=1")]
pub fn normalize_tilt(tilt: (f64, f64)) -> (f32, f32) {
    let axis = |v: f64| {
        if v.is_nan() {
            0.0
        } else {
            v.clamp(-1.0, 1.0) as f32
        }
    };
    // `0.0 - y` rather than `-y`, so a zero tilt stays +0.
    (axis(tilt.0), axis(0.0 - tilt.1))
}

/// The tablet point's own pressure as the trace keeps it: as read, neither chosen nor clamped.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a pressure of 0 to 1 in 16 bits is exact enough in an f32"
)]
fn trace_value(own: f64) -> f32 {
    own as f32
}

/// A one-word name of a pen end for the trace (no spaces or commas).
fn end_name(end: PenEnd) -> &'static str {
    match end {
        PenEnd::Tip => "tip",
        PenEnd::Eraser => "eraser",
        PenEnd::Puck => "puck",
        PenEnd::Unknown => "unknown",
    }
}

/// The trace row of a tablet point `p` of the pen end `end`: its sample's position (physical
/// pixels) and event time, the pressure the pipeline takes (`used`), and both pressures as the
/// event carried them. The subtype is the device and its end, and ends with `apart` when the
/// two pressures were too far apart for the tablet point's own to be used.
fn point_row(p: &PointEvent, end: PenEnd, at: (f32, f32), used: f32, time: Instant) -> TraceRow {
    let apart = if p.pressure_choice() == PressureChoice::Apart {
        " apart"
    } else {
        ""
    };
    TraceRow {
        at: time,
        source: TraceSource::Monitor,
        kind: "point",
        subtype: format!("{} {}{apart}", p.device_id, end_name(end)),
        x: at.0,
        y: at.1,
        scale: 0.0,
        pressure: Some(used),
        matched: None,
        used: None,
        tablet: p.tablet_pressure.map(trace_value),
        nsevent: Some(p.pressure),
    }
}

/// The device near the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Near {
    device_id: usize,
    end: PenEnd,
}

/// What the macOS source knows: proximity, the recent samples and the last pen state.
#[derive(Debug, Clone, Default)]
pub struct TabletState {
    near: Option<Near>,
    /// The last device a proximity event named, kept when a mouse event clears `near`, so the
    /// end is known again when its samples resume.
    known: Option<Near>,
    tilt_seen: bool,
    samples: SampleQueue,
    clock: EventClock,
    last: Option<PenSample>,
    /// When the last tablet sample was read.
    last_point_at: Option<Instant>,
    /// A stroke is being drawn (from `begin_stroke` to `end_stroke` or a proximity change).
    stroke: bool,
    /// Plain mouse events kept out while the pen was near, since it came near.
    mouse_during_pen: u32,
    /// Events by kind.
    tally: Vec<(&'static str, u32)>,
    /// A tablet sample or proximity event has arrived since the source started.
    seen: bool,
}

impl TabletState {
    /// Records one event.
    pub fn apply(&mut self, event: TabletEvent, now: Instant) {
        match event {
            TabletEvent::Proximity(p) if p.entering => {
                diag::tally(&mut self.tally, "proximity");
                self.seen = true;
                let near = Near {
                    device_id: p.device_id,
                    end: pen_end(p.device_type),
                };
                self.near = Some(near);
                self.known = Some(near);
                self.tilt_seen = false;
                self.samples.clear();
                self.last = None;
                self.last_point_at = None;
                self.stroke = false;
                self.mouse_during_pen = 0;
                Self::trace_other(now, "proximity", || {
                    format!("enter {} {}", p.device_id, end_name(near.end))
                });
            }
            TabletEvent::Proximity(p) => {
                diag::tally(&mut self.tally, "proximity");
                self.seen = true;
                if self.near.is_none_or(|n| n.device_id == p.device_id) {
                    self.leave();
                }
                Self::trace_other(now, "proximity", || {
                    format!("leave {} {}", p.device_id, end_name(pen_end(p.device_type)))
                });
            }
            TabletEvent::Mouse => {
                diag::tally(&mut self.tally, "mouse");
                let kept = self.mouse_keeps_pen(now);
                if kept {
                    self.mouse_during_pen = self.mouse_during_pen.saturating_add(1);
                } else {
                    self.leave();
                }
                Self::trace_other(now, "mouse", || {
                    if kept { "kept" } else { "left" }.to_owned()
                });
            }
            TabletEvent::Point(p) => {
                diag::tally(&mut self.tally, "point");
                if p.pressure_choice() == PressureChoice::Apart {
                    diag::tally(&mut self.tally, PRESSURES_APART);
                }
                self.seen = true;
                self.point(&p, now);
            }
            TabletEvent::OtherWindow => diag::tally(&mut self.tally, "other window"),
        }
    }

    /// Whether a plain mouse event at `now` leaves the pen near: one is near and a stroke is
    /// being drawn or its last sample is younger than [`PEN_MOUSE_GRACE`].
    fn mouse_keeps_pen(&self, now: Instant) -> bool {
        self.near.is_some()
            && (self.stroke
                || self
                    .last_point_at
                    .is_some_and(|t| now.saturating_duration_since(t) <= PEN_MOUSE_GRACE))
    }

    /// A trace row for an event without a position (proximity, mouse).
    fn trace_other(now: Instant, kind: &'static str, subtype: impl FnOnce() -> String) {
        diag::trace(|| TraceRow {
            at: now,
            source: TraceSource::Monitor,
            kind,
            subtype: subtype(),
            x: 0.0,
            y: 0.0,
            scale: 0.0,
            pressure: None,
            matched: None,
            used: None,
            tablet: None,
            nsevent: None,
        });
    }

    fn leave(&mut self) {
        self.near = None;
        self.tilt_seen = false;
        self.samples.clear();
        self.last = None;
        self.last_point_at = None;
        self.stroke = false;
    }

    fn point(&mut self, p: &PointEvent, now: Instant) {
        if self.near.is_none() {
            let end = self
                .known
                .filter(|k| k.device_id == p.device_id)
                .map_or(PenEnd::Unknown, |k| k.end);
            self.near = Some(Near {
                device_id: p.device_id,
                end,
            });
            self.mouse_during_pen = 0;
        }
        self.last_point_at = Some(now);
        let (x, y) = window_position(p.location, p.content_height, p.backing_scale);
        let tilt = normalize_tilt(p.tilt);
        if tilt != (0.0, 0.0) {
            self.tilt_seen = true;
        }
        let pen = PenSample {
            pressure: normalize_pressure(p.pen_pressure()),
            tilt: self.tilt_seen.then_some(tilt),
        };
        self.last = Some(pen);
        let time = self.clock.at(p.timestamp, now);
        self.samples.push(TabletSample {
            x,
            y,
            pen,
            at: now,
            time: Some(time),
        });
        let end = self.near.map_or(PenEnd::Unknown, |n| n.end);
        diag::trace(|| point_row(p, end, (x, y), pen.pressure, time));
    }

    /// Whether a pen (or puck) is near the tablet.
    pub fn has_tablet(&self) -> bool {
        self.near.is_some()
    }

    /// Whether a tablet sample or proximity event has arrived since the source started, even
    /// if the pen has left since.
    pub fn tablet_seen(&self) -> bool {
        self.seen
    }

    /// The end near the tablet.
    pub fn end(&self) -> Option<PenEnd> {
        self.near.map(|n| n.end)
    }

    /// Whether the eraser end is near.
    pub fn eraser_end(&self) -> bool {
        self.end() == Some(PenEnd::Eraser)
    }

    /// A stroke starts: the next pointer event is the press.
    pub fn begin_stroke(&mut self) {
        self.samples.begin_stroke();
        self.stroke = true;
    }

    /// The stroke ended: plain mouse events count as the pen leaving again once its samples
    /// are older than [`PEN_MOUSE_GRACE`].
    pub fn end_stroke(&mut self) {
        self.stroke = false;
    }

    /// The newest tablet sample while a pen is near (the Pen popover's test strip).
    pub fn live(&self) -> Option<LiveSample> {
        self.near?;
        self.samples.latest().map(|s| LiveSample {
            pressure: s.pen.pressure,
            at: s.at,
        })
    }

    /// What the source knows about itself: stray mouse events and the event tally.
    pub fn diag(&self) -> SourceDiag {
        SourceDiag {
            mouse_events_during_pen: self.mouse_during_pen,
            pressure_range: None,
            event_tally: self.tally.clone(),
        }
    }

    /// How the last matched pointer event found its sample.
    pub fn last_match(&self) -> Option<TraceMatch> {
        self.samples.last_match()
    }

    /// The pen state for a GPUI pointer event at `pos` (logical pixels, `scale` GPUI's scale
    /// factor), when a pen is near and a sample matches; the sample is used up.
    pub fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.near?;
        self.samples.take(pos, scale, now).map(|s| s.pen)
    }

    /// When the event of the sample [`Self::sample`] returned last happened.
    pub fn event_time(&self) -> Option<Instant> {
        self.samples.event_time()
    }

    /// The status line's description: which end is near, and the last pressure and tilt read.
    pub fn label(&self) -> String {
        let Some(near) = self.near else {
            return "macOS tablet events, no pen near the tablet".to_owned();
        };
        let end = near.end.label();
        match self.last {
            None => format!("macOS tablet, {end}"),
            Some(PenSample {
                pressure,
                tilt: Some((tx, ty)),
            }) => format!("macOS tablet, {end}, pressure {pressure:.2}, tilt {tx:.2} {ty:.2}"),
            Some(PenSample {
                pressure,
                tilt: None,
            }) => format!("macOS tablet, {end}, pressure {pressure:.2}, no tilt"),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    clippy::unchecked_time_subtraction,
    clippy::cast_possible_truncation,
    reason = "test data"
)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A sample whose tablet point carries no pressure of its own: `pressure` is `NSEvent`'s.
    fn point(location: (f64, f64), pressure: f32, tilt: (f64, f64)) -> TabletEvent {
        TabletEvent::Point(PointEvent {
            location,
            content_height: 600.0,
            backing_scale: 2.0,
            pressure,
            tablet_pressure: None,
            tilt,
            device_id: 7,
            timestamp: 100.0,
        })
    }

    /// A pen's sample at `x` as macOS delivers it: `NSEvent`'s pressure is the mouse event's
    /// 8 bits of the tablet point's 16-bit `level`.
    fn fine_point(x: f64, level: u16) -> TabletEvent {
        TabletEvent::Point(PointEvent {
            location: (x, 550.0),
            content_height: 600.0,
            backing_scale: 2.0,
            pressure: f32::from(u8::try_from(level / 257).unwrap()) / 255.0,
            tablet_pressure: Some(f64::from(level) / 65_535.0),
            tilt: (0.0, 0.0),
            device_id: 7,
            timestamp: 100.0,
        })
    }

    fn proximity(entering: bool, device_type: usize) -> TabletEvent {
        TabletEvent::Proximity(ProximityEvent {
            entering,
            device_type,
            device_id: 7,
        })
    }

    #[test]
    fn positions_are_flipped_and_scaled_to_physical_pixels() {
        // 10 points from the left and 20 from the bottom of a 600-point view at 2x.
        assert_eq!(window_position((10.0, 20.0), 600.0, 2.0), (20.0, 1160.0));
        // At 1x the flip alone.
        assert_eq!(window_position((10.0, 600.0), 600.0, 1.0), (10.0, 0.0));
        // A broken scale counts as 1.
        assert_eq!(window_position((10.0, 20.0), 600.0, 0.0), (10.0, 580.0));
        assert_eq!(
            window_position((10.0, 20.0), 600.0, f64::NAN),
            (10.0, 580.0)
        );
    }

    #[test]
    fn pressure_and_tilt_are_normalized() {
        assert_eq!(normalize_pressure(0.42), 0.42);
        assert_eq!(normalize_pressure(1.5), 1.0);
        assert_eq!(normalize_pressure(-0.1), 0.0);
        assert_eq!(normalize_pressure(f32::NAN), 0.0);
        // y is negated: AppKit's "away from the user" becomes negative.
        assert_eq!(normalize_tilt((0.25, 0.5)), (0.25, -0.5));
        assert_eq!(normalize_tilt((-2.0, -3.0)), (-1.0, 1.0));
        assert_eq!(normalize_tilt((f64::NAN, 0.0)), (0.0, 0.0));
        assert!(normalize_tilt((0.0, 0.0)).1.is_sign_positive());
    }

    #[test]
    fn the_tablet_points_own_pressure_reaches_the_stroke() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        // 42,880 of 65,535: `NSEvent` says 166 / 255 (0.6510), the tablet point 0.654307.
        s.apply(fine_point(100.0, 42_880), now);
        let pen = s.sample((100.0, 50.0), 2.0, now).unwrap();
        assert_eq!(pen.pressure, (42_880.0_f64 / 65_535.0) as f32);
        assert!(pen.pressure > 166.0 / 255.0 && pen.pressure < 167.0 / 255.0);
        // The live reading and the status take it too.
        s.apply(fine_point(101.0, 8090), now);
        assert_eq!(s.live().unwrap().pressure, (8090.0_f64 / 65_535.0) as f32);
        assert!(s.label().contains("pressure 0.12"), "{}", s.label());
        // A touch too light for 8 bits (under 1 / 255) is not lost.
        s.apply(fine_point(102.0, 131), now);
        assert_eq!(
            s.sample((102.0, 50.0), 2.0, now).unwrap().pressure,
            (131.0_f64 / 65_535.0) as f32
        );
        // A tablet point without pressure (a driver that fills only the mouse pressure):
        // `NSEvent`'s is kept.
        s.apply(
            TabletEvent::Point(PointEvent {
                location: (103.0, 550.0),
                content_height: 600.0,
                backing_scale: 2.0,
                pressure: 0.6,
                tablet_pressure: Some(0.0),
                tilt: (0.0, 0.0),
                device_id: 7,
                timestamp: 100.0,
            }),
            now,
        );
        assert_eq!(s.sample((103.0, 50.0), 2.0, now).unwrap().pressure, 0.6);
        // A reading out of range is clamped like `NSEvent`'s.
        s.apply(
            TabletEvent::Point(PointEvent {
                location: (104.0, 550.0),
                content_height: 600.0,
                backing_scale: 2.0,
                pressure: 1.498,
                tablet_pressure: Some(1.5),
                tilt: (0.0, 0.0),
                device_id: 7,
                timestamp: 100.0,
            }),
            now,
        );
        assert_eq!(s.sample((104.0, 50.0), 2.0, now).unwrap().pressure, 1.0);
        // Every one of these was the tablet point's own or `NSEvent`'s without a disagreement.
        assert_eq!(s.diag().event_tally, [("point", 5), ("proximity", 1)]);
    }

    /// A pen's sample at `x` whose tablet point says `tablet` and whose `NSEvent` says
    /// `nsevent`.
    fn two_pressures(x: f64, tablet: f64, nsevent: f32) -> TabletEvent {
        TabletEvent::Point(PointEvent {
            location: (x, 550.0),
            content_height: 600.0,
            backing_scale: 2.0,
            pressure: nsevent,
            tablet_pressure: Some(tablet),
            tilt: (0.0, 0.0),
            device_id: 7,
            timestamp: 100.0,
        })
    }

    #[test]
    fn two_pressures_apart_keep_nsevents_and_are_counted() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        // A driver that shapes the tablet point's pressure differently from the mouse
        // event's (here: twice as firm). The tablet point's is then no finer reading of the
        // press the app always drew with: `NSEvent`'s is kept, and the sample is counted.
        let coarse = 100.0 / 255.0;
        s.apply(two_pressures(100.0, 0.8, coarse), now);
        assert_eq!(s.sample((100.0, 50.0), 2.0, now).unwrap().pressure, coarse);
        assert_eq!(s.live().unwrap().pressure, coarse);
        assert_eq!(
            s.diag().event_tally,
            [("point", 1), (PRESSURES_APART, 1), ("proximity", 1)]
        );
        // One 8-bit step apart is still the same press, read finer; a 16-bit level more is
        // not.
        let step = MOUSE_PRESSURE_STEP;
        let own = f64::from(coarse) + step;
        s.apply(two_pressures(101.0, own, coarse), now);
        assert_eq!(
            s.sample((101.0, 50.0), 2.0, now).unwrap().pressure,
            own as f32
        );
        s.apply(two_pressures(102.0, own + 1.0 / 65_535.0, coarse), now);
        assert_eq!(s.sample((102.0, 50.0), 2.0, now).unwrap().pressure, coarse);
        s.apply(two_pressures(103.0, f64::from(coarse) - step, coarse), now);
        assert_eq!(
            s.sample((103.0, 50.0), 2.0, now).unwrap().pressure,
            (f64::from(coarse) - step) as f32
        );
        assert_eq!(
            s.diag().event_tally,
            [("point", 4), (PRESSURES_APART, 2), ("proximity", 1)]
        );
        // The tally lasts as long as the source: it is not a stroke's, and a pen coming near
        // again does not start it over.
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(fine_point(104.0, 42_880), now);
        assert_eq!(
            s.diag().event_tally,
            [("point", 5), (PRESSURES_APART, 2), ("proximity", 2)]
        );
    }

    #[test]
    fn the_trace_row_of_a_tablet_point_holds_both_pressures_and_marks_them_apart() {
        let now = Instant::now();
        let coarse = 100.0 / 255.0;
        // One press read twice: the row's pressure is the tablet point's own.
        let TabletEvent::Point(same) = fine_point(100.0, 42_880) else {
            return;
        };
        let row = point_row(&same, PenEnd::Tip, (200.0, 100.0), same.pen_pressure(), now);
        assert_eq!((row.source, row.kind), (TraceSource::Monitor, "point"));
        assert_eq!(row.subtype, "7 tip");
        assert_eq!((row.x, row.y, row.scale), (200.0, 100.0, 0.0));
        assert_eq!(row.tablet, Some((42_880.0_f64 / 65_535.0) as f32));
        assert_eq!(row.nsevent, Some(166.0 / 255.0));
        assert_eq!(row.pressure, row.tablet);
        assert_eq!((row.matched, row.used), (None, None));
        // Two pressures apart: the row's pressure is `NSEvent`'s, both are there as read, and
        // the subtype says so.
        let TabletEvent::Point(apart) = two_pressures(100.0, 0.8, coarse) else {
            return;
        };
        let row = point_row(
            &apart,
            PenEnd::Eraser,
            (200.0, 100.0),
            apart.pen_pressure(),
            now,
        );
        assert_eq!(row.subtype, "7 eraser apart");
        assert_eq!(row.tablet, Some(0.8));
        assert_eq!(row.nsevent, Some(coarse));
        assert_eq!(row.pressure, Some(coarse));
        // A tablet point without a pressure of its own is no disagreement.
        let TabletEvent::Point(none) = point((100.0, 550.0), 0.6, (0.0, 0.0)) else {
            return;
        };
        let row = point_row(&none, PenEnd::Unknown, (200.0, 100.0), 0.6, now);
        assert_eq!(row.subtype, "7 unknown");
        assert_eq!((row.tablet, row.nsevent), (None, Some(0.6)));
    }

    #[test]
    fn a_stroke_with_two_pressures_apart_is_drawn_with_nsevents_in_256_steps() {
        use super::super::PenInput;
        use super::super::diag::PressureSteps;
        // The same 40 samples as below, from a driver whose tablet point runs a third
        // firmer than its mouse pressure: every sample keeps `NSEvent`'s 8 bits, so the
        // stroke is what it was before the tablet point was read, and "Last stroke" says so.
        let now = Instant::now();
        let state = std::rc::Rc::new(std::cell::RefCell::new(TabletState::default()));
        let mut input = PenInput::with_hardware(Box::new(State(state.clone())));
        state
            .borrow_mut()
            .apply(proximity(true, device_type::PEN), now);
        input.begin_stroke((100.0, 50.0), now);
        let mut drawn = Vec::new();
        for i in 0..40u16 {
            let level = 13_107 + i * 1009;
            let x = 100.0 + f64::from(i);
            let nsevent = f32::from(u8::try_from(level / 257).unwrap()) / 255.0;
            let own = f64::from(level) / 65_535.0 * 4.0 / 3.0;
            state
                .borrow_mut()
                .apply(two_pressures(x, own, nsevent), now);
            drawn.push((input.sample((x as f32, 50.0), 2.0, now).pressure, nsevent));
        }
        input.end_stroke();
        assert!(
            drawn.iter().all(|(pen, nsevent)| pen == nsevent),
            "{drawn:?}"
        );
        let stats = input.stroke_stats();
        assert_eq!((stats.events, stats.hardware), (40, 40));
        assert_eq!(stats.pressure_steps(), Some(PressureSteps::Coarse));
        assert_eq!(
            state.borrow().diag().event_tally,
            [("point", 40), (PRESSURES_APART, 40), ("proximity", 1)]
        );
        assert!(
            input
                .status()
                .ends_with("; events seen: 40 pen, 40 with pressures apart, 1 proximity"),
            "{}",
            input.status()
        );
    }

    #[test]
    fn a_stroke_of_tablet_point_pressures_comes_in_fine_steps() {
        use super::super::PenInput;
        use super::super::diag::PressureSteps;
        // The same pen movement read both ways: 40 samples pressing from 0.2 to 0.8.
        let stroke = |own: bool| {
            let now = Instant::now();
            let state = std::rc::Rc::new(std::cell::RefCell::new(TabletState::default()));
            let mut input = PenInput::with_hardware(Box::new(State(state.clone())));
            state
                .borrow_mut()
                .apply(proximity(true, device_type::PEN), now);
            input.begin_stroke((100.0, 50.0), now);
            for i in 0..40u16 {
                let level = 13_107 + i * 1009;
                let x = 100.0 + f64::from(i);
                let mut event = fine_point(x, level);
                if !own && let TabletEvent::Point(p) = &mut event {
                    // What the app read before: `NSEvent`'s pressure alone.
                    p.tablet_pressure = None;
                }
                state.borrow_mut().apply(event, now);
                input.sample((x as f32, 50.0), 2.0, now);
            }
            input.end_stroke();
            input.stroke_stats().clone()
        };
        let fine = stroke(true);
        assert_eq!((fine.events, fine.hardware), (40, 40));
        assert_eq!(fine.pressure_steps(), Some(PressureSteps::Fine));
        let coarse = stroke(false);
        assert_eq!((coarse.events, coarse.hardware), (40, 40));
        assert_eq!((coarse.graded, coarse.fine), (40, 0));
        assert_eq!(coarse.pressure_steps(), Some(PressureSteps::Coarse));
        // macOS cuts the 8 bits off the 16: the fine reading is the coarse one or up to a
        // 256th above it.
        for ((f, _), (c, _)) in fine.samples.iter().zip(&coarse.samples) {
            assert!(*c - *f < 1e-6 && *f - *c < 1.0 / 255.0, "{f} {c}");
        }
    }

    #[test]
    fn device_types_map_to_pen_ends() {
        assert_eq!(pen_end(device_type::PEN), PenEnd::Tip);
        assert_eq!(pen_end(device_type::ERASER), PenEnd::Eraser);
        assert_eq!(pen_end(device_type::CURSOR), PenEnd::Puck);
        assert_eq!(pen_end(device_type::UNKNOWN), PenEnd::Unknown);
        assert_eq!(pen_end(42), PenEnd::Unknown);
    }

    #[test]
    fn samples_match_gpui_positions_while_the_pen_is_near() {
        let now = Instant::now();
        let mut s = TabletState::default();
        assert!(!s.has_tablet());
        assert!(s.label().contains("no pen near"));
        s.apply(proximity(true, device_type::PEN), now);
        assert!(s.has_tablet());
        assert_eq!(s.end(), Some(PenEnd::Tip));
        assert!(!s.eraser_end());
        s.apply(point((100.0, 550.0), 0.6, (0.2, 0.4)), now);
        // GPUI reports (100, 600 - 550) logical pixels at a scale of 2.
        let pen = s.sample((100.0, 50.0), 2.0, now).unwrap();
        assert_eq!(pen.pressure, 0.6);
        assert_eq!(pen.tilt, Some((0.2, -0.4)));
        assert_eq!(s.sample((300.0, 50.0), 2.0, now), None);
        // A sample is used once, and an old one not at all.
        assert_eq!(s.sample((100.0, 50.0), 2.0, now), None);
        s.apply(point((100.0, 550.0), 0.6, (0.2, 0.4)), now);
        assert_eq!(
            s.sample((100.0, 50.0), 2.0, now + Duration::from_secs(1)),
            None
        );
        assert!(
            s.label()
                .contains("pen tip, pressure 0.60, tilt 0.20 -0.40")
        );
        // The pen leaves: nothing matches any more.
        s.apply(proximity(false, device_type::PEN), now);
        assert!(!s.has_tablet());
        assert_eq!(s.sample((100.0, 50.0), 2.0, now), None);
    }

    #[test]
    fn tilt_is_kept_only_once_the_device_reported_some() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((10.0, 590.0), 0.5, (0.0, 0.0)), now);
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().tilt, None);
        assert!(s.label().ends_with("no tilt"));
        s.apply(point((11.0, 590.0), 0.5, (0.1, 0.0)), now);
        s.apply(point((12.0, 590.0), 0.5, (0.0, 0.0)), now);
        // One pointer event per tablet event, in order.
        assert_eq!(
            s.sample((11.0, 10.0), 2.0, now).unwrap().tilt,
            Some((0.1, 0.0))
        );
        assert_eq!(
            s.sample((12.0, 10.0), 2.0, now).unwrap().tilt,
            Some((0.0, 0.0))
        );
        // A new proximity starts over.
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((10.0, 590.0), 0.5, (0.0, 0.0)), now);
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().tilt, None);
    }

    #[test]
    fn the_eraser_end_is_reported_while_near() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::ERASER), now);
        assert!(s.eraser_end());
        assert!(s.label().contains("eraser end"));
        // Another device leaving does not end this one's proximity.
        s.apply(
            TabletEvent::Proximity(ProximityEvent {
                entering: false,
                device_type: device_type::PEN,
                device_id: 8,
            }),
            now,
        );
        assert!(s.eraser_end());
        s.apply(proximity(false, device_type::ERASER), now);
        assert!(!s.eraser_end());
        assert!(!s.has_tablet());
    }

    #[test]
    fn samples_carry_the_event_timestamps_intervals() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        let at = |t: f64, x: f64| {
            TabletEvent::Point(PointEvent {
                location: (x, 500.0),
                content_height: 600.0,
                backing_scale: 2.0,
                pressure: 0.5,
                tablet_pressure: None,
                tilt: (0.0, 0.0),
                device_id: 7,
                timestamp: t,
            })
        };
        // An event read as it happened sets the clock; then three events 5 ms apart on
        // AppKit's clock, all read at once (a burst).
        s.apply(at(999.98, 9.0), now);
        assert!(s.sample((9.0, 100.0), 2.0, now).is_some());
        let read = now + Duration::from_millis(32);
        for (t, x) in [(1000.0, 10.0), (1000.005, 11.0), (1000.01, 12.0)] {
            s.apply(at(t, x), read);
        }
        let mut times = Vec::new();
        for x in [10.0, 11.0, 12.0] {
            assert!(s.sample((x, 100.0), 2.0, read).is_some());
            times.push(s.event_time().unwrap());
        }
        for w in times.windows(2) {
            let d = w[1].duration_since(w[0]).as_secs_f64();
            assert!((d - 0.005).abs() < 1e-6, "{d}");
        }
        assert!(times.iter().all(|t| *t <= read));
    }

    #[test]
    fn a_sample_without_proximity_means_a_pen_and_a_mouse_means_none() {
        let now = Instant::now();
        let mut s = TabletState::default();
        // The pen was near before the editor opened: its first sample counts.
        s.apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        assert!(s.has_tablet());
        assert_eq!(s.end(), Some(PenEnd::Unknown));
        assert_eq!(s.sample((10.0, 10.0), 2.0, now).unwrap().pressure, 0.3);
        // A mouse moves the pointer a second later: no pen.
        s.apply(TabletEvent::Mouse, now + Duration::from_secs(1));
        assert!(!s.has_tablet());
        assert_eq!(s.sample((10.0, 10.0), 2.0, now), None);
        // The eraser was named by a proximity event, then a mouse event cleared it; the
        // eraser's next sample brings it back as the eraser.
        s.apply(proximity(true, device_type::ERASER), now);
        s.apply(TabletEvent::Mouse, now);
        assert!(!s.eraser_end());
        s.apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        assert!(s.eraser_end());
    }

    #[test]
    fn a_mouse_event_mid_stroke_keeps_the_pen() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        s.begin_stroke();
        s.apply(point((10.0, 590.0), 0.4, (0.0, 0.0)), now);
        // A plain mouse event 100 ms after the sample: counted, the pen and its samples stay.
        s.apply(TabletEvent::Mouse, now + Duration::from_millis(100));
        assert!(s.has_tablet());
        assert_eq!(s.diag().mouse_events_during_pen, 1);
        let later = now + Duration::from_millis(110);
        assert_eq!(s.sample((10.0, 10.0), 2.0, later).unwrap().pressure, 0.4);
        // During the stroke even long after the last sample (a pen resting still).
        s.apply(TabletEvent::Mouse, now + Duration::from_secs(2));
        assert!(s.has_tablet());
        assert_eq!(s.diag().mouse_events_during_pen, 2);
        assert_eq!(s.live().unwrap().pressure, 0.4);
        assert_eq!(
            s.diag().event_tally,
            [("mouse", 2), ("point", 1), ("proximity", 1)]
        );
        // The pen coming near again starts the count over.
        s.apply(proximity(true, device_type::PEN), now);
        assert_eq!(s.diag().mouse_events_during_pen, 0);
        // A proximity leave still ends it.
        s.apply(proximity(false, device_type::PEN), now);
        assert!(!s.has_tablet());
        assert_eq!(s.live(), None);
    }

    #[test]
    fn a_mouse_event_long_after_the_pen_means_no_pen() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((10.0, 590.0), 0.4, (0.0, 0.0)), now);
        s.apply(TabletEvent::Mouse, now + Duration::from_secs(1));
        assert!(!s.has_tablet());
        assert_eq!(s.diag().mouse_events_during_pen, 0);
        // Also after a stroke that ended.
        s.apply(proximity(true, device_type::PEN), now);
        s.begin_stroke();
        s.apply(point((10.0, 590.0), 0.4, (0.0, 0.0)), now);
        s.end_stroke();
        s.apply(TabletEvent::Mouse, now + Duration::from_millis(300));
        assert!(!s.has_tablet());
    }

    #[test]
    fn samples_for_other_windows_are_only_counted() {
        let now = Instant::now();
        let mut s = TabletState::default();
        s.apply(TabletEvent::OtherWindow, now);
        // Neither near nor seen, and nothing to match.
        assert!(!s.has_tablet());
        assert!(!s.tablet_seen());
        assert_eq!(s.diag().event_tally, [("other window", 1)]);
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(point((100.0, 550.0), 0.6, (0.0, 0.0)), now);
        s.apply(TabletEvent::OtherWindow, now);
        s.apply(TabletEvent::OtherWindow, now);
        // The pen stays near, its sample is still there and the live reading is unchanged.
        assert!(s.has_tablet());
        assert_eq!(s.live().unwrap().pressure, 0.6);
        assert_eq!(s.sample((100.0, 50.0), 2.0, now).unwrap().pressure, 0.6);
        assert_eq!(s.sample((100.0, 50.0), 2.0, now), None);
        assert_eq!(
            s.diag().event_tally,
            [("other window", 3), ("point", 1), ("proximity", 1)]
        );
        assert_eq!(s.diag().mouse_events_during_pen, 0);
    }

    #[test]
    fn a_tablet_once_seen_stays_seen() {
        let now = Instant::now();
        // Through a sample.
        let mut s = TabletState::default();
        assert!(!s.tablet_seen());
        s.apply(TabletEvent::Mouse, now);
        assert!(!s.tablet_seen());
        s.apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        assert!(s.tablet_seen());
        // A mouse taking over (the pen leaves) keeps it.
        s.apply(TabletEvent::Mouse, now + Duration::from_secs(1));
        assert!(!s.has_tablet());
        assert!(s.tablet_seen());
        // Through a proximity event, entering or leaving.
        let mut s = TabletState::default();
        s.apply(proximity(false, device_type::PEN), now);
        assert!(s.tablet_seen());
        let mut s = TabletState::default();
        s.apply(proximity(true, device_type::PEN), now);
        s.apply(proximity(false, device_type::PEN), now);
        assert!(!s.has_tablet());
        assert!(s.tablet_seen());
    }

    /// `TabletState` as a pressure source, shared as `macos::AppKitPressure` shares it with
    /// its monitor.
    struct State(std::rc::Rc<std::cell::RefCell<TabletState>>);
    impl super::super::PressureSource for State {
        fn label(&self) -> String {
            self.0.borrow().label()
        }
        fn is_hardware(&self) -> bool {
            true
        }
        fn has_tablet(&self) -> bool {
            self.0.borrow().has_tablet()
        }
        fn begin_stroke(&mut self, _: (f32, f32), _: Instant) {
            self.0.borrow_mut().begin_stroke();
        }
        fn end_stroke(&mut self) {
            self.0.borrow_mut().end_stroke();
        }
        fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
            self.0.borrow_mut().sample(pos, scale, now)
        }
        fn diag(&self) -> SourceDiag {
            self.0.borrow().diag()
        }
    }

    #[test]
    fn after_a_pen_stroke_mouse_drawing_is_simulated() {
        use super::super::PenInput;
        let now = Instant::now();
        let state = std::rc::Rc::new(std::cell::RefCell::new(TabletState::default()));
        let mut input = PenInput::with_hardware(Box::new(State(state.clone())));
        state
            .borrow_mut()
            .apply(proximity(true, device_type::PEN), now);
        state
            .borrow_mut()
            .apply(point((10.0, 590.0), 0.3, (0.0, 0.0)), now);
        input.begin_stroke((10.0, 10.0), now);
        assert_eq!(input.sample((10.0, 10.0), 2.0, now).pressure, 0.3);
        input.end_stroke();
        assert!(input.has_hardware());
        // The pen is put down (its proximity leave went elsewhere) and the mouse takes over:
        // its first plain event, a second later, means no pen, and its stroke is simulated.
        let later = now + Duration::from_secs(1);
        state.borrow_mut().apply(TabletEvent::Mouse, later);
        assert!(!input.has_hardware());
        input.begin_stroke((50.0, 50.0), later);
        input.sample((50.0, 50.0), 2.0, later);
        input.sample((60.0, 50.0), 2.0, later + Duration::from_millis(8));
        let stats = input.stroke_stats();
        assert_eq!((stats.hardware, stats.simulated), (0, 2));
        assert!(input.status().contains("no pen near"));
    }

    #[test]
    fn a_pens_stroke_measures_the_hand_and_a_mouses_does_not() {
        use super::super::PenInput;
        let now = Instant::now();
        let state = std::rc::Rc::new(std::cell::RefCell::new(TabletState::default()));
        let mut input = PenInput::with_hardware(Box::new(State(state.clone())));
        state
            .borrow_mut()
            .apply(proximity(true, device_type::PEN), now);
        // 40 samples pressing from 0.2 to 0.8, read from the tablet point's own 16 bits.
        input.begin_stroke((100.0, 50.0), now);
        for i in 0..40u16 {
            let x = 100.0 + f64::from(i);
            state
                .borrow_mut()
                .apply(fine_point(x, 13_107 + i * 1009), now);
            input.sample((x as f32, 50.0), 2.0, now);
        }
        input.end_stroke();
        assert_eq!(input.stroke_stats().hardware, 40);
        // The stroke's body is how the hand pressed: the 28 samples strictly between 15 % and
        // 85 % of the way through it (the 7th to the 34th), at the three decimals a hand's
        // pressures are counted in.
        assert_eq!(input.hand().len(), 28);
        assert_eq!(input.hand().quantile(0.0), Some(0.292));
        assert_eq!(input.hand().quantile(1.0), Some(0.708));
        // The pen is put down and a mouse draws as much: pressures simulated from its speed
        // are not a hand's.
        let later = now + Duration::from_secs(1);
        state.borrow_mut().apply(TabletEvent::Mouse, later);
        input.begin_stroke((50.0, 50.0), later);
        for i in 0..40u16 {
            let at = later + Duration::from_millis(8 * u64::from(i));
            input.sample((50.0 + f32::from(i), 50.0), 2.0, at);
        }
        input.end_stroke();
        assert_eq!(input.stroke_stats().simulated, 40);
        assert_eq!(input.hand().len(), 28);
    }

    #[test]
    fn a_stroke_the_editor_did_not_draw_does_not_keep_the_pen() {
        use super::super::{PenInput, PenSample};
        use crate::editor::{Editor, Tool};
        use crate::model::{BrushKind, Notebook};
        let now = Instant::now();
        let state = std::rc::Rc::new(std::cell::RefCell::new(TabletState::default()));
        let mut input = PenInput::with_hardware(Box::new(State(state.clone())));
        let mut editor = Editor::new(Notebook::new(64, 64), (100.0, 100.0));
        editor.set_tool(Tool::Brush(BrushKind::Pencil));
        state
            .borrow_mut()
            .apply(proximity(true, device_type::PEN), now);
        // The editor drops the stroke (Escape): the next pointer event outside a stroke ends
        // the pen's too, so a mouse a second later means no pen again.
        input.begin_stroke((10.0, 10.0), now);
        let pen = PenSample {
            pressure: 0.5,
            tilt: None,
        };
        editor.begin_stroke((10.0, 10.0), pen, now).unwrap();
        editor.cancel_stroke();
        input.sync_eraser_end(&mut editor);
        state
            .borrow_mut()
            .apply(TabletEvent::Mouse, now + Duration::from_secs(1));
        assert!(!input.has_hardware());
        // While the editor draws, the pen's stroke stays.
        state
            .borrow_mut()
            .apply(proximity(true, device_type::PEN), now);
        input.begin_stroke((10.0, 10.0), now);
        editor.begin_stroke((10.0, 10.0), pen, now).unwrap();
        input.sync_eraser_end(&mut editor);
        state
            .borrow_mut()
            .apply(TabletEvent::Mouse, now + Duration::from_secs(1));
        assert!(input.has_hardware());
    }
}
