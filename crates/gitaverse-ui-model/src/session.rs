//! The saved session (Rust addition, F-020): what Gitaverse reopens after a quit, a crash or an
//! update. Pure records; the store captures and restores them ([`AppStore::start`],
//! [`AppStore::flush_session`]) and the [`GitBridge`] saves them in the app state.
//!
//! [`AppStore::start`]: crate::AppStore::start
//! [`AppStore::flush_session`]: crate::AppStore::flush_session
//! [`GitBridge`]: crate::GitBridge

use std::collections::BTreeMap;

use crate::state::{AppState, Board, DiffMode, SelectedFile, SizeBy, ThemeKind};

/// How long after a change the session is saved, in milliseconds. The first change after a save
/// arms one timer; changes until it fires ride along, so a long drag saves about twice a second.
pub const SESSION_SAVE_DELAY_MS: u64 = 500;
/// The most tabs saved (the app state's cap).
pub const SESSION_TABS_MAX: usize = 100;

/// What a saved tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionTabKind {
    /// A repository.
    Repo,
    /// A folder without git.
    Folder,
    /// A folder's sketchbook (no path: the demo's).
    Imagination,
    /// A new tab (the start screen).
    Start,
    /// The demo repository.
    Demo,
}

/// One saved tab.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionTab {
    /// What it shows.
    pub kind: SessionTabKind,
    /// The folder it shows; `None` for start and demo tabs and the demo's sketchbook.
    pub path: Option<String>,
    /// Its alias (kept as saved; the UI does not set one yet).
    pub alias: Option<String>,
    /// A repository tab's view.
    pub repo: Option<RepoTabState>,
    /// An Imagination tab's view.
    pub imagination: Option<ImaginationTabState>,
}

impl SessionTab {
    /// A tab of `kind` at `path` without a saved view.
    pub fn new(kind: SessionTabKind, path: Option<&str>) -> Self {
        Self {
            kind,
            path: path.map(str::to_owned),
            alias: None,
            repo: None,
            imagination: None,
        }
    }
}

/// What a repository tab was showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoTabState {
    /// The selected commit; `None` for the working changes.
    pub selection: Option<String>,
    /// The selected file (its status is read again when the tab reopens).
    pub file: Option<SelectedFile>,
    /// The bottom pane's board.
    pub board: Board,
    /// The commit form's unsent summary.
    pub summary: String,
    /// The commit form's unsent description.
    pub description: String,
    /// "Amend" was ticked.
    pub amend: bool,
    /// The graph search.
    pub search: String,
}

/// What an Imagination tab was showing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImaginationTabState {
    /// The open drawing (`.imagination/[<idea>/]<name>/drawing.json`); `None` for the gallery.
    pub drawing: Option<String>,
    /// The page, 0-based.
    pub page: usize,
    /// The zoom (1.0 = 100 %); `None` fits the drawing when it opens.
    pub zoom: Option<f32>,
    /// The rotation in radians.
    pub rotation: f32,
    /// The pan in view pixels.
    pub pan: (f32, f32),
}

/// The window's layout: the theme, the panels, the diff and the graph's settings.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the state's independent layout flags, field for field"
)]
pub struct SessionLayout {
    /// The colour theme.
    pub theme: ThemeKind,
    /// The left panel is open.
    pub left_open: bool,
    /// The right panel is open.
    pub right_open: bool,
    /// The bottom pane is open.
    pub bottom_open: bool,
    /// The left panel's chosen width; `None` for the automatic one.
    pub left_width: Option<f32>,
    /// The right panel's chosen width; `None` for the automatic one.
    pub right_width: Option<f32>,
    /// The bottom pane's chosen height; `None` for the automatic one.
    pub bottom_height: Option<f32>,
    /// Unified or split diff.
    pub diff_mode: DiffMode,
    /// The diff ignores whitespace.
    pub ws: bool,
    /// Changed files show as a tree.
    pub list_tree: bool,
    /// The graph's zoom.
    pub zoom: f64,
    /// What star sizes follow.
    pub size_by: SizeBy,
    /// The left panel's sections, collapsed or not.
    pub collapsed: BTreeMap<String, bool>,
}

impl SessionLayout {
    /// The layout of `s`.
    pub fn of(s: &AppState) -> Self {
        Self {
            theme: s.theme,
            left_open: s.left_open,
            right_open: s.right_open,
            bottom_open: s.bottom_open,
            left_width: s.left_width,
            right_width: s.right_width,
            bottom_height: s.bottom_height,
            diff_mode: s.diff_mode,
            ws: s.ws,
            list_tree: s.list_tree,
            zoom: s.zoom,
            size_by: s.size_by,
            collapsed: s.collapsed.clone(),
        }
    }

    /// Puts this layout into `s`. The sections it names are set; the others keep their state
    /// (a section added since keeps its default).
    pub fn apply(&self, s: &mut AppState) {
        s.theme = self.theme;
        s.left_open = self.left_open;
        s.right_open = self.right_open;
        s.bottom_open = self.bottom_open;
        s.left_width = self.left_width;
        s.right_width = self.right_width;
        s.bottom_height = self.bottom_height;
        s.diff_mode = self.diff_mode;
        s.ws = self.ws;
        s.list_tree = self.list_tree;
        s.zoom = self.zoom;
        s.size_by = self.size_by;
        for (name, collapsed) in &self.collapsed {
            s.collapsed.insert(name.clone(), *collapsed);
        }
    }
}

impl Default for SessionLayout {
    /// The layout of a fresh window.
    fn default() -> Self {
        Self::of(&AppState::start_screen())
    }
}

/// How the window was shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WindowMode {
    /// A normal window.
    #[default]
    Windowed,
    /// Maximized.
    Maximized,
    /// Full screen.
    Fullscreen,
}

/// The window's bounds, in logical pixels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowGeometry {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// The windowed ("restore") width.
    pub width: f32,
    /// The windowed ("restore") height.
    pub height: f32,
    /// Windowed, maximized or full screen.
    pub mode: WindowMode,
    /// The screen's id, when the platform gives one.
    pub display: Option<String>,
}

/// The whole saved session.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionState {
    /// Every tab, in tab-strip order.
    pub tabs: Vec<SessionTab>,
    /// The active tab, an index into `tabs`.
    pub active: Option<usize>,
    /// The window's layout.
    pub layout: SessionLayout,
    /// The window's bounds; `None` until known.
    pub window: Option<WindowGeometry>,
}

/// Whether the store restores and saves the session (the smoke test, the accessibility dump,
/// memory runs and `GITAVERSE_NO_RESTORE=1` turn both off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionOptions {
    /// Reopen the saved session at start.
    pub restore: bool,
    /// Save the session as it changes and on quit.
    pub save: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            restore: true,
            save: true,
        }
    }
}
