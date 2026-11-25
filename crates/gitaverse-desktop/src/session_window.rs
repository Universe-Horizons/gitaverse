//! Where the window opens (Rust addition, F-020): the saved bounds, kept on a screen that is
//! still there. GPUI cannot move a window once it is open, so this runs before `open_window`.
//! Wayland ignores the position; the size and the maximized or full-screen state still apply.

use gitaverse_ui_model::{WindowGeometry, WindowMode};
use gpui::{Bounds, Pixels, WindowBounds, point, px, size};

use crate::app::{WINDOW_MIN_SIZE, WINDOW_SIZE};

/// The least overlap, in pixels each way, for the saved bounds to count as on a screen.
const ON_SCREEN: f32 = 64.0;

/// A screen as [`restore_bounds`] sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    /// Its stable id (the platform's display UUID), when the platform gives one.
    pub uuid: Option<String>,
    /// Its bounds, in logical pixels.
    pub bounds: Bounds<Pixels>,
}

fn overlap(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> (f32, f32) {
    let w = f32::from(a.right().min(b.right())) - f32::from(a.left().max(b.left()));
    let h = f32::from(a.bottom().min(b.bottom())) - f32::from(a.top().max(b.top()));
    (w, h)
}

fn on(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    let (w, h) = overlap(a, b);
    w >= ON_SCREEN && h >= ON_SCREEN
}

fn centered(on: Option<&Bounds<Pixels>>, (w, h): (f32, f32)) -> Bounds<Pixels> {
    let (cx, cy) = on.map_or((w / 2.0, h / 2.0), |d| {
        let c = d.center();
        (f32::from(c.x), f32::from(c.y))
    });
    Bounds {
        origin: point(px(cx - w / 2.0), px(cy - h / 2.0)),
        size: size(px(w), px(h)),
    }
}

/// The window's bounds and screen (an index into `displays`) for the saved geometry.
///
/// The saved screen (matched by its id) when it is still there, else a screen the saved bounds
/// overlap by at least 64 × 64 px, else the primary screen. The size is at least
/// [`WINDOW_MIN_SIZE`] and at most the screen's; the saved position is kept when the window is
/// on that screen (moved inside it if it hangs over an edge), else it is centred there. Without
/// saved geometry: [`WINDOW_SIZE`] centred on the primary screen, as before the session was
/// saved.
pub fn restore_bounds(
    saved: Option<&WindowGeometry>,
    displays: &[DisplayInfo],
    primary: Option<Bounds<Pixels>>,
) -> (WindowBounds, Option<usize>) {
    let primary_index = primary.and_then(|p| displays.iter().position(|d| d.bounds == p));
    let Some(geometry) = saved else {
        return (
            WindowBounds::Windowed(centered(primary.as_ref(), WINDOW_SIZE)),
            primary_index,
        );
    };
    let g = geometry;
    let rect = Bounds {
        origin: point(px(g.x), px(g.y)),
        size: size(px(g.width), px(g.height)),
    };
    let by_id = g
        .display
        .as_ref()
        .and_then(|id| displays.iter().position(|d| d.uuid.as_ref() == Some(id)));
    let index = by_id
        .or_else(|| displays.iter().position(|d| on(&rect, &d.bounds)))
        .or(primary_index);
    let screen = index
        .and_then(|i| displays.get(i))
        .map(|d| d.bounds)
        .or(primary);
    let (max_w, max_h) = screen.map_or((f32::MAX, f32::MAX), |s| {
        (f32::from(s.size.width), f32::from(s.size.height))
    });
    let width = g.width.min(max_w).max(WINDOW_MIN_SIZE.0);
    let height = g.height.min(max_h).max(WINDOW_MIN_SIZE.1);
    let bounds = match screen {
        Some(area) if on(&rect, &area) => {
            // Inside the screen when it fits.
            let clamp = |v: f32, lo: f32, hi: f32| if hi < lo { lo } else { v.clamp(lo, hi) };
            let left = clamp(g.x, f32::from(area.left()), f32::from(area.right()) - width);
            let top = clamp(
                g.y,
                f32::from(area.top()),
                f32::from(area.bottom()) - height,
            );
            Bounds {
                origin: point(px(left), px(top)),
                size: size(px(width), px(height)),
            }
        }
        Some(area) => centered(Some(&area), (width, height)),
        None => Bounds {
            origin: point(px(g.x), px(g.y)),
            size: size(px(width), px(height)),
        },
    };
    let window_bounds = match g.mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    };
    (window_bounds, index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    /// A 1920 × 1080 primary screen and a 2560 × 1440 one to its right.
    fn screens() -> Vec<DisplayInfo> {
        vec![
            DisplayInfo {
                uuid: Some("left".to_owned()),
                bounds: rect(0.0, 0.0, 1920.0, 1080.0),
            },
            DisplayInfo {
                uuid: Some("right".to_owned()),
                bounds: rect(1920.0, 0.0, 2560.0, 1440.0),
            },
        ]
    }

    fn geometry(x: f32, y: f32, w: f32, h: f32, display: Option<&str>) -> WindowGeometry {
        WindowGeometry {
            x,
            y,
            width: w,
            height: h,
            mode: WindowMode::Windowed,
            display: display.map(str::to_owned),
        }
    }

    fn windowed(b: WindowBounds) -> Bounds<Pixels> {
        match b {
            WindowBounds::Windowed(b) => b,
            other => panic!("not windowed: {other:?}"),
        }
    }

    const PRIMARY: Option<Bounds<Pixels>> = None;

    fn primary() -> Bounds<Pixels> {
        rect(0.0, 0.0, 1920.0, 1080.0)
    }

    #[test]
    fn the_saved_screen_and_bounds_come_back() {
        let g = geometry(2000.0, 100.0, 1400.0, 900.0, Some("right"));
        let (b, screen) = restore_bounds(Some(&g), &screens(), Some(primary()));
        assert_eq!(screen, Some(1));
        assert_eq!(windowed(b), rect(2000.0, 100.0, 1400.0, 900.0));
    }

    #[test]
    fn a_screen_that_is_gone_falls_back_to_one_the_bounds_are_on() {
        let g = geometry(2100.0, 50.0, 1200.0, 800.0, Some("unplugged"));
        let (b, screen) = restore_bounds(Some(&g), &screens(), Some(primary()));
        assert_eq!(screen, Some(1));
        assert_eq!(windowed(b), rect(2100.0, 50.0, 1200.0, 800.0));
    }

    #[test]
    fn bounds_off_every_screen_are_centred_on_the_primary_with_their_size() {
        let g = geometry(-5000.0, -5000.0, 1200.0, 800.0, None);
        let (b, screen) = restore_bounds(Some(&g), &screens(), Some(primary()));
        assert_eq!(screen, Some(0));
        assert_eq!(windowed(b), rect(360.0, 140.0, 1200.0, 800.0));
    }

    #[test]
    fn the_size_is_clamped_to_the_minimum_and_to_the_screen() {
        let small = geometry(100.0, 100.0, 300.0, 200.0, Some("left"));
        let (b, _) = restore_bounds(Some(&small), &screens(), Some(primary()));
        let b = windowed(b);
        assert_eq!(
            (f32::from(b.size.width), f32::from(b.size.height)),
            WINDOW_MIN_SIZE
        );
        let huge = geometry(0.0, 0.0, 5000.0, 4000.0, Some("left"));
        let (b, _) = restore_bounds(Some(&huge), &screens(), Some(primary()));
        assert_eq!(windowed(b), rect(0.0, 0.0, 1920.0, 1080.0));
        // Hanging over the right edge: moved inside the screen.
        let over = geometry(1500.0, 0.0, 1000.0, 700.0, Some("left"));
        let (b, _) = restore_bounds(Some(&over), &screens(), Some(primary()));
        assert_eq!(windowed(b), rect(920.0, 0.0, 1000.0, 700.0));
    }

    #[test]
    fn maximized_and_full_screen_keep_the_restore_bounds() {
        let mut g = geometry(100.0, 80.0, 1300.0, 850.0, Some("left"));
        g.mode = WindowMode::Maximized;
        let (b, _) = restore_bounds(Some(&g), &screens(), Some(primary()));
        assert_eq!(b, WindowBounds::Maximized(rect(100.0, 80.0, 1300.0, 850.0)));
        g.mode = WindowMode::Fullscreen;
        let (b, _) = restore_bounds(Some(&g), &screens(), Some(primary()));
        assert_eq!(
            b,
            WindowBounds::Fullscreen(rect(100.0, 80.0, 1300.0, 850.0))
        );
    }

    #[test]
    fn without_saved_geometry_the_window_is_centred_at_its_default_size() {
        let (b, screen) = restore_bounds(None, &screens(), Some(primary()));
        assert_eq!(screen, Some(0));
        assert_eq!(windowed(b), rect(240.0, 90.0, 1440.0, 900.0));
        // No screen known (a headless platform): the default size at the origin's centre.
        let (b, screen) = restore_bounds(None, &[], PRIMARY);
        assert_eq!(screen, None);
        assert_eq!(windowed(b).size, size(px(1440.0), px(900.0)));
    }
}
