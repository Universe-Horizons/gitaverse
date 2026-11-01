//! Colour: HSV (the colour wheel's model) and the recent-colours strip.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "channels are clamped to 0..=255 before the cast; wheel sides are small"
)]

use crate::model::Rgb8;

/// A colour as hue (degrees, 0..360), saturation and value (0..=1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    /// Hue in degrees.
    pub h: f32,
    /// Saturation.
    pub s: f32,
    /// Value.
    pub v: f32,
}

impl Hsv {
    /// A colour from its components (hue wrapped, the rest clamped).
    pub fn new(h: f32, s: f32, v: f32) -> Self {
        Self {
            h: h.rem_euclid(360.0),
            s: s.clamp(0.0, 1.0),
            v: v.clamp(0.0, 1.0),
        }
    }

    /// The sRGB colour.
    pub fn to_rgb(self) -> Rgb8 {
        let c = self.v * self.s;
        let hp = self.h.rem_euclid(360.0) / 60.0;
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = self.v - c;
        let to8 = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgb8::new(to8(r), to8(g), to8(b))
    }

    /// The HSV form of an sRGB colour (hue 0 for greys).
    pub fn from_rgb(c: Rgb8) -> Self {
        let r = f32::from(c.r) / 255.0;
        let g = f32::from(c.g) / 255.0;
        let b = f32::from(c.b) / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d <= f32::EPSILON {
            0.0
        } else if (max - r).abs() <= f32::EPSILON {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if (max - g).abs() <= f32::EPSILON {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        let s = if max <= f32::EPSILON { 0.0 } else { d / max };
        Self::new(h, s, max)
    }
}

/// How many recent colours are kept.
pub const RECENT_MAX: usize = 12;

/// The most recently used colours, newest first, without duplicates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecentColors {
    colors: Vec<Rgb8>,
}

impl RecentColors {
    /// Records `c` as used (moved to the front).
    pub fn push(&mut self, c: Rgb8) {
        self.colors.retain(|x| *x != c);
        self.colors.insert(0, c);
        self.colors.truncate(RECENT_MAX);
    }

    /// The colours, newest first.
    pub fn as_slice(&self) -> &[Rgb8] {
        &self.colors
    }
}

/// Where a point of the colour wheel widget falls, given the widget's side length: the hue ring
/// (outer 18 %) or the saturation/value square inscribed in the ring's hole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WheelHit {
    /// On the ring: the hue in degrees.
    Hue(f32),
    /// In the square: saturation and value.
    SatVal(f32, f32),
}

/// The ring's thickness as a fraction of the radius.
pub const RING: f32 = 0.18;

/// The square inscribed in the ring's hole: its half side, as a fraction of the side length.
pub fn square_half(side: f32) -> f32 {
    let inner = side * 0.5 * (1.0 - RING);
    inner / std::f32::consts::SQRT_2 * 0.94
}

/// What the point `(x, y)` (relative to the widget's top-left) hits in a wheel of `side`.
/// `drag_hue` keeps a drag that started on the ring on the ring.
pub fn wheel_hit(side: f32, x: f32, y: f32, drag_hue: Option<bool>) -> Option<WheelHit> {
    let c = side * 0.5;
    let (dx, dy) = (x - c, y - c);
    let d = (dx * dx + dy * dy).sqrt();
    let hue = || (dy.atan2(dx).to_degrees() + 90.0).rem_euclid(360.0);
    let half = square_half(side);
    let sat_val = || {
        WheelHit::SatVal(
            ((dx + half) / (2.0 * half)).clamp(0.0, 1.0),
            (1.0 - (dy + half) / (2.0 * half)).clamp(0.0, 1.0),
        )
    };
    match drag_hue {
        Some(true) => Some(WheelHit::Hue(hue())),
        Some(false) => Some(sat_val()),
        None if d <= c && d >= c * (1.0 - RING) => Some(WheelHit::Hue(hue())),
        None if dx.abs() <= half && dy.abs() <= half => Some(sat_val()),
        None => None,
    }
}

/// The RGBA pixels (straight alpha, row-major) of a wheel of `side` pixels for hue `hue`.
pub fn wheel_pixels(side: u32, hue: f32) -> Vec<u8> {
    let s = side as usize;
    let mut out = vec![0u8; s * s * 4];
    let sidef = side as f32;
    let c = sidef * 0.5;
    let half = square_half(sidef);
    for y in 0..s {
        for x in 0..s {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - c, py - c);
            let d = (dx * dx + dy * dy).sqrt();
            let i = (y * s + x) * 4;
            let outer = (c - d + 0.5).clamp(0.0, 1.0);
            let inner = (d - c * (1.0 - RING) + 0.5).clamp(0.0, 1.0);
            let ring = outer.min(inner);
            if ring > 0.0 {
                let h = (dy.atan2(dx).to_degrees() + 90.0).rem_euclid(360.0);
                let rgb = Hsv::new(h, 1.0, 1.0).to_rgb();
                out[i..i + 4].copy_from_slice(&[rgb.r, rgb.g, rgb.b, (ring * 255.0) as u8]);
            } else if dx.abs() <= half && dy.abs() <= half {
                let sat = (dx + half) / (2.0 * half);
                let val = 1.0 - (dy + half) / (2.0 * half);
                let rgb = Hsv::new(hue, sat, val).to_rgb();
                out[i..i + 4].copy_from_slice(&[rgb.r, rgb.g, rgb.b, 255]);
            }
        }
    }
    out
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
    fn hsv_round_trips_primary_and_mixed_colours() {
        for c in [
            Rgb8::new(255, 0, 0),
            Rgb8::new(0, 255, 0),
            Rgb8::new(0, 0, 255),
            Rgb8::new(255, 255, 255),
            Rgb8::new(0, 0, 0),
            Rgb8::new(128, 128, 128),
            Rgb8::new(18, 52, 86),
            Rgb8::new(250, 128, 114),
        ] {
            assert_eq!(Hsv::from_rgb(c).to_rgb(), c, "{c}");
        }
        assert_eq!(Hsv::new(120.0, 1.0, 1.0).to_rgb(), Rgb8::new(0, 255, 0));
        assert_eq!(Hsv::new(-120.0, 1.0, 1.0).h, 240.0);
    }

    #[test]
    fn recent_colours_dedupe_and_cap() {
        let mut r = RecentColors::default();
        for i in 0..20u8 {
            r.push(Rgb8::new(i, 0, 0));
        }
        assert_eq!(r.as_slice().len(), RECENT_MAX);
        assert_eq!(r.as_slice()[0], Rgb8::new(19, 0, 0));
        r.push(Rgb8::new(15, 0, 0));
        assert_eq!(r.as_slice()[0], Rgb8::new(15, 0, 0));
        assert_eq!(r.as_slice().len(), RECENT_MAX);
        assert_eq!(r.as_slice().iter().filter(|c| c.r == 15).count(), 1);
    }

    #[test]
    fn wheel_hits_ring_and_square() {
        let side = 200.0;
        // Top of the ring is hue 0 (red), right is 90.
        assert!(
            matches!(wheel_hit(side, 100.0, 3.0, None), Some(WheelHit::Hue(h)) if h.abs() < 1.0 || (h - 360.0).abs() < 1.0)
        );
        assert!(
            matches!(wheel_hit(side, 197.0, 100.0, None), Some(WheelHit::Hue(h)) if (h - 90.0).abs() < 1.0)
        );
        // Centre of the square: half saturation, half value.
        assert!(
            matches!(wheel_hit(side, 100.0, 100.0, None), Some(WheelHit::SatVal(s, v)) if (s - 0.5).abs() < 0.01 && (v - 0.5).abs() < 0.01)
        );
        // Between the square and the ring: nothing, unless a drag holds the target.
        assert_eq!(wheel_hit(side, 100.0, 22.0, None), None);
        assert!(
            matches!(wheel_hit(side, 100.0, 22.0, Some(false)), Some(WheelHit::SatVal(_, v)) if v == 1.0)
        );
        assert_eq!(wheel_pixels(16, 0.0).len(), 16 * 16 * 4);
    }
}
