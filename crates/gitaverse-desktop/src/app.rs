//! The application: the core's lifecycle, the bridge composition and the window (TS
//! `electron/main.ts` `ensureService`, `createWindow`, `window-all-closed`, `before-quit`, and
//! `src/main.tsx`).

use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_channel::Receiver;
use gitaverse_api::ErrorDto;
use gitaverse_host::{Core, CoreOptions, askpass_helper_args, create_core};
use gitaverse_ui_model::{AppStore, SessionOptions, Spawner, StoreDeps, ThemeKind};
use gitaverse_ui_repo::{PortImaginationFs, RepoBridge, peek_session_window, render_message};
use gitaverse_ui_theme::{Assets, StoreHandle};
use gpui::{
    App, AppContext as _, Bounds, FutureExt as _, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};

use crate::host::{DesktopHost, serve_host_requests};
use crate::keys::{Quit, bind_keys};
use crate::launch::LaunchOptions;
use crate::session_window::{DisplayInfo, restore_bounds};
use crate::window::DesktopWindow;

/// The window's size at start-up (TS `createWindow`: 1440 × 900).
pub const WINDOW_SIZE: (f32, f32) = (1440.0, 900.0);
/// The smallest window (TS `minWidth: 960, minHeight: 600`).
pub const WINDOW_MIN_SIZE: (f32, f32) = (960.0, 600.0);
/// The window title and the Linux application id.
const TITLE: &str = "Gitaverse";
const APP_ID: &str = "gitaverse";
/// The app icon (packaging/icons, docs/documentation/packaging.md) for the X11 window. Wayland
/// compositors take the icon from the installed desktop entry that matches [`APP_ID`].
const ICON_PNG: &[u8] = include_bytes!("../packaging/icons/64x64.png");

/// The decoded window icon; `None` (the window manager's default icon) if it does not decode.
fn window_icon() -> Option<Arc<image::RgbaImage>> {
    match image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png) {
        Ok(icon) => Some(Arc::new(icon.into_rgba8())),
        Err(err) => {
            tracing::warn!(%err, "the window icon did not decode");
            None
        }
    }
}

/// How long shutting down waits for a core that is still starting.
const CORE_START_WAIT: Duration = Duration::from_secs(10);
/// How long shutting down waits for `Core::dispose` (rust-coding-standards.md §15.4: a bounded
/// wait; TS waited for `core.dispose()` without a limit).
const DISPOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long quitting waits for the session to be saved (F-020).
const SESSION_FLUSH_WAIT: Duration = Duration::from_secs(2);
/// How long start-up waits to read the saved window bounds and layout before opening the
/// window without them (F-020).
const PEEK_WAIT: Duration = Duration::from_millis(400);
/// How long the smoke test waits for the first frame.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The core's cache budget for diffs and blobs, all sessions together (the host's default of
/// 256 MiB, kept for the server and the CLI, is more than the desktop's whole memory budget).
const DESKTOP_CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// `--dump-a11y`: how often it checks whether an assistive technology activated accessibility,
/// how many checks it makes before giving up (30 s), how long it lets the window settle (the
/// forced redraw after activation, the core's first answers) before the first tree, and how
/// long after each later step ([`crate::a11y_dump`]).
const A11Y_POLL: Duration = Duration::from_millis(200);
const A11Y_POLLS: u32 = 150;
const A11Y_SETTLE: Duration = Duration::from_millis(1500);
const A11Y_STEP: Duration = Duration::from_millis(700);

/// A [`Spawner`] over GPUI's background executor: the spawner the store and the core receive
/// (rust-coding-standards.md §15.4).
pub fn background_spawner(cx: &App) -> Spawner {
    let executor = cx.background_executor().clone();
    Arc::new(move |future| executor.spawn(future).detach())
}

/// Sets up the theme, fonts, GPUI Kit and the window's key bindings; run once at start-up,
/// before any window opens.
pub fn init(cx: &mut App, theme: ThemeKind) {
    gitaverse_ui_theme::init(cx, theme);
    bind_keys(cx);
}

/// The core's options: the embedder's spawner, this executable as git's askpass helper (TS ran
/// its helper script with `process.execPath`), the desktop's cache budget and this build's id
/// (the Architecture view reuses a folder's last model only when the same build made it).
fn core_options(spawn: Spawner) -> CoreOptions {
    let mut options = CoreOptions::new(spawn);
    options.limits.cache_bytes = Some(DESKTOP_CACHE_BYTES);
    options.features.build_id = Some(crate::build_info::current().id);
    options.askpass_helper = std::env::current_exe().ok();
    if options.askpass_helper.is_some() {
        options.askpass_helper_args = askpass_helper_args();
    }
    options
}

/// Where the core stands.
enum CoreState {
    /// `create_core` has not resolved yet.
    Starting,
    /// The core serves the bridge.
    Ready(Arc<Core>),
    /// The core could not start (the bridge answers `Unavailable`), or it was disposed.
    Gone,
}

/// The core's lifecycle (TS `ensureService` and `before-quit`): started once when the app
/// starts, attached to the bridge, disposed once when the app quits.
struct Lifecycle {
    store: Arc<AppStore>,
    core: RefCell<CoreState>,
    /// Closed once `create_core` has settled.
    settled: Receiver<()>,
    shutting_down: Cell<bool>,
}

impl Lifecycle {
    /// Starts the core on the background executor and attaches it to `bridge` (or fails the
    /// bridge with the rendered reason, TS `The Git engine could not start: ...`).
    fn start(
        store: Arc<AppStore>,
        bridge: RepoBridge,
        options: CoreOptions,
        cx: &mut App,
    ) -> Rc<Self> {
        let (done, settled) = async_channel::bounded::<()>(1);
        let life = Rc::new(Self {
            store,
            core: RefCell::new(CoreState::Starting),
            settled,
            shutting_down: Cell::new(false),
        });
        let created = cx.background_spawn(create_core(options));
        let this = Rc::clone(&life);
        cx.spawn(async move |_| {
            match created.await {
                Ok(core) => {
                    // The desktop's own `ui.*` and `desktop.*` events go through the core's
                    // redacting subscriber and sinks (only hosts install subscribers).
                    let _ = tracing::dispatcher::set_global_default(core.deps.dispatch.clone());
                    bridge.attach(core.client.clone());
                    *this.core.borrow_mut() = CoreState::Ready(Arc::new(core));
                    tracing::debug!("desktop.core.started");
                }
                Err(error) => {
                    let dto = ErrorDto::from(&error);
                    tracing::error!(code = ?dto.code, "desktop.core.startFailed");
                    bridge.fail(render_message(&dto.message));
                    *this.core.borrow_mut() = CoreState::Gone;
                }
            }
            drop(done);
        })
        .detach();
        life
    }

    /// Shuts down once (TS `before-quit`): saves the session (F-020, a bounded wait), stops the
    /// store's timers and subscriptions, disposes the core with a bounded wait (waiting first
    /// for a core that is still starting), then quits. Closing the last window comes here too,
    /// so its tabs are saved as they were.
    fn shut_down(self: &Rc<Self>, cx: &mut App) {
        if self.shutting_down.replace(true) {
            return;
        }
        let flush = self.store.flush_session();
        let this = Rc::clone(self);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            if flush
                .with_timeout(SESSION_FLUSH_WAIT, &executor)
                .await
                .is_err()
            {
                tracing::warn!("desktop.session.saveTimedOut");
            }
            this.store.dispose();
            let _ = this
                .settled
                .recv()
                .with_timeout(CORE_START_WAIT, &executor)
                .await;
            let state = this.core.replace(CoreState::Gone);
            if let CoreState::Ready(core) = state {
                if core
                    .dispose()
                    .with_timeout(DISPOSE_TIMEOUT, &executor)
                    .await
                    .is_err()
                {
                    tracing::warn!("desktop.core.disposeTimedOut");
                }
                tracing::debug!("desktop.core.disposed");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// A quit that did not come through [`shut_down`](Self::shut_down) (the platform quit the
    /// app): the same clean-up (the session saved, the store and the core disposed), within
    /// GPUI's own shutdown wait.
    fn on_quit(&self, executor: gpui::BackgroundExecutor) -> impl Future<Output = ()> + use<> {
        let quitting = if self.shutting_down.replace(true) {
            None
        } else {
            let core = match self.core.replace(CoreState::Gone) {
                CoreState::Ready(core) => Some(core),
                CoreState::Starting | CoreState::Gone => None,
            };
            Some((self.store.flush_session(), Arc::clone(&self.store), core))
        };
        async move {
            let Some((flush, store, core)) = quitting else {
                return;
            };
            if flush
                .with_timeout(SESSION_FLUSH_WAIT, &executor)
                .await
                .is_err()
            {
                tracing::warn!("desktop.session.saveTimedOut");
            }
            store.dispose();
            if let Some(core) = core {
                core.dispose().await;
            }
        }
    }
}

/// How [`run`] ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunOutcome {
    /// The process's exit code.
    pub code: ExitCode,
    /// The window could not be opened (no GPU adapter could render it); the binary then tries
    /// once more with the inherited drivers ([`crate::gpu_env::relaunch_fallback`]).
    pub window_failed: bool,
}

/// Runs the app until its window closes (or, with `--smoke-test`, until the first frame; with
/// `--dump-a11y`, until the accessibility tree is written).
pub fn run(options: &LaunchOptions) -> RunOutcome {
    let smoke_test = options.smoke_test;
    let dump_a11y = options.dump_a11y.clone();
    let wants_dump = dump_a11y.is_some();
    let launch = options.launch_dirs();
    let launched = launch.len();
    let memory = options.memory.clone();
    let session = options.session_enabled();
    let motion = crate::motion::MotionSource::from_env(options.reduce_motion);
    let drawn = Arc::new(AtomicBool::new(false));
    let drawn_in_app = Arc::clone(&drawn);
    let dumped = Arc::new(AtomicBool::new(false));
    let dumped_in_app = Arc::clone(&dumped);
    let failed = Arc::new(AtomicBool::new(false));
    let failed_in_app = Arc::clone(&failed);
    gpui_platform::application()
        .with_assets(Assets::new().with_fallback(gpui_kit_assets::Assets))
        .run(move |cx| {
            let spawn = background_spawner(cx);
            let (host, requests) = DesktopHost::new(launch, cx.background_executor().clone());
            let bridge = RepoBridge::new(host);
            // The diff pane's pictures of a changed image read the working copy through the
            // OS port (Rust addition).
            bridge.set_worktree_files(Arc::new(gitaverse_adapter_os::OsFileSystem::new()));
            // Opening the home folder as a folder without git asks first (Rust addition).
            if let Some(home) = std::env::home_dir() {
                bridge.set_home_dir(home.to_string_lossy());
            }
            if let Some(limit) = memory.history_limit {
                bridge.set_initial_limit(limit);
            }
            let store = AppStore::new(StoreDeps {
                clock: Arc::new(gitaverse_adapter_os::SystemClock::new()),
                bridge: Some(Arc::new(bridge.clone())),
                spawn: spawn.clone(),
            });
            // Reopening where you left off (F-020): off for the smoke test, the accessibility
            // dump, memory runs and GITAVERSE_NO_RESTORE=1.
            store.set_session_options(SessionOptions {
                restore: session,
                save: session,
            });
            // "What's new" after an update (F-148): the release notes built into this binary,
            // without the notes for other systems; the session options above also turn its
            // automatic check off.
            let build = crate::build_info::current();
            store.set_release_notes(Arc::new(crate::build_info::release_notes()), build);
            // The saved bounds and layout, read before the window opens (it cannot move once
            // open) so the first frame has the saved theme and panels.
            let saved = if session {
                let options = core_options(spawn.clone());
                cx.foreground_executor()
                    .block_with_timeout(PEEK_WAIT, peek_session_window(&options))
                    .ok()
                    .flatten()
            } else {
                None
            };
            let geometry = saved.as_ref().and_then(|(geometry, _)| geometry.clone());
            if let Some((_, layout)) = &saved {
                store.preload_layout(layout);
            }
            if let Some(g) = &geometry {
                store.set_window_geometry(g.clone());
            }
            init(cx, store.state().theme);
            // Reduced motion: GITAVERSE_REDUCE_MOTION, else the system (the window asks).
            crate::motion::set_motion_source(cx, motion);
            serve_host_requests(requests, cx).detach();
            let life = Lifecycle::start(Arc::clone(&store), bridge, core_options(spawn), cx);

            // TS `window-all-closed` then `before-quit`: the last window closing quits, after
            // the core is disposed.
            let closed = Rc::clone(&life);
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty() {
                    closed.shut_down(cx);
                }
            })
            .detach();
            let quit = Rc::clone(&life);
            cx.on_action(move |_: &Quit, cx| quit.shut_down(cx));
            let quitting = Rc::clone(&life);
            cx.on_app_quit(move |cx| quitting.on_quit(cx.background_executor().clone()))
                .detach();

            // Imagination's file access: the OS port (atomic writes, retries, long paths).
            let files = Arc::new(PortImaginationFs::new(Arc::new(
                gitaverse_adapter_os::OsFileSystem::new(),
            )));
            let dump_store = Arc::clone(&store);
            // The window's root view, for the dump's window steps.
            let desktop: Rc<RefCell<Option<gpui::WeakEntity<DesktopWindow>>>> =
                Rc::new(RefCell::new(None));
            let desktop_in_window = Rc::clone(&desktop);
            let first_frame = Rc::clone(&life);
            let drawn = Arc::clone(&drawn_in_app);
            let (window_bounds, display_id) = match &geometry {
                Some(g) => {
                    let screens = cx.displays();
                    let displays: Vec<DisplayInfo> = screens
                        .iter()
                        .map(|d| DisplayInfo {
                            uuid: d.uuid().ok().map(|u| u.to_string()),
                            bounds: d.bounds(),
                        })
                        .collect();
                    let primary = cx.primary_display().map(|d| d.bounds());
                    let (bounds, index) = restore_bounds(Some(g), &displays, primary);
                    (bounds, index.and_then(|i| screens.get(i)).map(|d| d.id()))
                }
                None => (
                    WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)),
                        cx,
                    )),
                    None,
                ),
            };
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    display_id,
                    window_min_size: Some(size(px(WINDOW_MIN_SIZE.0), px(WINDOW_MIN_SIZE.1))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(SharedString::from(TITLE)),
                        ..TitlebarOptions::default()
                    }),
                    app_id: Some(APP_ID.to_owned()),
                    icon: window_icon(),
                    ..WindowOptions::default()
                },
                move |window, cx| {
                    let handle = cx.new(|cx| StoreHandle::new(store, cx));
                    if smoke_test {
                        window.on_next_frame(move |_, cx| {
                            drawn.store(true, Ordering::SeqCst);
                            first_frame.shut_down(cx);
                        });
                    }
                    let view = cx.new(|cx| DesktopWindow::new(handle, files, window, cx));
                    *desktop_in_window.borrow_mut() = Some(view.downgrade());
                    cx.new(|cx| gpui_component::Root::new(view, window, cx))
                },
            );
            let handle = match opened {
                Ok(handle) => handle,
                Err(error) => {
                    tracing::error!(error = %error, "desktop.window.openFailed");
                    failed_in_app.store(true, Ordering::SeqCst);
                    life.shut_down(cx);
                    return;
                }
            };
            cx.activate(true);
            crate::memory_script::start(
                &memory,
                launched,
                Arc::clone(&dump_store),
                cx.background_executor(),
            );
            if let Some(path) = dump_a11y {
                let done = Rc::clone(&life);
                let written = Arc::clone(&dumped_in_app);
                cx.spawn(async move |cx| {
                    // Wait for an assistive technology (the AT-SPI job's own bus) to ask.
                    for _ in 0..A11Y_POLLS {
                        let active = handle
                            .update(cx, |_, window, _| window.is_a11y_active())
                            .unwrap_or(false);
                        if active {
                            break;
                        }
                        cx.background_executor().timer(A11Y_POLL).await;
                    }
                    cx.background_executor().timer(A11Y_SETTLE).await;
                    // Each screen of the dump: the store action, the next frames, the tree.
                    let mut trees = Vec::new();
                    for (i, screen) in crate::a11y_dump::SCREENS.iter().enumerate() {
                        if i > 0 {
                            cx.update(|_| (screen.show)(&dump_store));
                            if let Some(step) = crate::a11y_dump::window_step(screen.name) {
                                // Let the store's change reach the window first.
                                cx.background_executor().timer(A11Y_STEP).await;
                                let view = desktop.borrow().clone();
                                if let Some(view) = view {
                                    let _ = handle.update(cx, |_, window, cx| {
                                        view.update(cx, |desktop, cx| step(desktop, window, cx))
                                    });
                                }
                            }
                            cx.background_executor().timer(A11Y_STEP).await;
                        }
                        let tree = handle
                            .update(cx, |_, window, _| window.debug_a11y_tree_json())
                            .ok()
                            .flatten();
                        let Some(tree) = tree else {
                            trees.clear();
                            break;
                        };
                        trees.push((screen.name, tree));
                    }
                    if trees.is_empty() {
                        tracing::error!("desktop.a11y.inactive");
                    } else {
                        let json = crate::a11y_dump::document(&trees);
                        match std::fs::write(&path, json) {
                            Ok(()) => {
                                written.store(true, Ordering::SeqCst);
                                tracing::info!("desktop.a11y.dumped");
                            }
                            Err(error) => {
                                tracing::error!(error = %error, "desktop.a11y.dumpFailed");
                            }
                        }
                    }
                    cx.update(|cx| done.shut_down(cx));
                })
                .detach();
            }
            if smoke_test {
                let late = Rc::clone(&life);
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(SMOKE_TIMEOUT).await;
                    cx.update(|cx| late.shut_down(cx));
                })
                .detach();
            }
        });
    let code = if (smoke_test && !drawn.load(Ordering::SeqCst))
        || (wants_dump && !dumped.load(Ordering::SeqCst))
    {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    };
    RunOutcome {
        code,
        window_failed: failed.load(Ordering::SeqCst),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{DESKTOP_CACHE_BYTES, core_options, window_icon};

    #[test]
    fn the_core_gets_the_desktop_cache_budget() {
        let options = core_options(Arc::new(|_| {}));
        assert_eq!(options.limits.cache_bytes, Some(DESKTOP_CACHE_BYTES));
        assert_eq!(DESKTOP_CACHE_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn the_window_icon_decodes_to_64_px_with_transparency() {
        let icon = window_icon().expect("the embedded icon decodes");
        assert_eq!(icon.dimensions(), (64, 64));
        // The corners are transparent: the icon has no black square behind the logo.
        assert_eq!(icon.get_pixel(0, 0).0[3], 0);
        assert!(icon.pixels().any(|px| px.0[3] == 255));
    }
}
