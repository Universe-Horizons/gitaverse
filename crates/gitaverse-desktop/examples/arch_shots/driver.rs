//! The desktop window driven through the store, and the off-screen window that draws it.
//!
//! A scene is written once over [`Driver`]: [`Shots`] draws it with GPUI's
//! `HeadlessAppContext` (Core Text and the Metal headless renderer) and writes the pictures;
//! `measure::Measure` takes the same steps in a `TestAppContext` with the same text system and
//! reads the bounds of elements by their debug selectors.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_desktop::DesktopWindow;
use gitaverse_testing::FakeClock;
use gitaverse_ui_model::architecture::{
    Diagram, ElementId, GLIDE_MS, HIGHLIGHT_MS, PULSE_MS, Since, TRANSITION_MS,
};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::imagination::MemoryImaginationFs;
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{AppState, AppStore, GitBridge, StoreDeps, ThemeKind};
use gitaverse_ui_theme::{Assets, StoreHandle};
use gpui::{
    AnyWindowHandle, AppContext as _, Bounds, Context, Entity, HeadlessAppContext, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, ScrollDelta,
    ScrollWheelEvent, TouchPhase, point, px, size,
};
use image::RgbaImage;

use crate::run::{Capture, Mode, Run};

/// How a scene opens its window.
pub(crate) struct Open {
    /// The window's size in points.
    pub(crate) size: (f32, f32),
    /// A fake bridge; none shows the built-in demo repository.
    pub(crate) bridge: Option<Arc<FakeBridge>>,
}

/// The store's clock at the demo's "now", standing still.
pub(crate) fn demo_clock() -> FakeClock {
    FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    )
}

/// What a scene does with a window: the store's actions, the clocks, window events and the
/// picture of a state.
pub(crate) trait Driver: Sized {
    /// Opens the desktop window over a new store, in front.
    fn open(run: &Rc<Run>, open: Open) -> Self;
    /// The store.
    fn store(&self) -> &Arc<AppStore>;
    /// Runs spawned work until nothing is left.
    fn settle(&mut self);
    /// Delivers the frame a view asked for and draws it.
    fn frame(&mut self);
    /// Advances the store's clock and the executor's (the views' timers) by `ms`, then draws.
    fn step(&mut self, ms: u64);
    /// Hands `event` to the window object, in-process, as the platform would.
    fn dispatch(&mut self, event: PlatformInput);
    /// Calls `f` on the desktop window's view.
    fn with_view(&mut self, f: impl FnOnce(&mut DesktopWindow, &mut Context<'_, DesktopWindow>));
    /// The state `name` is reached: its picture, or its measures.
    fn shot(&mut self, name: &str);
    /// The window bounds of the element `selector` in the state `state`, which the scene has
    /// just taken (`None`: not drawn): read in a measuring pass of the scene up to that state
    /// when drawing pictures, and in its own window when measuring.
    fn bounds_of(&mut self, state: &'static str, selector: &str) -> Option<Bounds<Pixels>>;

    /// The store's state.
    fn st(&self) -> Arc<AppState> {
        self.store().state()
    }

    /// Lets every glide, transition, pulse and fade end.
    fn rest(&mut self) {
        let longest = GLIDE_MS.max(TRANSITION_MS).max(HIGHLIGHT_MS).max(PULSE_MS);
        self.step(u64::from(longest) + 60);
    }

    /// Shows Architecture with the legend and the outline open, as the states of the earlier
    /// waves were taken (Architecture opens with its outline closed since the owner's decision
    /// D3 of 2026-12-17; the group of the decisions shows it as it opens), and lets it settle.
    fn show_architecture(&mut self) {
        self.show_architecture_as_it_opens();
        self.outline(true);
    }

    /// Shows Architecture as it opens, the outline closed, with the legend open, and lets it
    /// settle.
    fn show_architecture_as_it_opens(&mut self) {
        self.store().show_architecture();
        self.settle();
        self.rest();
        assert!(self.st().architecture_shown(), "Architecture is shown");
        self.open_legend();
    }

    /// Opens or closes the view's outline (Ctrl+J's action) and lets it settle: Architecture
    /// opens with it closed (the owner's decision D3 of 2026-12-17).
    fn outline(&mut self, open: bool) {
        let shown = self
            .st()
            .active_architecture()
            .is_some_and(|v| v.outline_open);
        if shown != open {
            self.store().toggle_arch_outline();
        }
        self.settle();
        self.rest();
    }

    /// Hands a left press and its release at `x`, `y` (window points) to the window object.
    fn press(&mut self, x: f32, y: f32) {
        let position = point(px(x), px(y));
        self.dispatch(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }));
        self.dispatch(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::none(),
            click_count: 1,
        }));
        self.rest();
    }

    /// Opens the legend when it is closed.
    fn open_legend(&mut self) {
        let open = self
            .st()
            .active_architecture()
            .is_some_and(|v| v.legend_open);
        if !open {
            self.store().toggle_arch_legend();
        }
        self.rest();
    }

    /// The part titled `title` in the diagram shown.
    fn part(&self, title: &str) -> ElementId {
        part_in(&self.st(), title).unwrap_or_else(|| panic!("no part {title}"))
    }

    /// Shows `diagram` and lets it settle.
    fn diagram(&mut self, diagram: Diagram) {
        self.store().set_arch_diagram(diagram);
        self.settle();
        self.rest();
    }

    /// Switches to the theme `kind` and lets it settle.
    fn theme(&mut self, kind: ThemeKind) {
        while self.st().theme != kind {
            self.store().cycle_theme();
        }
        self.settle();
        self.rest();
    }

    /// Sets Since and lets the change end.
    fn since(&mut self, since: Since) {
        self.store().set_arch_since(since);
        self.settle();
        self.rest();
    }

    /// Selects the part titled `title`, or nothing.
    fn select(&mut self, title: Option<&str>) {
        let id = title.map(|t| self.part(t));
        self.store().select_arch_element(id);
        self.rest();
    }

    /// The part titled `title` under the pointer (the store's action), or nothing.
    fn hover(&mut self, title: Option<&str>) {
        let id = title.map(|t| self.part(t));
        self.store().set_arch_hover(id);
        self.rest();
    }

    /// Moves the pointer to `x`, `y` (window points).
    fn move_to(&mut self, x: f32, y: f32) {
        self.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::none(),
        }));
    }

    /// Lets a view's own fades end, which run on the real clock.
    fn fade(&mut self) {
        std::thread::sleep(Duration::from_millis(200));
        self.frame();
    }

    /// Turns the wheel over `x`, `y` (window points) so that the content moves up by `by`.
    fn wheel(&mut self, x: f32, y: f32, by: f32) {
        self.dispatch(PlatformInput::ScrollWheel(ScrollWheelEvent {
            position: point(px(x), px(y)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-by))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
        }));
        self.rest();
    }

    /// Picks up what is at `from` and holds it over `to`, both in window points.
    fn drag_and_hold(&mut self, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
        self.dispatch(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
        }));
        // The drag starts with the first move past a few points; the next ones carry it on.
        // The picture that follows the pointer is drawn where the move before left it, so the
        // last move comes twice.
        for step in [1_u8, 2, 3, 4, 4] {
            let part = f32::from(step) / 4.0;
            self.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
                position: from + (to - from) * part,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            }));
            self.frame();
        }
    }
}

/// The part titled `title` in the diagram shown in `state`.
pub(crate) fn part_in(state: &AppState, title: &str) -> Option<ElementId> {
    state
        .active_architecture()?
        .layout
        .as_deref()?
        .nodes
        .iter()
        .find(|n| &*n.title == title)
        .and_then(|n| n.id.clone())
}

/// The debug selector of the card titled `title` in the diagram shown in `state`.
pub(crate) fn card_selector(state: &AppState, title: &str) -> String {
    let key = state
        .active_architecture()
        .and_then(|v| v.layout.as_deref())
        .and_then(|l| l.nodes.iter().find(|n| &*n.title == title))
        .map_or_else(|| panic!("no card {title}"), |n| n.key.clone());
    format!("arch-card-{key}")
}

/// The titles of the parts in the diagram shown in `state`.
pub(crate) fn titles(state: &AppState) -> Vec<String> {
    state
        .active_architecture()
        .and_then(|v| v.layout.as_deref())
        .map(|l| l.nodes.iter().map(|n| n.title.clone()).collect())
        .unwrap_or_default()
}

/// One app with its window, drawn off screen.
pub(crate) struct Shots {
    run: Rc<Run>,
    cx: HeadlessAppContext,
    store: Arc<AppStore>,
    clock: FakeClock,
    window: AnyWindowHandle,
    view: Entity<DesktopWindow>,
    size: (f32, f32),
}

impl Driver for Shots {
    fn open(run: &Rc<Run>, open: Open) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui_apple::AppleTextSystem::new()),
            Arc::new(Assets::new().with_fallback(gpui_kit_assets::Assets)),
            gpui_platform::current_headless_renderer,
        );
        let clock = demo_clock();
        let executor = cx.background_executor().clone();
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
        let window = cx
            .open_window(size(px(w), px(h)), |window, cx| {
                let root = cx.new(|cx| DesktopWindow::new(handle, files, window, cx));
                view = Some(root.clone());
                cx.new(|cx| gpui_component::Root::new(root, window, cx))
            })
            .unwrap();
        let mut shots = Self {
            run: Rc::clone(run),
            cx,
            store,
            clock,
            window: window.into(),
            view: view.unwrap(),
            size: open.size,
        };
        // In front: the dots run only then (as in the app).
        shots
            .cx
            .update_window(shots.window, |_, window, _| window.activate_window())
            .unwrap();
        shots.settle();
        shots
    }

    fn store(&self) -> &Arc<AppStore> {
        &self.store
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
        }
    }

    fn frame(&mut self) {
        for _ in 0..2 {
            self.cx
                .update_window(self.window, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap();
            self.settle();
        }
    }

    fn step(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.cx.advance_clock(Duration::from_millis(ms));
        self.settle();
        self.frame();
    }

    fn dispatch(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.settle();
    }

    fn with_view(&mut self, f: impl FnOnce(&mut DesktopWindow, &mut Context<'_, DesktopWindow>)) {
        let view = self.view.clone();
        self.cx.update(|cx| view.update(cx, f));
    }

    fn bounds_of(&mut self, state: &'static str, selector: &str) -> Option<Bounds<Pixels>> {
        self.measured(state, selector)
    }

    fn shot(&mut self, name: &str) {
        let state = Run::state(name);
        let run = Rc::clone(&self.run);
        let Mode::Capture(dir) = &run.mode else {
            unreachable!("Shots only captures")
        };
        if !run.cfg.wants(state) {
            return;
        }
        self.frame();
        let image = self.cx.capture_screenshot(self.window).unwrap();
        let scale = self
            .cx
            .update_window(self.window, |_, window, _| window.scale_factor())
            .unwrap();
        let path = dir.join(format!("{}.png", run.cfg.file_name(state)));
        image.save(&path).unwrap();
        println!("{} {}x{}", path.display(), image.width(), image.height());
        run.captures.borrow_mut().push(Capture {
            state,
            path,
            window: self.size,
            scale,
            pixels: (image.width(), image.height()),
            flat: is_flat(&image),
            toasts: self.st().toasts.len(),
        });
    }
}

impl Shots {
    /// See [`Driver::bounds_of`]: a measuring pass of the scene up to `state`.
    fn measured(&self, state: &'static str, selector: &str) -> Option<Bounds<Pixels>> {
        let selector = selector.to_owned();
        crate::measure::measure(&self.run.cfg, state, move |_| vec![selector.clone()])
            .first()
            .and_then(|(_, b)| *b)
    }
}

impl Drop for Shots {
    fn drop(&mut self) {
        self.store.dispose();
    }
}

/// Whether every pixel of `image` has the colour of the first.
fn is_flat(image: &RgbaImage) -> bool {
    let mut pixels = image.pixels();
    let Some(first) = pixels.next() else {
        return true;
    };
    pixels.all(|p| p == first)
}
