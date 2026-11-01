//! The window's root view (TS `App.tsx`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gitaverse_ui_diff::{AnalysisPane, DiffView, MergeTool};
use gitaverse_ui_graph::Universe;
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::{AppStore, BottomPane, TabKind, handle_key};
use gitaverse_ui_overlays::Overlays;
use gitaverse_ui_overlays::keys::key_input;
use gitaverse_ui_panels::{
    LeftPanel, PanelClock, RebaseBanner, RightPanel, StatusBar, TitleBar, Toolbar,
};
use gitaverse_ui_theme::metrics::{font, layout};
use gitaverse_ui_theme::widgets::{SplitPane, Starfield};
use gitaverse_ui_theme::{StoreHandle, fonts, set_theme, theme};
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, deferred, div,
    prelude::FluentBuilder as _,
};

use crate::keys::FocusFilter;
use crate::tz::local_utc_offset_minutes;

/// The key context of the window's root (the context of [`crate::keys::bind_keys`]).
pub const KEY_CONTEXT: &str = "Gitaverse";

/// Above every overlay (dialogs and menus are deferred too).
const DROP_LAYER_PRIORITY: usize = 1_000;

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
    overlays: Entity<Overlays>,
    /// The main column's height in the last frame (the graph's 62 % cap).
    main_height: Rc<Cell<Option<Pixels>>>,
    _focus_lost: Subscription,
    _activation: Subscription,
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
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // TS: `document.documentElement.dataset.theme = s.theme`.
        cx.observe(&store, |_, store, cx| {
            let kind = store.read(cx).state().theme;
            if theme(cx).kind != kind {
                set_theme(cx, kind);
            }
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
            window.focus(&this.focus, cx);
        });
        // The safety net of live updates: focus coming back checks the repository for changes
        // the watcher missed, and the slow poll runs only while the window has focus.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            this.store(cx).set_window_active(window.is_window_active());
        });

        let right = cx.new(|cx| RightPanel::new(store.clone(), window, cx));
        let weak = Arc::downgrade(&app_store);
        let offset = local_utc_offset_minutes(wall_clock_ms());
        right.update(cx, |right, cx| {
            right.set_clock(PanelClock::new(move || now_for(&weak), offset), cx);
        });
        let diff = cx.new(|cx| DiffView::new(store.clone(), cx));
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
            overlays: cx.new(|cx| Overlays::new(&store, window, cx)),
            store,
            focus,
            main_height: Rc::new(Cell::new(None)),
            _focus_lost: focus_lost,
            _activation: activation,
        };

        // TS `App` effect: collapse the left panel on narrow windows, then start the store.
        if window.viewport_size().width < layout::COLLAPSE_LEFT_BELOW {
            app_store.update(|s| std::mem::replace(&mut s.left_open, false));
        }
        app_store.spawn(app_store.start());
        app_store.set_window_active(window.is_window_active());
        view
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
        let typing = window
            .context_stack()
            .iter()
            .any(|c| c.contains(INPUT_CONTEXT));
        let input = key_input(&event.keystroke, typing);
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
    /// set before the panel's next render is kept and lands once the field is drawn).
    fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<'_, Self>) {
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
            .when(!covered, |root| {
                root.child(self.toolbar.clone())
                    .child(self.banner.clone())
                    .child(div().flex_1().min_h_0().child(workspace))
                    .child(self.status.clone())
            })
            .child(self.overlays.clone())
            .children(drop_layer)
    }
}
