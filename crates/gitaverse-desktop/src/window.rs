//! The window's root view (TS `App.tsx`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gitaverse_ui_architecture::ArchitectureView;
use gitaverse_ui_diff::{AnalysisPane, DiffView, MergeTool};
use gitaverse_ui_graph::Universe;
use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::storage::Library;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::imagination::{
    BridgeImaginationGit, BridgeImaginationPrefs, ImaginationFs, ImaginationGit, ImaginationPrefs,
    MemoryImaginationFs, MemoryImaginationGit, MemoryImaginationPrefs,
};
use gitaverse_ui_model::keyboard::ACTIVATES_ON_ENTER;
use gitaverse_ui_model::{
    AppStore, BottomPane, ImaginationGitState, Tab, TabKind, WindowGeometry, WindowMode, handle_key,
};
use gitaverse_ui_overlays::Overlays;
use gitaverse_ui_overlays::keys::key_input;
use gitaverse_ui_panels::{
    FolderHomeView, LeftPanel, PanelClock, RebaseBanner, RightPanel, StatusBar, TitleBar, Toolbar,
};
use gitaverse_ui_theme::metrics::{font, layout};
use gitaverse_ui_theme::widgets::{SplitPane, Starfield};
use gitaverse_ui_theme::{StoreHandle, fonts, set_theme, theme};
use gpui::{
    AnyView, App, AppContext as _, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowBounds, canvas, deferred,
    div, prelude::FluentBuilder as _,
};

use crate::keys::FocusFilter;
use crate::tz::local_utc_offset_minutes;

/// The key context of the window's root (the context of [`crate::keys::bind_keys`]).
pub const KEY_CONTEXT: &str = "Gitaverse";

/// Above every overlay (dialogs and menus are deferred too).
const DROP_LAYER_PRIORITY: usize = 1_000;

/// The folder the demo repository's sketchbook pretends to live in (in memory only).
pub(crate) const DEMO_IMAGINATION_ROOT: &str = "/gitaverse-demo";

/// The key context of GPUI Kit's text fields: focus inside one means the user is typing (TS
/// `isTyping`: an `INPUT`, `TEXTAREA` or `SELECT` has focus).
const INPUT_CONTEXT: &str = "Input";

/// The root view (TS `App`): title bar, toolbar, banner, the left panel | main column | right
/// panel row, status bar and overlays, over the window's store.
///
/// Like `App.tsx` it applies the state's theme to the window (TS `data-theme`), sends every key
/// press that reaches it to the keyboard map (TS `window.addEventListener('keydown')`), closes
/// menus on a click anywhere (TS `onClick={store.closeMenus}`), opens folders dropped on the
/// window (TS `onDrop`), collapses the left panel on narrow windows and starts the store (TS
/// `store.start()`: the recent list, then the folders named on the command line).
///
/// Rust additions: a repository or folder tab shows its Architecture (F-197) in place of the
/// banner, the panels and the graph (or the folder home) while the state says so, with the
/// toolbar and the status bar kept; and the window follows the system's reduced-motion setting
/// (read when it is created and whenever it becomes active; [`crate::system_reduce_motion`]),
/// which it gives to GPUI's own animations and to the store ([`Self::apply_reduce_motion`]).
pub struct DesktopWindow {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    title: Entity<TitleBar>,
    toolbar: Entity<Toolbar>,
    banner: Entity<RebaseBanner>,
    left: Entity<LeftPanel>,
    right: Entity<RightPanel>,
    universe: Entity<Universe>,
    diff: Entity<DiffView>,
    /// The bottom pane's tabs: the diff and the analysis boards (ADR-0007).
    analysis: Entity<AnalysisPane>,
    merge: Entity<MergeTool>,
    status: Entity<StatusBar>,
    /// A folder tab's home (a folder without git), in place of the panels and the graph.
    folder_home: Entity<FolderHomeView>,
    /// Architecture, in place of the panels and the graph (or the folder home) while the
    /// active tab shows it (F-197).
    architecture: Entity<ArchitectureView>,
    /// The focus of the area that holds Architecture: it takes the focus when Architecture
    /// appears, and Tab goes on into the view from there.
    arch_focus: FocusHandle,
    /// The tab whose Architecture was shown the last time the store changed.
    arch_shown: Option<String>,
    /// The last reduced-motion answer applied to GPUI and the store.
    reduce_motion: Option<bool>,
    /// Reads the reduced-motion setting (the window became active).
    motion_read: Option<Task<()>>,
    overlays: Entity<Overlays>,
    /// The main column's height in the last frame (the graph's 62 % cap).
    main_height: Rc<Cell<Option<Pixels>>>,
    /// Imagination's file access for real repositories (the OS port, injected by the app).
    files: Arc<dyn ImaginationFs>,
    /// The demo repository's sketchbook, in memory; made when its tab first opens.
    demo_files: Option<MemoryImaginationFs>,
    /// The demo sketchbook's made-up git history, in memory.
    demo_git: Option<MemoryImaginationGit>,
    /// Imagination's settings (pressure curve, puck, brush presets) when there is no core to
    /// keep them (`ui.imagination` otherwise); shared by the window's Imagination tabs.
    memory_prefs: MemoryImaginationPrefs,
    /// The open Imagination tabs' views, by tab id. A view is made when its tab is first shown
    /// and dropped (saving its edits) when the tab closes; without an Imagination tab this is
    /// empty and costs nothing.
    imagination: HashMap<String, Entity<ImaginationView>>,
    /// Reports each Imagination view's drawing, page and view to the store for the saved
    /// session (F-020), by tab id; dropped with the view.
    imagination_watch: HashMap<String, Subscription>,
    /// The window's last bounds while it was a normal window: the size it goes back to from
    /// maximized or full screen (some platforms report the maximized size as that).
    last_windowed: Option<Bounds<Pixels>>,
    /// The Imagination tabs whose folder had no git repository when their view was made: they
    /// get the repository's history once the folder becomes one.
    no_git_views: HashSet<String>,
    /// The active tab's id the last time the store changed (focus moves into an Imagination
    /// tab when it becomes active).
    shown_tab: Option<String>,
    /// Seeds the demo's sketchbook.
    demo_seed: Option<Task<()>>,
    _focus_lost: Subscription,
    _activation: Subscription,
    _bounds: Subscription,
}

/// Milliseconds since the Unix epoch on the system clock.
fn wall_clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// "Now" for relative dates: the wall clock for a real repository, the prototype's fixed
/// `DEMO_NOW` for the demo (TS `relativeDate` always used `DEMO_NOW`; the graph does the same).
fn now_for(store: &Weak<AppStore>) -> i64 {
    match store.upgrade() {
        Some(store) if store.state().repo.is_some() => wall_clock_ms(),
        _ => DEMO_NOW,
    }
}

impl DesktopWindow {
    /// The root view over the store; it re-renders on every store change. GPUI Kit's `Root`
    /// wraps it (its text fields need that).
    ///
    /// `files` is Imagination's file access for real repositories (`gitaverse-ui-repo`'s
    /// `PortImaginationFs` over the OS adapter in the app); the demo's sketchbook stays in
    /// memory.
    pub fn new(
        store: Entity<StoreHandle>,
        files: Arc<dyn ImaginationFs>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // TS: `document.documentElement.dataset.theme = s.theme`.
        cx.observe_in(&store, window, |this, store, window, cx| {
            let kind = store.read(cx).state().theme;
            if theme(cx).kind != kind {
                set_theme(cx, kind);
            }
            // Architecture first: an Imagination tab that becomes active takes the focus after.
            this.sync_architecture(window, cx);
            this.sync_imagination(window, cx);
            cx.notify();
        })
        .detach();
        let app_store = Arc::clone(store.read(cx).store());
        let kind = app_store.state().theme;
        if theme(cx).kind != kind {
            set_theme(cx, kind);
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // TS: every key reached the window's listener, whatever had focus. When the focused
        // element goes away (a screen or dialog closes, a panel hides), focus comes back to
        // the window, so keys keep reaching its handler.
        let focus_lost = cx.on_focus_lost(window, |this, window, cx| {
            // On an Imagination tab focus goes back to its canvas, so its keys keep working.
            match this.active_imagination(cx) {
                Some(view) => window.focus(&view.focus_handle(cx), cx),
                None => window.focus(&this.focus, cx),
            }
        });
        // The safety net of live updates: focus coming back checks the repository for changes
        // the watcher missed, and the slow poll runs only while the window has focus.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            let store = this.store(cx);
            store.set_window_active(active);
            // The system's reduced motion may have changed while the window was behind.
            if active {
                this.read_reduce_motion(cx);
            }
            // A folder tab reads its folder again: new drawings, or a `.git` made outside.
            if active && store.state().active_folder().is_some() {
                store.spawn(store.refresh_folder_home());
            }
        });

        // The window's bounds go into the saved session (F-020).
        let bounds = cx.observe_window_bounds(window, |this, window, cx| {
            this.note_geometry(window, cx);
        });

        let right = cx.new(|cx| RightPanel::new(store.clone(), window, cx));
        let weak = Arc::downgrade(&app_store);
        let offset = local_utc_offset_minutes(wall_clock_ms());
        right.update(cx, |right, cx| {
            right.set_clock(PanelClock::new(move || now_for(&weak), offset), cx);
        });
        let diff = cx.new(|cx| DiffView::new(store.clone(), cx));
        // A changed drawing shows as pictures in the diff pane, drawn by Imagination.
        diff.update(cx, |diff, _| {
            diff.set_drawing_renderer(Arc::new(
                gitaverse_ui_imagination::export::ThumbnailRenderer,
            ));
        });
        let analysis = {
            let (store, diff) = (store.clone(), diff.clone());
            cx.new(|cx| AnalysisPane::new(store, diff, cx))
        };
        let view = Self {
            title: cx.new(|cx| TitleBar::new(store.clone(), cx)),
            toolbar: cx.new(|cx| Toolbar::new(store.clone(), cx)),
            banner: cx.new(|cx| RebaseBanner::new(store.clone(), cx)),
            left: cx.new(|cx| LeftPanel::new(store.clone(), window, cx)),
            right,
            universe: cx.new(|cx| Universe::new(store.clone(), window, cx)),
            diff,
            analysis,
            merge: cx.new(|cx| MergeTool::new(store.clone(), cx)),
            status: cx.new(|cx| StatusBar::new(store.clone(), cx)),
            folder_home: cx.new(|cx| FolderHomeView::new(store.clone(), cx)),
            architecture: cx.new(|cx| ArchitectureView::new(store.clone(), window, cx)),
            arch_focus: cx.focus_handle(),
            arch_shown: None,
            reduce_motion: None,
            motion_read: None,
            overlays: cx.new(|cx| Overlays::new(&store, window, cx)),
            store,
            focus,
            main_height: Rc::new(Cell::new(None)),
            files,
            demo_files: None,
            demo_git: None,
            memory_prefs: MemoryImaginationPrefs::new(),
            imagination: HashMap::new(),
            imagination_watch: HashMap::new(),
            last_windowed: None,
            no_git_views: HashSet::new(),
            shown_tab: None,
            demo_seed: None,
            _focus_lost: focus_lost,
            _activation: activation,
            _bounds: bounds,
        };

        // TS `App` effect: collapse the left panel on narrow windows, then start the store.
        if window.viewport_size().width < layout::COLLAPSE_LEFT_BELOW {
            app_store.update(|s| std::mem::replace(&mut s.left_open, false));
        }
        app_store.spawn(app_store.start());
        app_store.set_window_active(window.is_window_active());
        let mut view = view;
        view.note_geometry(window, cx);
        view.read_reduce_motion(cx);
        view.sync_architecture(window, cx);
        view.sync_imagination(window, cx);
        view
    }

    /// Asks whether to reduce motion ([`crate::motion`]) and applies the answer when it comes.
    fn read_reduce_motion(&mut self, cx: &mut Context<'_, Self>) {
        let answer = crate::motion::reduce_motion_setting(cx);
        self.motion_read = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.apply_reduce_motion(answer, cx));
        }));
    }

    /// Applies an answer to "reduce motion?": `Some(on)` that differs from the last one sets
    /// GPUI's switch (its own animations then render their end state) and the store's
    /// (Architecture's view model); the same answer again, or `None` (the system cannot tell),
    /// changes nothing.
    pub fn apply_reduce_motion(&mut self, answer: Option<bool>, cx: &mut Context<'_, Self>) {
        let Some(on) = answer else {
            return;
        };
        if self.reduce_motion == Some(on) {
            return;
        }
        self.reduce_motion = Some(on);
        cx.set_reduce_motion(on);
        self.store(cx).set_reduce_motion(on);
    }

    /// Moves the focus into Architecture when the active tab starts showing it, and back to the
    /// window when it stops.
    fn sync_architecture(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let s = self.store.read(cx).state();
        let shown = s
            .architecture_shown()
            .then(|| s.active_tab().map(|t| t.id.clone()))
            .flatten();
        if shown == self.arch_shown {
            return;
        }
        let was = std::mem::replace(&mut self.arch_shown, shown);
        if self.arch_shown.is_some() {
            window.focus(&self.arch_focus, cx);
        } else if was.is_some() {
            window.focus(&self.focus, cx);
        }
    }

    /// Tells the store where the window is, for the saved session (F-020): its normal-window
    /// bounds (the last ones seen while it was a normal window, as some platforms report the
    /// maximized size instead), whether it is maximized or full screen, and its screen.
    fn note_geometry(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let store = self.store(cx);
        let reported = window.window_bounds();
        let (mode, bounds) = match reported {
            WindowBounds::Windowed(b) => {
                self.last_windowed = Some(b);
                (WindowMode::Windowed, Some(b))
            }
            WindowBounds::Maximized(b) => (WindowMode::Maximized, self.last_windowed.or(Some(b))),
            WindowBounds::Fullscreen(b) => (WindowMode::Fullscreen, self.last_windowed.or(Some(b))),
        };
        // Opened maximized from a saved session: keep the saved normal size until the window
        // is a normal window once.
        let previous = store.window_geometry();
        let (x, y, width, height) = match (self.last_windowed, previous, bounds) {
            (None, Some(p), _) if mode != WindowMode::Windowed => (p.x, p.y, p.width, p.height),
            (_, _, Some(b)) => (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ),
            (_, _, None) => return,
        };
        let display = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string());
        store.set_window_geometry(WindowGeometry {
            x,
            y,
            width,
            height,
            mode,
            display,
        });
    }

    /// Reports `view`'s drawing, page and view to the store whenever it changes (F-020).
    fn watch_imagination(
        &mut self,
        tab_id: &str,
        view: &Entity<ImaginationView>,
        cx: &mut Context<'_, Self>,
    ) {
        let id = tab_id.to_owned();
        let watch = cx.observe(view, move |this, view, cx| {
            let state = view.read(cx).session_state();
            this.store(cx).note_tab_view(&id, state);
        });
        self.imagination_watch.insert(tab_id.to_owned(), watch);
    }

    /// Keeps one Imagination view per open Imagination tab: makes the active tab's view when
    /// it is first shown, focuses it when its tab becomes active, and drops the views of
    /// closed tabs (each saves its unsaved edits as it goes).
    fn sync_imagination(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let s = self.store.read(cx).state();
        if !self.imagination.is_empty() {
            let closed: Vec<String> = self
                .imagination
                .keys()
                .filter(|id| !s.tabs.iter().any(|t| &t.id == *id))
                .cloned()
                .collect();
            for id in &closed {
                self.imagination.remove(id);
                self.imagination_watch.remove(id);
                // A closed tab's view is not reopened with it.
                self.store(cx).forget_tab_view(id);
            }
            self.no_git_views
                .retain(|id| self.imagination.contains_key(id));
        }
        // A folder that became a repository (initialised): its sketchbook gets the history.
        if !self.no_git_views.is_empty() {
            let bridge = self.store(cx).bridge();
            let became: Vec<(String, String)> = s
                .tabs
                .iter()
                .filter(|t| self.no_git_views.contains(&t.id) && s.imagination_git(t).has_git())
                .filter_map(|t| Some((t.id.clone(), t.path.clone()?)))
                .collect();
            for (id, path) in became {
                self.no_git_views.remove(&id);
                if let (Some(bridge), Some(view)) = (bridge.clone(), self.imagination.get(&id)) {
                    let git = Arc::new(BridgeImaginationGit::new(bridge, &path));
                    view.update(cx, |view, cx| view.attach_git(git, cx));
                }
            }
        }
        let active = s.active_tab().cloned();
        let became_active = active.as_ref().map(|t| &t.id) != self.shown_tab.as_ref();
        self.shown_tab = active.as_ref().map(|t| t.id.clone());
        let Some(tab) = active.filter(|t| t.kind == TabKind::Imagination) else {
            return;
        };
        let view = if let Some(view) = self.imagination.get(&tab.id) {
            view.clone()
        } else {
            let view = self.make_imagination(&tab, window, cx);
            // A reopened tab shows its drawing, page and view again (F-020).
            if let Some(saved) = self.store(cx).tab_view(&tab.id) {
                view.update(cx, |view, cx| view.restore_session(saved, window, cx));
            }
            self.watch_imagination(&tab.id, &view, cx);
            self.imagination.insert(tab.id.clone(), view.clone());
            view
        };
        if became_active {
            window.focus(&view.focus_handle(cx), cx);
        }
        // "Open in Imagination" from the diff pane: the drawing it names.
        if s.imagination_open.is_some()
            && let Some(path) = self.store(cx).take_imagination_open()
        {
            view.update(cx, |view, cx| {
                view.open_repo_path(&path, window, cx);
            });
        }
    }

    /// The Imagination view of the Imagination tab `tab`: its repository's or folder's (the
    /// demo's when it has no path). A folder without git gets no history and offers to
    /// initialise it instead.
    fn make_imagination(
        &mut self,
        tab: &Tab,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Entity<ImaginationView> {
        let path = tab.path.as_deref();
        let no_git = match self.store(cx).state().imagination_git(tab) {
            ImaginationGitState::NoGit { folder } => Some(folder),
            ImaginationGitState::Repository => None,
        };
        // The settings that follow the user: the core's `ui.imagination`, or the window's
        // memory without a core.
        let prefs: Arc<dyn ImaginationPrefs> = match self.store(cx).bridge() {
            Some(bridge) => Arc::new(BridgeImaginationPrefs::new(bridge)),
            None => Arc::new(self.memory_prefs.clone()),
        };
        let Some(path) = path else {
            let demo = self.demo_files.get_or_insert_with(MemoryImaginationFs::new);
            let library = Library::new(DEMO_IMAGINATION_ROOT, Arc::new(demo.clone()));
            // The demo's made-up history of its drawings, in memory.
            let git = self
                .demo_git
                .get_or_insert_with(|| {
                    let git = MemoryImaginationGit::new();
                    gitaverse_ui_imagination::demo::seed_history(&git);
                    git
                })
                .clone();
            let exports = Arc::clone(&self.files);
            let view = cx.new(|cx| {
                ImaginationView::with_library(
                    library.clone(),
                    std::path::Path::new(DEMO_IMAGINATION_ROOT),
                    window,
                    cx,
                )
                .with_git(Arc::new(git), cx)
                .with_prefs(prefs, cx)
                // The demo's sketchbook is in memory; what it exports goes to disk.
                .with_export_fs(exports)
            });
            // The demo's drawings, once per window, made off the foreground thread.
            if self.demo_seed.is_none() {
                let weak = view.downgrade();
                self.demo_seed = Some(cx.spawn(async move |_, cx| {
                    let seeded = cx
                        .background_spawn(async move {
                            gitaverse_ui_imagination::demo::seed(&library).await
                        })
                        .await;
                    if let Err(e) = seeded {
                        tracing::warn!(error = %e, "desktop.imagination.demoSeedFailed");
                    }
                    let _ = weak.update(cx, ImaginationView::refresh);
                }));
            }
            return view;
        };
        let root = PathBuf::from(path);
        let files = Arc::clone(&self.files);
        if let Some(folder) = no_git {
            self.no_git_views.insert(tab.id.clone());
            let store = Arc::downgrade(&self.store(cx));
            return cx.new(|cx| {
                ImaginationView::new(&root, files, window, cx)
                    .with_prefs(prefs, cx)
                    .without_git(move |_, _| {
                        if let Some(store) = store.upgrade() {
                            store.open_init(folder.clone());
                        }
                    })
            });
        }
        let git = self.store(cx).bridge().map(|bridge| {
            Arc::new(BridgeImaginationGit::new(bridge, path)) as Arc<dyn ImaginationGit>
        });
        cx.new(|cx| {
            let view = ImaginationView::new(&root, files, window, cx).with_prefs(prefs, cx);
            match git {
                Some(git) => view.with_git(git, cx),
                None => view,
            }
        })
    }

    /// The active tab's Imagination view, if it is an Imagination tab.
    fn active_imagination(&self, cx: &App) -> Option<Entity<ImaginationView>> {
        let s = self.store.read(cx).state();
        let tab = s.active_tab().filter(|t| t.kind == TabKind::Imagination)?;
        self.imagination.get(&tab.id).cloned()
    }

    /// Opens the first drawing of the active Imagination tab in its editor (the accessibility
    /// dump's editor screen).
    pub fn open_first_drawing(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(view) = self.active_imagination(cx) {
            view.update(cx, |view, cx| {
                let first = view.catalog().all().next().cloned();
                if let Some(first) = first {
                    view.open(&first, window, cx);
                }
            });
        }
    }

    /// Opens the drawing whose `drawing.json` is the repository-relative `path` in the active
    /// Imagination tab (the accessibility dump's editor screen).
    pub fn open_drawing_at(&mut self, path: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(view) = self.active_imagination(cx) {
            view.update(cx, |view, cx| {
                view.open_repo_path(path, window, cx);
            });
        }
    }

    /// Runs `f` on the active Imagination tab's view (the accessibility dump's steps).
    pub fn with_imagination(
        &mut self,
        cx: &mut Context<'_, Self>,
        f: impl FnOnce(&mut ImaginationView, &mut Context<'_, ImaginationView>),
    ) {
        if let Some(view) = self.active_imagination(cx) {
            view.update(cx, f);
        }
    }

    /// The Imagination view of an open Imagination tab.
    pub fn imagination_view(&self, tab_id: &str) -> Option<&Entity<ImaginationView>> {
        self.imagination.get(tab_id)
    }

    /// How many Imagination views the window holds (one per Imagination tab shown so far).
    pub fn imagination_views(&self) -> usize {
        self.imagination.len()
    }

    /// The store the window shows.
    pub fn store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// The left panel (branches and references).
    pub fn left_panel(&self) -> &Entity<LeftPanel> {
        &self.left
    }

    /// The right panel (details, working changes, pull request).
    pub fn right_panel(&self) -> &Entity<RightPanel> {
        &self.right
    }

    /// The commit graph.
    pub fn universe(&self) -> &Entity<Universe> {
        &self.universe
    }

    /// The diff view of the bottom pane.
    pub fn diff_view(&self) -> &Entity<DiffView> {
        &self.diff
    }

    /// The bottom pane with the analysis tabs.
    pub fn analysis_pane(&self) -> &Entity<AnalysisPane> {
        &self.analysis
    }

    /// The Architecture view (shown in place of a tab's usual content, F-197).
    pub fn architecture_view(&self) -> &Entity<ArchitectureView> {
        &self.architecture
    }

    /// Whether the area that holds Architecture has the focus (or something inside it).
    pub fn architecture_focused(&self, window: &Window, cx: &App) -> bool {
        self.arch_focus.contains_focused(window, cx)
    }

    /// The overlays (screens, menus, palette, dialogs, toasts).
    pub fn overlays(&self) -> &Entity<Overlays> {
        &self.overlays
    }

    /// A key press that reached the window (TS `handleKey(store, e)` from the window listener):
    /// the overlays and the diff view stop the keys they handle themselves, so each key is
    /// handled once.
    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let contexts = window.context_stack();
        let typing = contexts.iter().any(|c| c.contains(INPUT_CONTEXT));
        let mut input = key_input(&event.keystroke, typing);
        // A focused lane row acts on Enter itself: the window's Enter does not commit then.
        input.on_control = contexts.iter().any(|c| c.contains(ACTIVATES_ON_ENTER));
        let store = self.store(cx);
        let outcome = handle_key(&store, &input);
        if outcome.blur {
            // TS `target.blur()`: focus goes back to the window.
            window.focus(&self.focus, cx);
        }
        if outcome.prevent_default || outcome.blur {
            cx.stop_propagation();
        }
    }

    /// Ctrl+Alt+F: the branch filter of the left panel, shown first if it was hidden (focus
    /// set before the panel's next render is kept and lands once the field is drawn). While
    /// Architecture is shown it does nothing, like the other repository keys: the filter is
    /// not drawn, and opening the left panel would open Architecture's outline.
    fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.store.read(cx).state().architecture_shown() {
            return;
        }
        self.store(cx)
            .update(|s| !std::mem::replace(&mut s.left_open, true));
        self.left
            .update(cx, |left, cx| left.focus_filter(window, cx));
    }
}

impl Focusable for DesktopWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DesktopWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = self.store(cx);
        let t = *theme(cx);
        // A start or loading tab shows its screen over everything below the title bar (opaque,
        // `gitaverse-ui-overlays`). What it covers is not drawn, so Tab goes from the title bar
        // straight into the screen instead of through invisible stops (TS kept them in the DOM
        // order behind the screen).
        let covered = matches!(
            s.active_tab().map(|tab| tab.kind),
            Some(TabKind::Start | TabKind::Loading)
        );
        // An Imagination tab shows its sketchbook below the title bar instead of the
        // repository's toolbar, panels and status bar.
        let sketch = s
            .active_tab()
            .filter(|tab| tab.kind == TabKind::Imagination)
            .and_then(|tab| self.imagination.get(&tab.id).cloned());

        // TS: the merge tool while a rebase is stopped and `bottom` is `merge`, else the diff.
        let bottom: Option<AnyView> = match s.bottom {
            BottomPane::Merge => s.rebase.is_some().then(|| self.merge.clone().into()),
            BottomPane::Diff => Some(self.analysis.clone().into()),
        };
        // The column's height, for the graph's 62 % cap (TS `.graph-area { max-height: 62% }`
        // of `.main`; the graph's header is outside that share). Measured while painting; a
        // change reaches the graph after this frame, which then asks for the next.
        let measured = Rc::clone(&self.main_height);
        let universe = self.universe.downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                let height = bounds.size.height;
                if measured.get() != Some(height) {
                    measured.set(Some(height));
                    let universe = universe.clone();
                    cx.defer(move |cx| {
                        let _ = universe.update(cx, |u, cx| u.set_column_height(height, cx));
                    });
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let main = div()
            .id("main")
            .debug_selector(|| "main".to_owned())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(measure)
            .child(self.universe.clone())
            .child(
                div()
                    .id("bottom")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .children(bottom),
            );
        let mut workspace = SplitPane::new("workspace", main);
        if s.left_open {
            workspace = workspace.start(self.left.clone(), layout::LEFT_PANEL);
        }
        if s.right_open {
            workspace = workspace.end(self.right.clone(), layout::RIGHT_PANEL);
        }

        let is_sketch = s
            .active_tab()
            .is_some_and(|tab| tab.kind == TabKind::Imagination);
        // A folder without git: its home in place of the panels and the graph.
        let is_folder = s
            .active_tab()
            .is_some_and(|tab| tab.kind == TabKind::Folder);
        // Architecture (F-197) in place of either, on a repository or folder tab.
        let arch = !covered && !is_sketch && s.architecture_shown();
        let close_menus = Arc::clone(&store);
        // Folders dragged from the file manager (TS `onDragOver`/`onDrop` on the window). The
        // screens and dialogs block the pointer for what lies under them, so while something
        // is dragged a transparent layer above everything takes the drop; it does not block
        // the pointer, so the graph's lane drops still reach the lanes.
        let drop_layer = (store.has_bridge() && cx.has_active_drag()).then(|| {
            deferred(
                div()
                    .id("drop-folders")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .can_drop(|dragged, _, _| dragged.is::<ExternalPaths>())
                    .on_drop(move |paths: &ExternalPaths, _, _| {
                        let paths = paths
                            .paths()
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect();
                        store.spawn(store.open_dropped(paths));
                    }),
            )
            .with_priority(DROP_LAYER_PRIORITY)
        });
        div()
            .id("app")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .role(Role::Application)
            .aria_label("Gitaverse")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(fonts::SANS)
            .text_size(font::BODY)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::focus_filter))
            .on_click(move |_, _, _| close_menus.close_menus())
            .child(Starfield::new())
            .child(self.title.clone())
            .when_some(sketch.filter(|_| !covered), |root, view| {
                root.child(div().id("imagination-tab").flex_1().min_h_0().child(view))
            })
            .when(arch, |root| {
                root.child(self.toolbar.clone())
                    .child(
                        div()
                            .id("architecture-tab")
                            .debug_selector(|| "architecture-tab".to_owned())
                            .track_focus(&self.arch_focus)
                            .flex_1()
                            .min_h_0()
                            .child(self.architecture.clone()),
                    )
                    .child(self.status.clone())
            })
            .when(is_folder && !arch, |root| {
                root.child(self.toolbar.clone())
                    .child(
                        div()
                            .id("folder-tab")
                            .flex_1()
                            .min_h_0()
                            .child(self.folder_home.clone()),
                    )
                    .child(self.status.clone())
            })
            .when(!covered && !is_sketch && !is_folder && !arch, |root| {
                root.child(self.toolbar.clone())
                    .child(self.banner.clone())
                    .child(div().flex_1().min_h_0().child(workspace))
                    .child(self.status.clone())
            })
            .child(self.overlays.clone())
            .children(drop_layer)
    }
}
