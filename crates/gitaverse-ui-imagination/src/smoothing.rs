//! Input smoothing: a one-euro filter on the raw pointer samples (removes jitter at low speed
//! and keeps fast strokes responsive) and Catmull-Rom interpolation between the stored samples
//! when a stroke is rasterized (smooth curves from sparse samples).

/// A low-pass filter whose cutoff rises with speed (Casiez, Roussel and Vogel, CHI 2012).
#[derive(Debug, Clone, Copy)]
pub struct OneEuro {
    /// Cutoff at rest, in Hz: lower is smoother and laggier.
    pub min_cutoff: f32,
    /// How fast the cutoff rises with speed.
    pub beta: f32,
    /// Cutoff of the speed estimate, in Hz.
    pub d_cutoff: f32,
    prev: Option<(f32, f32)>,
}

fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff);
    1.0 / (1.0 + tau / dt)
}

impl OneEuro {
    /// A filter with the given parameters.
    pub const fn new(min_cutoff: f32, beta: f32, d_cutoff: f32) -> Self {
        Self {
            min_cutoff,
            beta,
            d_cutoff,
            prev: None,
        }
    }

    /// Filters `x` sampled `dt` seconds after the previous sample.
    pub fn filter(&mut self, x: f32, dt: f32) -> f32 {
        let Some((prev_x, prev_dx)) = self.prev else {
            self.prev = Some((x, 0.0));
            return x;
        };
        let dt = dt.max(1e-4);
        let dx = (x - prev_x) / dt;
        let dx_hat = prev_dx + alpha(self.d_cutoff, dt) * (dx - prev_dx);
        let cutoff = self.min_cutoff + self.beta * dx_hat.abs();
        let x_hat = prev_x + alpha(cutoff, dt) * (x - prev_x);
        self.prev = Some((x_hat, dx_hat));
        x_hat
    }

    /// Moves the filtered value to `x` (keeping the speed estimate), so the next sample is
    /// filtered from there: a caller that bounds the output keeps the filter from building up
    /// lag beyond the bound.
    pub fn hold(&mut self, x: f32) {
        if let Some((_, dx)) = self.prev {
            self.prev = Some((x, dx));
        }
    }

    /// Forgets the history (a new stroke).
    pub fn reset(&mut self) {
        self.prev = None;
    }
}

/// A one-euro filter on 2-D positions, with defaults tuned for canvas pixels.
#[derive(Debug, Clone, Copy)]
pub struct PointFilter {
    x: OneEuro,
    y: OneEuro,
}

impl Default for PointFilter {
    fn default() -> Self {
        Self::new(1.5, 0.02)
    }
}

impl PointFilter {
    /// A filter with the cutoff at rest (Hz) and speed coefficient.
    pub const fn new(min_cutoff: f32, beta: f32) -> Self {
        Self {
            x: OneEuro::new(min_cutoff, beta, 1.0),
            y: OneEuro::new(min_cutoff, beta, 1.0),
        }
    }

    /// Filters a position sampled `dt` seconds after the previous one.
    pub fn filter(&mut self, p: (f32, f32), dt: f32) -> (f32, f32) {
        (self.x.filter(p.0, dt), self.y.filter(p.1, dt))
    }

    /// Moves the filtered position to `p` (see [`OneEuro::hold`]).
    pub fn hold(&mut self, p: (f32, f32)) {
        self.x.hold(p.0);
        self.y.hold(p.1);
    }

    /// Forgets the history.
    pub fn reset(&mut self) {
        self.x.reset();
        self.y.reset();
    }
}

/// A uniform Catmull-Rom spline through `p1` and `p2` (with neighbours `p0` and `p3`) at `t` in
/// 0..=1. Works on any number of interpolated channels.
pub fn catmull_rom<const N: usize>(
    p0: [f32; N],
    p1: [f32; N],
    p2: [f32; N],
    p3: [f32; N],
    t: f32,
) -> [f32; N] {
    let t2 = t * t;
    let t3 = t2 * t;
    let mut out = [0.0; N];
    for i in 0..N {
        out[i] = 0.5
            * ((2.0 * p1[i])
                + (-p0[i] + p2[i]) * t
                + (2.0 * p0[i] - 5.0 * p1[i] + 4.0 * p2[i] - p3[i]) * t2
                + (-p0[i] + 3.0 * p1[i] - 3.0 * p2[i] + p3[i]) * t3);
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
    fn one_euro_passes_constant_input_and_damps_jitter() {
        let mut f = OneEuro::new(1.0, 0.0, 1.0);
        for _ in 0..10 {
            assert!((f.filter(5.0, 0.01) - 5.0).abs() < 1e-6);
        }
        // Alternating jitter of ±1 around 5 is reduced a lot at rest.
        let mut f = OneEuro::new(1.0, 0.0, 1.0);
        let mut max_dev: f32 = 0.0;
        for i in 0..200 {
            let x = if i % 2 == 0 { 6.0 } else { 4.0 };
            let y = f.filter(x, 0.008);
            if i > 150 {
                max_dev = max_dev.max((y - 5.0).abs());
            }
        }
        assert!(max_dev < 0.2, "jitter left: {max_dev}");
    }

    #[test]
    fn one_euro_follows_fast_motion_with_beta() {
        let run = |beta| {
            let mut f = OneEuro::new(1.0, beta, 1.0);
            let mut y = 0.0;
            for i in 0..50 {
                y = f.filter(i as f32 * 10.0, 0.008);
            }
            490.0 - y
        };
        let lag_without = run(0.0);
        let lag_with = run(0.05);
        assert!(lag_with < lag_without / 3.0, "{lag_with} vs {lag_without}");
    }

    #[test]
    fn point_filter_resets() {
        let mut f = PointFilter::default();
        f.filter((0.0, 0.0), 0.01);
        f.reset();
        assert_eq!(f.filter((100.0, 50.0), 0.01), (100.0, 50.0));
    }

    #[test]
    fn catmull_rom_interpolates_its_control_points() {
        let p = [[0.0, 0.0], [1.0, 2.0], [3.0, 3.0], [4.0, 1.0]];
        assert_eq!(catmull_rom(p[0], p[1], p[2], p[3], 0.0), p[1]);
        let end = catmull_rom(p[0], p[1], p[2], p[3], 1.0);
        assert!((end[0] - 3.0).abs() < 1e-6 && (end[1] - 3.0).abs() < 1e-6);
        // Collinear, evenly spaced points give a straight, evenly parametrized line.
        let mid = catmull_rom([0.0], [1.0], [2.0], [3.0], 0.5);
        assert!((mid[0] - 1.5).abs() < 1e-6);
    }
}
