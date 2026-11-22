//! The `XInput2` side channel: tablet pressure and tilt on X11.
//!
//! GPUI's X11 backend already selects XI2 pointer events on its window, but drops the
//! valuators. This source opens a second, independent connection to the same display (pure
//! Rust, `x11rb::rust_connection`), selects only `XI_Motion` (plus hierarchy and device
//! changes) on GPUI's window for all devices — motion selection is not exclusive between
//! clients, unlike button presses, so GPUI's own selection is untouched — and keeps the recent
//! samples of tablet devices (devices with an `Abs Pressure` valuator). It never blocks: events
//! are drained with `poll_for_event` when GPUI delivers a pointer event, and a sample is
//! matched by position (XI2 event coordinates are physical pixels relative to the window,
//! GPUI's are logical) and age.
//!
//! Selecting for all devices delivers each tablet event twice, from the tablet (slave) device
//! and from the master pointer it drives; only one copy is kept ([`EventKey`]). Positions are
//! converted exactly as GPUI converts them ([`xi2::window_px`]), so the copy GPUI turned into a
//! pointer event is found at its exact position, and each sample carries the event's server
//! time.
//!
//! Any failure (no `DISPLAY`, no `XInputExtension` or XI < 2.0, a lost connection) makes the
//! source return no samples, and the editor falls back to simulated pressure.

use std::collections::HashMap;
use std::time::Instant;

use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceClassData};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::xi2::{self, AxisAtoms, DeviceAxes, RawState, ValuatorInfo};
use super::{EventClock, PenSample, PressureSource, SampleQueue, TabletSample};

struct Tablet {
    name: String,
    axes: DeviceAxes,
    state: RawState,
}

/// What identifies one hardware event among its copies: the tablet it came from, its server
/// time and its window position (`FP1616`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventKey {
    /// The tablet (slave) device.
    pub source: u16,
    /// The server time, milliseconds.
    pub time: u32,
    /// The window position.
    pub x: i32,
    /// The window position.
    pub y: i32,
}

/// Whether an event is another copy of the last one kept: the master pointer's copy of a
/// tablet event (or the tablet's copy of the master's) has the same source, time and position.
pub fn is_copy(last: Option<EventKey>, key: EventKey) -> bool {
    last == Some(key)
}

/// Pen pressure and tilt from `XInput2` valuators.
pub struct XInputPressure {
    conn: RustConnection,
    atoms: AxisAtoms,
    tablets: HashMap<u16, Tablet>,
    samples: SampleQueue,
    clock: EventClock,
    last: Option<EventKey>,
    broken: bool,
}

fn err(what: &str, e: impl std::fmt::Display) -> String {
    format!("{what}: {e}")
}

impl XInputPressure {
    /// Connects to the display and starts listening on the X window `window`.
    ///
    /// # Errors
    ///
    /// A message when there is no X display, no `XInput` 2 or the selection fails.
    pub fn connect(window: u32) -> Result<Self, String> {
        let (conn, _) = x11rb::connect(None).map_err(|e| err("no X display", e))?;
        conn.extension_information(xinput::X11_EXTENSION_NAME)
            .map_err(|e| err("XInputExtension", e))?
            .ok_or_else(|| "the X server has no XInputExtension".to_owned())?;
        let version = conn
            .xinput_xi_query_version(2, 2)
            .map_err(|e| err("XIQueryVersion", e))?
            .reply()
            .map_err(|e| err("XIQueryVersion", e))?;
        if version.major_version < 2 {
            return Err(format!(
                "XInput {}.{} (2.0 needed)",
                version.major_version, version.minor_version
            ));
        }
        let atom = |name: &str| -> u32 {
            conn.intern_atom(true, name.as_bytes())
                .ok()
                .and_then(|c| c.reply().ok())
                .map_or(0, |r| r.atom)
        };
        let atoms = AxisAtoms {
            pressure: atom(xi2::LABEL_PRESSURE),
            tilt_x: atom(xi2::LABEL_TILT_X),
            tilt_y: atom(xi2::LABEL_TILT_Y),
        };
        let mut source = Self {
            conn,
            atoms,
            tablets: HashMap::new(),
            samples: SampleQueue::default(),
            clock: EventClock::default(),
            last: None,
            broken: false,
        };
        source.query_devices()?;
        let mask = xinput::XIEventMask::MOTION
            | xinput::XIEventMask::HIERARCHY
            | xinput::XIEventMask::DEVICE_CHANGED;
        source
            .conn
            .xinput_xi_select_events(
                window,
                &[xinput::EventMask {
                    deviceid: u16::from(xinput::Device::ALL),
                    mask: vec![mask],
                }],
            )
            .map_err(|e| err("XISelectEvents", e))?
            .check()
            .map_err(|e| err("XISelectEvents", e))?;
        source.conn.flush().map_err(|e| err("flush", e))?;
        tracing::info!(
            tablets = source.tablets.len(),
            "ui.imagination.xinputConnected"
        );
        Ok(source)
    }

    /// Re-reads the devices and their pen axes.
    fn query_devices(&mut self) -> Result<(), String> {
        let reply = self
            .conn
            .xinput_xi_query_device(u16::from(xinput::Device::ALL))
            .map_err(|e| err("XIQueryDevice", e))?
            .reply()
            .map_err(|e| err("XIQueryDevice", e))?;
        let mut tablets = HashMap::new();
        for info in reply.infos {
            let valuators: Vec<ValuatorInfo> = info
                .classes
                .iter()
                .filter_map(|c| match &c.data {
                    DeviceClassData::Valuator(v) => Some(ValuatorInfo {
                        number: v.number,
                        label: v.label,
                        min: xi2::fp3232(v.min.integral, v.min.frac),
                        max: xi2::fp3232(v.max.integral, v.max.frac),
                    }),
                    _ => None,
                })
                .collect();
            if let Some(axes) = xi2::device_axes(&valuators, &self.atoms) {
                let name = String::from_utf8_lossy(&info.name).into_owned();
                let state = self
                    .tablets
                    .remove(&info.deviceid)
                    .map(|t| t.state)
                    .unwrap_or_default();
                tablets.insert(info.deviceid, Tablet { name, axes, state });
            }
        }
        self.tablets = tablets;
        Ok(())
    }

    /// Reads every pending event without blocking.
    fn drain(&mut self, now: Instant) {
        if self.broken {
            return;
        }
        let mut requery = false;
        loop {
            match self.conn.poll_for_event() {
                Ok(Some(Event::XinputMotion(e))) => {
                    // A slave tablet's own event, or the master's copy of it (sourceid).
                    let id = if self.tablets.contains_key(&e.deviceid) {
                        e.deviceid
                    } else {
                        e.sourceid
                    };
                    let Some(tablet) = self.tablets.get_mut(&id) else {
                        continue;
                    };
                    let key = EventKey {
                        source: id,
                        time: e.time,
                        x: e.event_x,
                        y: e.event_y,
                    };
                    if is_copy(self.last, key) {
                        continue;
                    }
                    self.last = Some(key);
                    let values: Vec<f64> = e
                        .axisvalues
                        .iter()
                        .map(|v| xi2::fp3232(v.integral, v.frac))
                        .collect();
                    if let Some(pen) =
                        xi2::decode(&tablet.axes, &mut tablet.state, &e.valuator_mask, &values)
                    {
                        let time = self.clock.at(f64::from(e.time) / 1000.0, now);
                        self.samples.push(TabletSample {
                            x: xi2::window_px(e.event_x),
                            y: xi2::window_px(e.event_y),
                            pen,
                            at: now,
                            time: Some(time),
                        });
                    }
                }
                Ok(Some(Event::XinputHierarchy(_) | Event::XinputDeviceChanged(_))) => {
                    requery = true;
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!(error = %e, "ui.imagination.xinputLost");
                    self.broken = true;
                    self.samples.clear();
                    return;
                }
            }
        }
        if requery && let Err(e) = self.query_devices() {
            tracing::warn!(error = %e, "ui.imagination.xinputQueryFailed");
        }
    }

    /// The number of tablet devices found.
    pub fn tablet_count(&self) -> usize {
        self.tablets.len()
    }
}

impl PressureSource for XInputPressure {
    fn label(&self) -> String {
        if self.broken {
            return "XInput2 (connection lost)".to_owned();
        }
        let mut names: Vec<&str> = self.tablets.values().map(|t| t.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        match names.first() {
            Some(first) => format!("XInput2: {first}"),
            None => "XInput2: no tablet found".to_owned(),
        }
    }

    fn is_hardware(&self) -> bool {
        true
    }

    fn has_tablet(&self) -> bool {
        !self.broken && !self.tablets.is_empty()
    }

    fn begin_stroke(&mut self, _pos: (f32, f32), now: Instant) {
        self.drain(now);
        self.samples.begin_stroke();
    }

    fn sample(&mut self, pos: (f32, f32), scale: f32, now: Instant) -> Option<PenSample> {
        self.drain(now);
        self.samples.take(pos, scale, now).map(|s| s.pen)
    }

    fn event_time(&self) -> Option<Instant> {
        self.samples.event_time()
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;

    #[test]
    fn without_a_display_connecting_fails_gracefully() {
        // An X display that does not exist: an error, never a panic.
        let display = std::env::var_os("DISPLAY");
        if display.is_none() {
            assert!(XInputPressure::connect(1).is_err());
        }
        assert!(x11rb::connect(Some(":4242")).is_err());
    }

    #[test]
    fn the_master_copy_of_a_tablet_event_is_dropped() {
        let key = EventKey {
            source: 12,
            time: 1000,
            x: 100 << 16,
            y: 50 << 16,
        };
        assert!(!is_copy(None, key));
        assert!(is_copy(Some(key), key));
        // The next event: a later time, or the same time elsewhere, or another tablet.
        assert!(!is_copy(Some(key), EventKey { time: 1005, ..key }));
        assert!(!is_copy(
            Some(key),
            EventKey {
                x: key.x + 1,
                ..key
            }
        ));
        assert!(!is_copy(Some(key), EventKey { source: 13, ..key }));
    }
}
