//! Measures: where an element is drawn in a named state, and the colour of a picture's
//! rectangle.
//!
//! The off-screen context that draws the pictures gives no element bounds. [`Measure`] takes a
//! scene's steps in a `TestAppContext` built with the same Core Text system and the same window
//! size, where `VisualTestContext::debug_bounds` gives the window bounds of an element by its
//! debug selector (recorded only with debug assertions, so in the dev profile).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_desktop::DesktopWindow;
use gitaverse_testing::FakeClock;
use gitaverse_ui_model::imagination::MemoryImaginationFs;
use gitaverse_ui_model::{AppState, AppStore, GitBridge, StoreDeps, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Bounds, Context, Entity, Pixels, PlatformInput, TestAppContext,
    TestDispatcher, VisualTestContext, Window, px, size,
};
use image::RgbaImage;

use crate::driver::{Driver, Open, demo_clock};
use crate::run::{Config, Found, Mode, Run, Target};
use crate::scenes;

/// The window bounds, in points, of the elements `selectors` names in the state `state` (a name
/// of the table), reached as the harness reaches it with `cfg`'s window size and model. `None`
/// for a selector that is not drawn there.
pub(crate) fn measure(
    cfg: &Config,
    state: &'static str,
    selectors: impl Fn(&AppState) -> Vec<String> + 'static,
) -> Found {
    let Some((_, found)) = measure_all(cfg, &[state], selectors).pop() else {
        panic!("the scene never reached {state}")
    };
    found
}

/// [`measure`] in each of `states`, which one scene takes, in one pass of that scene: the bounds
/// by state, in the order the scene reaches them.
pub(crate) fn measure_all(
    cfg: &Config,
    states: &[&'static str],
    selectors: impl Fn(&AppState) -> Vec<String> + 'static,
) -> Vec<(&'static str, Found)> {
    let Some(first) = states.first() else {
        return Vec::new();
    };
    let scene = Run::state(first).scene;
    assert!(
        states.iter().all(|s| Run::state(s).scene == scene),
        "the states of one measure are taken by one scene"
    );
    let run = Rc::new(Run {
        cfg: Config {
            only: Vec::new(),
            ..cfg.clone()
        },
        mode: Mode::Measure(RefCell::new(Target {
            states: states.to_vec(),
            selectors: Box::new(selectors),
            found: Vec::new(),
        })),
        captures: RefCell::new(Vec::new()),
    });
    scenes::run::<Measure>(&run, scene);
    let Mode::Measure(target) = &run.mode else {
        unreachable!("a measuring run")
    };
    let found = std::mem::take(&mut target.borrow_mut().found);
    for s in states {
        assert!(
            found.iter().any(|(name, _)| name == s),
            "the scene never reached {s}"
        );
    }
    found
}

/// The mean colour (red, green, blue, alpha, each 0 to 255) of `rect`, given in window points,
/// in a picture drawn at `scale` pixels per point. A rectangle outside the picture is cut to it;
/// an empty one gives `None`.
pub(crate) fn mean_color(image: &RgbaImage, scale: f32, rect: Bounds<Pixels>) -> Option<[f64; 4]> {
    let to_px = |v: Pixels, limit: u32| ((f32::from(v) * scale).round().max(0.0) as u32).min(limit);
    let x0 = to_px(rect.origin.x, image.width());
    let y0 = to_px(rect.origin.y, image.height());
    let x1 = to_px(rect.origin.x + rect.size.width, image.width());
    let y1 = to_px(rect.origin.y + rect.size.height, image.height());
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut sum = [0.0_f64; 4];
    for y in y0..y1 {
        for x in x0..x1 {
            let p = image.get_pixel(x, y).0;
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f64::from(c);
            }
        }
    }
    let n = f64::from((x1 - x0) * (y1 - y0));
    Some(sum.map(|s| s / n))
}

/// The leaked `&'static str` that `debug_bounds` takes (a short-lived example).
fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

/// One app with its window in GPUI's test context, with the real fonts: it lays out and paints
/// as the app does, without drawing pixels.
pub(crate) struct Measure {
    run: Rc<Run>,
    cx: TestAppContext,
    vcx: VisualTestContext,
    store: Arc<AppStore>,
    clock: FakeClock,
    view: Entity<DesktopWindow>,
}

impl Driver for Measure {
    fn open(run: &Rc<Run>, open: Open) -> Self {
        let mut cx = TestAppContext::build_with_text_system(
            TestDispatcher::new(0),
            None,
            Arc::new(gpui_apple::AppleTextSystem::new()),
        );
        let clock = demo_clock();
        let executor = cx.executor();
        let store = AppStore::new(StoreDeps {
            clock: Arc::new(clock.clone()),
            bridge: open.bridge.map(|b| b as Arc<dyn GitBridge>),
            spawn: Arc::new(move |future| executor.spawn(future).detach()),
        });
        cx.update(|cx| gitaverse_desktop::init(cx, ThemeKind::Dark));
        let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
        let files = Arc::new(MemoryImaginationFs::new());
        let mut view = None;
        let (w, h) = open.size;
        let window = cx.open_window(size(px(w), px(h)), |window, cx| {
            let root = cx.new(|cx| DesktopWindow::new(handle, files, window, cx));
            view = Some(root.clone());
            gpui_component::Root::new(root, window, cx)
        });
        let mut vcx = VisualTestContext::from_window(window.into(), &cx);
        vcx.update(|window, _| window.activate_window());
        let mut m = Self {
            run: Rc::clone(run),
            cx,
            vcx,
            store,
            clock,
            view: view.unwrap(),
        };
        m.settle();
        m
    }

    fn store(&self) -> &Arc<AppStore> {
        &self.store
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.vcx.run_until_parked();
        }
    }

    fn frame(&mut self) {
        for _ in 0..2 {
            self.vcx.update(Window::simulate_next_frame);
            self.settle();
        }
    }

    fn step(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.settle();
        self.frame();
    }

    fn dispatch(&mut self, event: PlatformInput) {
        self.vcx.update(|window, cx| {
            window.dispatch_event(event, cx);
        });
        self.settle();
    }

    fn with_view(&mut self, f: impl FnOnce(&mut DesktopWindow, &mut Context<'_, DesktopWindow>)) {
        let view = self.view.clone();
        self.vcx.update(|_, cx| view.update(cx, f));
    }

    fn bounds_of(&mut self, _state: &'static str, selector: &str) -> Option<Bounds<Pixels>> {
        // The scene asks right after it took the state: this window is in it.
        self.frame();
        self.vcx.debug_bounds(leak(selector))
    }

    fn shot(&mut self, name: &str) {
        let run = Rc::clone(&self.run);
        let Mode::Measure(target) = &run.mode else {
            unreachable!("Measure only measures")
        };
        let wanted = {
            let t = target.borrow();
            let state = t.states.iter().find(|s| **s == name).copied();
            state.filter(|s| !t.found.iter().any(|(done, _)| done == s))
        };
        let Some(state) = wanted else {
            return;
        };
        self.frame();
        let selectors = (target.borrow().selectors)(&self.store.state());
        let found = selectors
            .into_iter()
            .map(|sel| {
                let bounds = self.vcx.debug_bounds(leak(&sel));
                (sel, bounds)
            })
            .collect();
        target.borrow_mut().found.push((state, found));
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        self.store.dispose();
        self.cx.quit();
    }
}
