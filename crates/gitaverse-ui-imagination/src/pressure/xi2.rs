//! Decoding `XInput2` valuators into pen samples, without an X connection (so it is unit-tested
//! on every platform with synthetic data).
//!
//! A tablet's XI2 device lists its axes as *valuator classes*: a number, a label atom and a
//! min/max range. Tablet drivers (libinput, xf86-input-wacom) label the axes we want
//! `"Abs Pressure"`, `"Abs Tilt X"` and `"Abs Tilt Y"`. A device event carries only the
//! valuators that changed: a bit mask over valuator numbers, and one value per set bit in
//! increasing order (XI2 protocol, `valuator_mask` / `axisvalues`). Values are `FP3232`
//! fixed-point; event coordinates are `FP1616`.

use super::PenSample;

/// The label of the pressure axis.
pub const LABEL_PRESSURE: &str = "Abs Pressure";
/// The label of the horizontal tilt axis.
pub const LABEL_TILT_X: &str = "Abs Tilt X";
/// The label of the vertical tilt axis.
pub const LABEL_TILT_Y: &str = "Abs Tilt Y";

/// An `FP3232` value (`integral` + `frac` / 2³²).
pub fn fp3232(integral: i32, frac: u32) -> f64 {
    f64::from(integral) + f64::from(frac) / 4_294_967_296.0
}

/// An `FP1616` value.
pub fn fp1616(v: i32) -> f64 {
    f64::from(v) / 65_536.0
}

/// An event's `FP1616` window coordinate in physical pixels as GPUI's X11 backend computes it
/// (gpui-pre-linux 0.3.9 divides by `u16::MAX`, not 2¹⁶, before dividing by the scale), so a
/// side-channel sample sits at exactly the position GPUI reports for the same event.
#[expect(
    clippy::cast_precision_loss,
    reason = "the same f32 conversion as GPUI's"
)]
pub fn window_px(v: i32) -> f32 {
    v as f32 / f32::from(u16::MAX)
}

/// The atoms of the three axis labels on one X server (`0` when the server has no such atom).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AxisAtoms {
    /// `Abs Pressure`.
    pub pressure: u32,
    /// `Abs Tilt X`.
    pub tilt_x: u32,
    /// `Abs Tilt Y`.
    pub tilt_y: u32,
}

/// A valuator class of a device, as `XIQueryDevice` reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ValuatorInfo {
    /// The valuator number (its bit in event masks).
    pub number: u16,
    /// The label atom.
    pub label: u32,
    /// The smallest value.
    pub min: f64,
    /// The largest value.
    pub max: f64,
}

/// One axis: where its value is in events, and its range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    /// The valuator number.
    pub number: u16,
    /// The smallest value.
    pub min: f64,
    /// The largest value.
    pub max: f64,
}

impl Axis {
    fn span(&self) -> Option<f64> {
        let span = self.max - self.min;
        (span.is_finite() && span > 0.0).then_some(span)
    }

    /// `value` mapped from min..max to 0..=1.
    #[expect(clippy::cast_possible_truncation, reason = "clamped to 0..=1 first")]
    pub fn unit(&self, value: f64) -> f32 {
        self.span().map_or(0.0, |span| {
            ((value - self.min) / span).clamp(0.0, 1.0) as f32
        })
    }

    /// `value` mapped from min..max to -1..=1.
    #[expect(clippy::cast_possible_truncation, reason = "clamped to -1..=1 first")]
    pub fn signed(&self, value: f64) -> f32 {
        self.span().map_or(0.0, |span| {
            ((value - self.min) / span * 2.0 - 1.0).clamp(-1.0, 1.0) as f32
        })
    }
}

/// The pen axes of a tablet device.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceAxes {
    /// Pressure.
    pub pressure: Axis,
    /// Horizontal tilt, when reported.
    pub tilt_x: Option<Axis>,
    /// Vertical tilt, when reported.
    pub tilt_y: Option<Axis>,
}

/// The pen axes among a device's valuators; `None` when it has no pressure axis (not a tablet
/// pen: a mouse, a touchpad, a keyboard).
pub fn device_axes(valuators: &[ValuatorInfo], atoms: &AxisAtoms) -> Option<DeviceAxes> {
    let find = |atom: u32| {
        (atom != 0)
            .then(|| valuators.iter().find(|v| v.label == atom))
            .flatten()
            .map(|v| Axis {
                number: v.number,
                min: v.min,
                max: v.max,
            })
    };
    let pressure = find(atoms.pressure).filter(|a| a.span().is_some())?;
    Some(DeviceAxes {
        pressure,
        tilt_x: find(atoms.tilt_x),
        tilt_y: find(atoms.tilt_y),
    })
}

/// The `(valuator number, value)` pairs of an event: the k-th set bit of `mask` (32 valuators
/// per word, least significant bit first) goes with `values[k]`.
pub fn valuator_values<'a>(
    mask: &'a [u32],
    values: &'a [f64],
) -> impl Iterator<Item = (u16, f64)> + 'a {
    mask.iter()
        .enumerate()
        .flat_map(|(word, bits)| {
            (0..32u16)
                .filter(move |bit| bits & (1 << bit) != 0)
                .map(move |bit| {
                    u16::try_from(word)
                        .unwrap_or(u16::MAX)
                        .saturating_mul(32)
                        .saturating_add(bit)
                })
        })
        .zip(values.iter().copied())
}

/// The last raw value of each pen axis of a device (events omit unchanged valuators).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RawState {
    /// Pressure.
    pub pressure: Option<f64>,
    /// Horizontal tilt.
    pub tilt_x: Option<f64>,
    /// Vertical tilt.
    pub tilt_y: Option<f64>,
}

/// Folds an event's valuators into `state` and returns the pen sample, normalized: pressure
/// 0..=1, tilt -1..=1 (only when both tilt axes are known). `None` until the pressure has been
/// seen once.
pub fn decode(
    axes: &DeviceAxes,
    state: &mut RawState,
    mask: &[u32],
    values: &[f64],
) -> Option<PenSample> {
    for (number, value) in valuator_values(mask, values) {
        if number == axes.pressure.number {
            state.pressure = Some(value);
        } else if axes.tilt_x.is_some_and(|a| a.number == number) {
            state.tilt_x = Some(value);
        } else if axes.tilt_y.is_some_and(|a| a.number == number) {
            state.tilt_y = Some(value);
        }
    }
    let pressure = axes.pressure.unit(state.pressure?);
    let tilt = match (axes.tilt_x, axes.tilt_y, state.tilt_x, state.tilt_y) {
        (Some(ax), Some(ay), Some(x), Some(y)) => Some((ax.signed(x), ay.signed(y))),
        _ => None,
    };
    Some(PenSample { pressure, tilt })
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

    const ATOMS: AxisAtoms = AxisAtoms {
        pressure: 300,
        tilt_x: 301,
        tilt_y: 302,
    };

    /// The valuators of a Wacom pen as xf86-input-wacom reports them: x, y, pressure 0..65535,
    /// tilt -64..63, wheel.
    fn wacom() -> Vec<ValuatorInfo> {
        vec![
            ValuatorInfo {
                number: 0,
                label: 100,
                min: 0.0,
                max: 44_704.0,
            },
            ValuatorInfo {
                number: 1,
                label: 101,
                min: 0.0,
                max: 27_940.0,
            },
            ValuatorInfo {
                number: 2,
                label: 300,
                min: 0.0,
                max: 65_535.0,
            },
            ValuatorInfo {
                number: 3,
                label: 301,
                min: -64.0,
                max: 63.0,
            },
            ValuatorInfo {
                number: 4,
                label: 302,
                min: -64.0,
                max: 63.0,
            },
            ValuatorInfo {
                number: 5,
                label: 303,
                min: -900.0,
                max: 899.0,
            },
        ]
    }

    #[test]
    fn fixed_point_values_decode() {
        assert_eq!(fp3232(3, 0x8000_0000), 3.5);
        assert_eq!(fp3232(-2, 0x4000_0000), -1.75);
        assert_eq!(fp1616(0x0001_8000), 1.5);
        assert_eq!(fp1616(-0x0000_8000), -0.5);
        // GPUI's conversion: the logical position times the scale is the physical one.
        let raw = (1234 << 16) + 0x4000;
        let scale = 2.0f32;
        let gpui = raw as f32 / f32::from(u16::MAX) / scale;
        assert!((gpui * scale - window_px(raw)).abs() < 1e-3);
        assert!((window_px(raw) - fp1616(raw) as f32).abs() < 0.03);
    }

    #[test]
    fn pen_axes_are_found_by_label() {
        let axes = device_axes(&wacom(), &ATOMS).unwrap();
        assert_eq!(
            axes.pressure,
            Axis {
                number: 2,
                min: 0.0,
                max: 65_535.0
            }
        );
        assert_eq!(axes.tilt_x.unwrap().number, 3);
        assert_eq!(axes.tilt_y.unwrap().number, 4);
        // A mouse: x and y only.
        assert_eq!(device_axes(&wacom()[..2], &ATOMS), None);
        // A server without the atoms (no tablet driver ever loaded).
        assert_eq!(device_axes(&wacom(), &AxisAtoms::default()), None);
        // A pressure axis without a range cannot be normalized.
        let mut flat = wacom();
        flat[2].max = 0.0;
        assert_eq!(device_axes(&flat, &ATOMS), None);
    }

    #[test]
    fn mask_bits_pair_with_values_in_order() {
        // Valuators 0, 2 and 33 set.
        let mask = [0b101, 0b10];
        let values = [10.0, 20.0, 30.0];
        let pairs: Vec<_> = valuator_values(&mask, &values).collect();
        assert_eq!(pairs, [(0, 10.0), (2, 20.0), (33, 30.0)]);
    }

    #[test]
    fn events_normalize_and_remember_unchanged_axes() {
        let axes = device_axes(&wacom(), &ATOMS).unwrap();
        let mut state = RawState::default();
        // Only x and y: no pressure seen yet.
        assert_eq!(decode(&axes, &mut state, &[0b11], &[100.0, 200.0]), None);
        // x, y, pressure, tilt x, tilt y.
        let s = decode(
            &axes,
            &mut state,
            &[0b11111],
            &[100.0, 200.0, 32_767.5, -64.0, 63.0],
        )
        .unwrap();
        assert!((s.pressure - 0.5).abs() < 1e-6);
        assert_eq!(s.tilt, Some((-1.0, 1.0)));
        // Only x moved: pressure and tilt are kept.
        let s = decode(&axes, &mut state, &[0b1], &[101.0]).unwrap();
        assert!((s.pressure - 0.5).abs() < 1e-6);
        assert_eq!(s.tilt, Some((-1.0, 1.0)));
        // Pressure only, out of range values clamp.
        let s = decode(&axes, &mut state, &[0b100], &[70_000.0]).unwrap();
        assert_eq!(s.pressure, 1.0);
        let s = decode(&axes, &mut state, &[0b100], &[0.0]).unwrap();
        assert_eq!(s.pressure, 0.0);
    }

    #[test]
    fn pens_without_tilt_report_none() {
        let mut v = wacom();
        v.truncate(3);
        let axes = device_axes(&v, &ATOMS).unwrap();
        let mut state = RawState::default();
        let s = decode(&axes, &mut state, &[0b100], &[16_384.0]).unwrap();
        assert!((s.pressure - 0.25).abs() < 1e-4);
        assert_eq!(s.tilt, None);
    }

    #[test]
    fn short_value_lists_do_not_panic() {
        let axes = device_axes(&wacom(), &ATOMS).unwrap();
        let mut state = RawState::default();
        // Mask claims five valuators, only two values arrived (a malformed event).
        assert_eq!(decode(&axes, &mut state, &[0b11111], &[1.0, 2.0]), None);
    }
}
