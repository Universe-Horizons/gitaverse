//! The canvas view: pan, zoom and rotation, mapping canvas pixels to view pixels.
//!
//! `screen = view_centre + pan + zoom · R(rotation) · (canvas − canvas_centre)`, in the view's
//! logical pixels (relative to its top-left corner).

#![allow(
    clippy::many_single_char_names,
    reason = "affine and colour maths use the usual one-letter names"
)]

/// Smallest zoom.
pub const MIN_ZOOM: f32 = 0.05;
/// Largest zoom.
pub const MAX_ZOOM: f32 = 32.0;
/// The share of the view a fitted canvas fills.
pub const FIT_MARGIN: f32 = 0.92;

/// The view transform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewTransform {
    /// Scale, canvas pixels to view pixels.
    pub zoom: f32,
    /// Rotation in radians, clockwise on screen.
    pub rotation: f32,
    /// Offset of the canvas centre from the view centre.
    pub pan: (f32, f32),
    /// The canvas size.
    pub canvas: (f32, f32),
    /// The view size.
    pub view: (f32, f32),
}

impl ViewTransform {
    /// The canvas fitted in the view, unrotated.
    pub fn fitted(canvas: (f32, f32), view: (f32, f32)) -> Self {
        let mut t = Self {
            zoom: 1.0,
            rotation: 0.0,
            pan: (0.0, 0.0),
            canvas,
            view,
        };
        t.fit();
        t
    }

    /// Fits the canvas in the view and clears pan and rotation.
    pub fn fit(&mut self) {
        self.fit_with_side_room(0.0);
    }

    /// Fits the canvas in the view, leaving `room` view pixels free at the left and the right
    /// (the page spread's neighbours), and clears pan and rotation. At least half the view's
    /// width stays for the canvas.
    pub fn fit_with_side_room(&mut self, room: f32) {
        let (cw, ch) = (self.canvas.0.max(1.0), self.canvas.1.max(1.0));
        let (vw, vh) = (self.view.0.max(1.0), self.view.1.max(1.0));
        let avail = (vw - 2.0 * room.max(0.0)).max(vw * 0.5);
        self.zoom = ((avail / cw).min(vh / ch) * FIT_MARGIN).clamp(MIN_ZOOM, MAX_ZOOM);
        self.rotation = 0.0;
        self.pan = (0.0, 0.0);
    }

    /// Changes the view size, keeping the canvas centred where it was relative to the centre.
    pub fn set_view(&mut self, view: (f32, f32)) {
        self.view = view;
    }

    /// The affine matrix `[a, b, c, d, e, f]`: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
    pub fn matrix(&self) -> [f32; 6] {
        let (s, c) = self.rotation.sin_cos();
        let z = self.zoom;
        let (ccx, ccy) = (self.canvas.0 * 0.5, self.canvas.1 * 0.5);
        let (ox, oy) = (
            self.view.0 * 0.5 + self.pan.0,
            self.view.1 * 0.5 + self.pan.1,
        );
        let (a, b, cc, d) = (z * c, z * s, -z * s, z * c);
        [
            a,
            b,
            cc,
            d,
            ox - (a * ccx + cc * ccy),
            oy - (b * ccx + d * ccy),
        ]
    }

    /// The tiny-skia transform to device pixels (`scale`: the window's scale factor).
    pub fn to_skia(&self, scale: f32) -> tiny_skia::Transform {
        let [a, b, c, d, e, f] = self.matrix();
        tiny_skia::Transform::from_row(
            a * scale,
            b * scale,
            c * scale,
            d * scale,
            e * scale,
            f * scale,
        )
    }

    /// A canvas point in view pixels.
    pub fn to_screen(&self, p: (f32, f32)) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.matrix();
        (a * p.0 + c * p.1 + e, b * p.0 + d * p.1 + f)
    }

    /// A view point in canvas pixels.
    pub fn to_canvas(&self, s: (f32, f32)) -> (f32, f32) {
        let (sin, cos) = (-self.rotation).sin_cos();
        let x = (s.0 - self.view.0 * 0.5 - self.pan.0) / self.zoom;
        let y = (s.1 - self.view.1 * 0.5 - self.pan.1) / self.zoom;
        (
            cos * x - sin * y + self.canvas.0 * 0.5,
            sin * x + cos * y + self.canvas.1 * 0.5,
        )
    }

    /// Moves the canvas by a view-pixel delta.
    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan.0 += dx;
        self.pan.1 += dy;
    }

    /// Keeps the canvas point under `anchor` (view pixels) there while the view changes.
    fn keep_anchor(&mut self, anchor: (f32, f32), change: impl FnOnce(&mut Self)) {
        let q = self.to_canvas(anchor);
        change(self);
        let now = self.to_screen(q);
        self.pan.0 += anchor.0 - now.0;
        self.pan.1 += anchor.1 - now.1;
    }

    /// Multiplies the zoom by `factor` around `anchor`.
    pub fn zoom_about(&mut self, anchor: (f32, f32), factor: f32) {
        self.keep_anchor(anchor, |t| {
            t.zoom = (t.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        });
    }

    /// Rotates by `radians` around `anchor`.
    pub fn rotate_about(&mut self, anchor: (f32, f32), radians: f32) {
        self.keep_anchor(anchor, |t| {
            t.rotation = (t.rotation + radians).rem_euclid(std::f32::consts::TAU);
        });
    }

    /// Clears the rotation, keeping the view centre in place.
    pub fn reset_rotation(&mut self) {
        let centre = (self.view.0 * 0.5, self.view.1 * 0.5);
        let r = self.rotation;
        self.rotate_about(centre, -r);
        self.rotation = 0.0;
    }

    /// The rotation in whole degrees, 0..360.
    pub fn rotation_degrees(&self) -> f32 {
        self.rotation.to_degrees().round().rem_euclid(360.0)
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

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2
    }

    #[test]
    fn fit_centres_the_canvas() {
        let t = ViewTransform::fitted((2000.0, 1000.0), (1000.0, 1000.0));
        assert!((t.zoom - 0.46).abs() < 1e-4);
        assert!(close(t.to_screen((1000.0, 500.0)), (500.0, 500.0)));
        assert!(close(t.to_screen((0.0, 0.0)), (40.0, 270.0)));
    }

    #[test]
    fn fit_leaves_side_room() {
        let mut t = ViewTransform::fitted((2000.0, 1000.0), (1000.0, 1000.0));
        t.zoom_about((10.0, 10.0), 3.0);
        t.rotate_about((10.0, 10.0), 0.5);
        t.fit_with_side_room(100.0);
        assert!((t.zoom - 800.0 / 2000.0 * FIT_MARGIN).abs() < 1e-5);
        assert_eq!(t.rotation, 0.0);
        assert!(close(t.to_screen((1000.0, 500.0)), (500.0, 500.0)));
        assert!(t.to_screen((0.0, 0.0)).0 >= 100.0);
        let mut plain = t;
        plain.fit();
        t.fit_with_side_room(0.0);
        assert_eq!(t, plain);
        assert_eq!(t, ViewTransform::fitted((2000.0, 1000.0), (1000.0, 1000.0)));
        t.fit_with_side_room(10_000.0);
        assert!((t.zoom - 500.0 / 2000.0 * FIT_MARGIN).abs() < 1e-5);
    }

    #[test]
    fn to_canvas_inverts_to_screen_under_any_transform() {
        let mut t = ViewTransform::fitted((800.0, 600.0), (1024.0, 768.0));
        t.zoom_about((100.0, 200.0), 2.5);
        t.rotate_about((300.0, 300.0), 0.7);
        t.pan_by(-40.0, 13.0);
        for p in [(0.0, 0.0), (800.0, 600.0), (123.4, 456.7)] {
            assert!(close(t.to_canvas(t.to_screen(p)), p), "{p:?}");
        }
        let m = t.to_skia(1.0);
        let mut pt = tiny_skia::Point::from_xy(123.4, 456.7);
        m.map_point(&mut pt);
        assert!(close((pt.x, pt.y), t.to_screen((123.4, 456.7))));
    }

    #[test]
    fn zoom_and_rotation_keep_the_anchor_still() {
        let mut t = ViewTransform::fitted((800.0, 600.0), (1024.0, 768.0));
        let anchor = (200.0, 150.0);
        let q = t.to_canvas(anchor);
        t.zoom_about(anchor, 3.0);
        assert!(close(t.to_screen(q), anchor));
        t.rotate_about(anchor, 1.1);
        assert!(close(t.to_screen(q), anchor));
        t.zoom_about(anchor, 1e9);
        assert_eq!(t.zoom, MAX_ZOOM);
        t.reset_rotation();
        assert_eq!(t.rotation, 0.0);
        assert_eq!(t.rotation_degrees(), 0.0);
    }
}
