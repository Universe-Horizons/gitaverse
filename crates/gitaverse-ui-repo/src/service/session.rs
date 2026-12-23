//! The saved session (Rust addition, F-020): the window's tabs, views, layout and bounds in the
//! core's app state (`appstate/tabs`, version 2, and `appstate/window`), through `appstate.get`
//! and `appstate.set`.
//!
//! The view model's records use floats and its own enums; the app state stores integers (zoom
//! in thousandths, rotation in millidegrees, pan in whole pixels) and names. The mapping clamps
//! every value into the ranges the app state accepts, so a save is never refused for a value
//! out of range.

use std::collections::HashMap;

use futures_lite::future::zip;
use gitaverse_api::methods::{AppstateGet, AppstateSet};
use gitaverse_api::{AppstateGetParams, AppstateGetResult, AppstateSetParams, TabsOp, WindowOp};
use gitaverse_application::{
    self as app, AppStateDocument, AppStateKey, BoardView, DiffModeName, ImaginationTabView,
    OpenTab, OpenTabKind, PANEL_SIZE_MAX, PANEL_SIZE_MIN, RepoTabView, SavedFile, SavedFileArea,
    SavedFileSource, SectionState, SizeByName, TabView, ThemeName, WindowLayout, path_key,
};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::{
    Board, BridgeResult, DiffMode, FileArea, FileSource, FileStatus, ImaginationTabState,
    RepoTabState, SelectedFile, SessionLayout, SessionState, SessionTab, SessionTabKind, SizeBy,
    ThemeKind, WindowGeometry, WindowMode,
};

use super::{RepoService, bridge_error};

const PATH_MAX: usize = 4096;
const SUMMARY_MAX: usize = 1024;
const DESCRIPTION_MAX: usize = 65_536;
const SEARCH_MAX: usize = 1024;
const PAGE_MAX: usize = 10_000;
const ZOOM_MILLI: (f64, f64) = (50.0, 32_000.0);
const ROTATION_MDEG_MAX: i64 = 360_000;
const PAN_MAX: f64 = 1_000_000.0;
const WINDOW_SIDE: (f64, f64) = (200.0, 100_000.0);
const DISPLAY_MAX: usize = 64;
const GRAPH_ZOOM_MILLI: (f64, f64) = (100.0, 10_000.0);
const SECTIONS_MAX: usize = 64;
const SECTION_NAME_MAX: usize = 256;

/// `s` cut to at most `max` UTF-16 units (the app state counts lengths as JavaScript does), on
/// a character boundary.
fn cut_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            break;
        }
        end = i + c.len_utf8();
    }
    s.get(..end).unwrap_or_default().to_owned()
}

/// A path the app state accepts (1 to 4096 units), else `None`.
fn path_of(p: &str) -> Option<String> {
    (!p.is_empty() && p.encode_utf16().count() <= PATH_MAX).then(|| p.to_owned())
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped into the integer's range first"
)]
fn clamp_round(v: f64, (min, max): (f64, f64)) -> i64 {
    if v.is_nan() {
        return min as i64;
    }
    v.round().clamp(min, max) as i64
}

fn to_u32(v: i64) -> u32 {
    u32::try_from(v.max(0)).unwrap_or(u32::MAX)
}

fn to_i32(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX })
}

const fn kind_of(k: SessionTabKind) -> OpenTabKind {
    match k {
        SessionTabKind::Repo => OpenTabKind::Repo,
        SessionTabKind::Folder => OpenTabKind::Folder,
        SessionTabKind::Imagination => OpenTabKind::Imagination,
        SessionTabKind::Start => OpenTabKind::Start,
        SessionTabKind::Demo => OpenTabKind::Demo,
    }
}

const fn session_kind_of(k: OpenTabKind) -> SessionTabKind {
    match k {
        OpenTabKind::Repo => SessionTabKind::Repo,
        OpenTabKind::Folder => SessionTabKind::Folder,
        OpenTabKind::Imagination => SessionTabKind::Imagination,
        OpenTabKind::Start => SessionTabKind::Start,
        OpenTabKind::Demo => SessionTabKind::Demo,
    }
}

const fn board_of(b: Board) -> BoardView {
    match b {
        Board::Diff => BoardView::Diff,
        Board::Impact => BoardView::Impact,
        Board::Ledger => BoardView::Ledger,
        Board::Tour => BoardView::Tour,
    }
}

const fn session_board_of(b: BoardView) -> Board {
    match b {
        BoardView::Diff => Board::Diff,
        BoardView::Impact => Board::Impact,
        BoardView::Ledger => Board::Ledger,
        BoardView::Tour => Board::Tour,
    }
}

fn saved_file_of(f: &SelectedFile) -> Option<SavedFile> {
    Some(SavedFile {
        path: path_of(&f.p)?,
        source: match f.src {
            FileSource::Wip => SavedFileSource::Wip,
            FileSource::Commit => SavedFileSource::Commit,
        },
        area: f.area.map(|a| match a {
            FileArea::Staged => SavedFileArea::Staged,
            FileArea::Unstaged => SavedFileArea::Unstaged,
        }),
    })
}

fn selected_file_of(f: &SavedFile) -> SelectedFile {
    SelectedFile {
        p: f.path.clone(),
        // Read again from the repository when the tab reopens.
        s: FileStatus::Modified,
        src: match f.source {
            SavedFileSource::Wip => FileSource::Wip,
            SavedFileSource::Commit => FileSource::Commit,
        },
        area: f.area.map(|a| match a {
            SavedFileArea::Staged => FileArea::Staged,
            SavedFileArea::Unstaged => FileArea::Unstaged,
        }),
    }
}

fn repo_view_of(v: &RepoTabState) -> RepoTabView {
    let selection = v
        .selection
        .clone()
        .filter(|id| (4..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()));
    RepoTabView {
        selection,
        file: v.file.as_ref().and_then(saved_file_of),
        board: board_of(v.board),
        commit_summary: cut_utf16(&v.summary, SUMMARY_MAX),
        commit_description: cut_utf16(&v.description, DESCRIPTION_MAX),
        amend: v.amend,
        search: cut_utf16(&v.search, SEARCH_MAX),
    }
}

fn repo_state_of(v: &RepoTabView) -> RepoTabState {
    RepoTabState {
        selection: v.selection.clone(),
        file: v.file.as_ref().map(selected_file_of),
        board: session_board_of(v.board),
        summary: v.commit_summary.clone(),
        description: v.commit_description.clone(),
        amend: v.amend,
        search: v.search.clone(),
    }
}

/// An Imagination view in the app state's integers: zoom in thousandths (clamped to 5 % to
/// 3200 %), rotation in millidegrees (within one turn), pan in whole pixels.
pub fn imagination_view_of(v: &ImaginationTabState) -> ImaginationTabView {
    let zoom_milli = v
        .zoom
        .map(|z| to_u32(clamp_round(f64::from(z) * 1000.0, ZOOM_MILLI)));
    let mdeg = clamp_round(
        f64::from(v.rotation).to_degrees() * 1000.0,
        (-1.0e12, 1.0e12),
    ) % ROTATION_MDEG_MAX;
    let pan = |p: f32| to_i32(clamp_round(f64::from(p), (-PAN_MAX, PAN_MAX)));
    ImaginationTabView {
        drawing: v.drawing.as_deref().and_then(path_of),
        page: u32::try_from(v.page.min(PAGE_MAX)).unwrap_or(0),
        zoom_milli,
        rotation_mdeg: to_i32(mdeg),
        pan: [pan(v.pan.0), pan(v.pan.1)],
    }
}

/// An Imagination view back in the view model's floats.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "thousandths, millidegrees and pixels in their saved ranges fit an f32"
)]
pub fn imagination_state_of(v: &ImaginationTabView) -> ImaginationTabState {
    ImaginationTabState {
        drawing: v.drawing.clone(),
        page: usize::try_from(v.page).unwrap_or(0),
        zoom: v.zoom_milli.map(|z| (f64::from(z) / 1000.0) as f32),
        rotation: (f64::from(v.rotation_mdeg) / 1000.0).to_radians() as f32,
        pan: (v.pan[0] as f32, v.pan[1] as f32),
    }
}

/// The app state's tabs and active index of a session. Tabs whose kind needs a path and has
/// none are left out, and so is a second tab of one kind whose path the app state counts as
/// the same ([`path_key`]: trailing separators, and case and slashes of Windows paths), which
/// it would refuse; the active index then moves to the first one.
pub fn open_tabs_of(s: &SessionState) -> (Vec<OpenTab>, Option<u64>) {
    let mut tabs: Vec<OpenTab> = Vec::new();
    let mut active = None;
    let mut seen: HashMap<(OpenTabKind, String), usize> = HashMap::new();
    for (i, t) in s.tabs.iter().enumerate() {
        let kind = kind_of(t.kind);
        let repo_path = match t.kind {
            SessionTabKind::Start | SessionTabKind::Demo => String::new(),
            SessionTabKind::Imagination => t.path.as_deref().and_then(path_of).unwrap_or_default(),
            SessionTabKind::Repo | SessionTabKind::Folder => {
                match t.path.as_deref().and_then(path_of) {
                    Some(p) => p,
                    None => continue,
                }
            }
        };
        let view = match t.kind {
            SessionTabKind::Repo => t.repo.as_ref().map(|v| TabView {
                repo: Some(repo_view_of(v)),
                imagination: None,
            }),
            SessionTabKind::Imagination => t.imagination.as_ref().map(|v| TabView {
                repo: None,
                imagination: Some(imagination_view_of(v)),
            }),
            _ => None,
        };
        if kind.has_path() {
            let key = (kind, path_key(&repo_path));
            if let Some(first) = seen.get(&key) {
                if s.active == Some(i) {
                    active = Some(u64::try_from(*first).unwrap_or(u64::MAX));
                }
                continue;
            }
            seen.insert(key, tabs.len());
        }
        if s.active == Some(i) {
            active = Some(u64::try_from(tabs.len()).unwrap_or(u64::MAX));
        }
        tabs.push(OpenTab {
            repo_path,
            alias: t.alias.clone().filter(|a| (1..=256).contains(&a.len())),
            worktree_group: None,
            order: u64::try_from(tabs.len()).unwrap_or(u64::MAX),
            kind,
            view,
        });
    }
    (tabs, active)
}

/// The session's tabs and active index of the app state's.
pub fn session_tabs_of(tabs: &[OpenTab], active: Option<u64>) -> (Vec<SessionTab>, Option<usize>) {
    let session = tabs
        .iter()
        .map(|t| SessionTab {
            kind: session_kind_of(t.kind),
            path: (!t.repo_path.is_empty()).then(|| t.repo_path.clone()),
            alias: t.alias.clone(),
            repo: t
                .view
                .as_ref()
                .and_then(|v| v.repo.as_ref())
                .map(repo_state_of),
            imagination: t
                .view
                .as_ref()
                .and_then(|v| v.imagination.as_ref())
                .map(imagination_state_of),
        })
        .collect();
    let active = active
        .and_then(|a| usize::try_from(a).ok())
        .filter(|a| *a < tabs.len());
    (session, active)
}

/// A panel's chosen size as it is saved: whole pixels within the app state's bounds.
fn saved_size(size: f32) -> u32 {
    to_u32(clamp_round(
        f64::from(size),
        (f64::from(PANEL_SIZE_MIN), f64::from(PANEL_SIZE_MAX)),
    ))
}

/// A saved panel size as the view model holds it.
#[expect(
    clippy::cast_precision_loss,
    reason = "at most PANEL_SIZE_MAX, exact in an f32"
)]
fn drawn_size(size: u32) -> f32 {
    size as f32
}

/// The app state's layout of a session layout.
pub fn window_layout_of(l: &SessionLayout) -> WindowLayout {
    WindowLayout {
        theme: match l.theme {
            ThemeKind::Dark => ThemeName::Dark,
            ThemeKind::Light => ThemeName::Light,
            ThemeKind::HighContrast => ThemeName::HighContrast,
        },
        left_open: l.left_open,
        right_open: l.right_open,
        bottom_open: l.bottom_open,
        left_width: l.left_width.map(saved_size),
        right_width: l.right_width.map(saved_size),
        bottom_height: l.bottom_height.map(saved_size),
        diff_mode: match l.diff_mode {
            DiffMode::Unified => DiffModeName::Unified,
            DiffMode::Split => DiffModeName::Split,
        },
        whitespace: l.ws,
        list_tree: l.list_tree,
        graph_zoom_milli: to_u32(clamp_round(l.zoom * 1000.0, GRAPH_ZOOM_MILLI)),
        size_by: match l.size_by {
            SizeBy::Lines => SizeByName::Lines,
            SizeBy::Files => SizeByName::Files,
            SizeBy::Uniform => SizeByName::Uniform,
        },
        sections: l
            .collapsed
            .iter()
            .filter(|(name, _)| (1..=SECTION_NAME_MAX).contains(&name.encode_utf16().count()))
            .take(SECTIONS_MAX)
            .map(|(name, collapsed)| SectionState {
                name: name.clone(),
                collapsed: *collapsed,
            })
            .collect(),
    }
}

/// The session layout of the app state's.
pub fn session_layout_of(l: &WindowLayout) -> SessionLayout {
    SessionLayout {
        theme: match l.theme {
            ThemeName::Dark => ThemeKind::Dark,
            ThemeName::Light => ThemeKind::Light,
            ThemeName::HighContrast => ThemeKind::HighContrast,
        },
        left_open: l.left_open,
        right_open: l.right_open,
        bottom_open: l.bottom_open,
        left_width: l.left_width.map(drawn_size),
        right_width: l.right_width.map(drawn_size),
        bottom_height: l.bottom_height.map(drawn_size),
        diff_mode: match l.diff_mode {
            DiffModeName::Unified => DiffMode::Unified,
            DiffModeName::Split => DiffMode::Split,
        },
        ws: l.whitespace,
        list_tree: l.list_tree,
        zoom: f64::from(l.graph_zoom_milli) / 1000.0,
        size_by: match l.size_by {
            SizeByName::Lines => SizeBy::Lines,
            SizeByName::Files => SizeBy::Files,
            SizeByName::Uniform => SizeBy::Uniform,
        },
        collapsed: l
            .sections
            .iter()
            .map(|s| (s.name.clone(), s.collapsed))
            .collect(),
    }
}

/// The app state's window bounds of the view model's (rounded and clamped).
pub fn geometry_of(g: &WindowGeometry) -> app::WindowGeometry {
    let coordinate = |v: f32| to_i32(clamp_round(f64::from(v), (-1.0e9, 1.0e9)));
    app::WindowGeometry {
        x: coordinate(g.x),
        y: coordinate(g.y),
        width: to_u32(clamp_round(f64::from(g.width), WINDOW_SIDE)),
        height: to_u32(clamp_round(f64::from(g.height), WINDOW_SIDE)),
        mode: match g.mode {
            WindowMode::Windowed => app::WindowMode::Windowed,
            WindowMode::Maximized => app::WindowMode::Maximized,
            WindowMode::Fullscreen => app::WindowMode::Fullscreen,
        },
        display: g
            .display
            .clone()
            .filter(|d| (1..=DISPLAY_MAX).contains(&d.encode_utf16().count())),
    }
}

/// The view model's window bounds of the app state's.
#[expect(
    clippy::cast_precision_loss,
    reason = "window coordinates are far below 2^24"
)]
pub fn window_geometry_of(g: &app::WindowGeometry) -> WindowGeometry {
    WindowGeometry {
        x: g.x as f32,
        y: g.y as f32,
        width: g.width as f32,
        height: g.height as f32,
        mode: match g.mode {
            app::WindowMode::Windowed => WindowMode::Windowed,
            app::WindowMode::Maximized => WindowMode::Maximized,
            app::WindowMode::Fullscreen => WindowMode::Fullscreen,
        },
        display: g.display.clone(),
    }
}

/// Which documents a save of `s` writes after `previous` was saved: `(tabs, window)`. Values
/// are compared as stored, so a change below their precision writes nothing.
pub fn writes_for(s: &SessionState, previous: Option<&SessionState>) -> (bool, bool) {
    let Some(p) = previous else {
        return (true, true);
    };
    let tabs = open_tabs_of(s) != open_tabs_of(p);
    let window = window_layout_of(&s.layout) != window_layout_of(&p.layout)
        || s.window.as_ref().map(geometry_of) != p.window.as_ref().map(geometry_of);
    (tabs, window)
}

/// The session of saved documents; `None` when nothing was saved (no tabs, no bounds, the
/// default layout).
fn session_of(
    tabs: &[OpenTab],
    active: Option<u64>,
    geometry: Option<&app::WindowGeometry>,
    layout: &WindowLayout,
) -> Option<SessionState> {
    if tabs.is_empty() && geometry.is_none() && *layout == WindowLayout::default() {
        return None;
    }
    let (tabs, active) = session_tabs_of(tabs, active);
    Some(SessionState {
        tabs,
        active,
        layout: session_layout_of(layout),
        window: geometry.map(window_geometry_of),
    })
}

impl RepoService {
    /// The saved session: the tabs and the window's bounds and layout (Rust addition, F-020).
    /// `Ok(None)` when nothing was saved.
    ///
    /// # Errors
    ///
    /// The core's error when the app state cannot be read.
    pub async fn load_session(&self, o: &CallOptions) -> BridgeResult<Option<SessionState>> {
        let s = self.scoped(None, o);
        let (tabs, window) = zip(
            self.client
                .call::<AppstateGet>(AppstateGetParams::Tabs {}, &s.opts),
            self.client
                .call::<AppstateGet>(AppstateGetParams::Window {}, &s.opts),
        )
        .await;
        let (tabs, active) = match tabs.map_err(|e| bridge_error(&e))? {
            AppstateGetResult::Tabs { value, active } => (value, active),
            _ => (Vec::new(), None),
        };
        let (geometry, layout) = match window.map_err(|e| bridge_error(&e))? {
            AppstateGetResult::Window { geometry, layout } => (geometry, layout),
            _ => (None, WindowLayout::default()),
        };
        Ok(session_of(&tabs, active, geometry.as_ref(), &layout))
    }

    /// Saves the session; only the documents that differ from `previous` are written (Rust
    /// addition, F-020).
    ///
    /// # Errors
    ///
    /// The core's error when a document cannot be written (for example one written by a newer
    /// version of the app, which is left alone).
    pub async fn save_session(
        &self,
        session: &SessionState,
        previous: Option<&SessionState>,
        o: &CallOptions,
    ) -> BridgeResult<()> {
        let (write_tabs, write_window) = writes_for(session, previous);
        let s = self.scoped(None, o);
        // Each document is written even when the other is refused (one written by a newer
        // version is left alone without blocking the other); the first error is reported.
        let mut first_error = None;
        if write_tabs {
            let (tabs, active) = open_tabs_of(session);
            if let Err(e) = self
                .client
                .call::<AppstateSet>(
                    AppstateSetParams::Tabs {
                        op: TabsOp::Set,
                        tabs,
                        active,
                    },
                    &s.opts,
                )
                .await
            {
                first_error = Some(bridge_error(&e));
            }
        }
        if write_window
            && let Err(e) = self
                .client
                .call::<AppstateSet>(
                    AppstateSetParams::Window {
                        op: WindowOp::Set,
                        geometry: session.window.as_ref().map(geometry_of),
                        layout: window_layout_of(&session.layout),
                    },
                    &s.opts,
                )
                .await
        {
            first_error.get_or_insert_with(|| bridge_error(&e));
        }
        first_error.map_or(Ok(()), Err)
    }
}

/// The saved window bounds and layout, read before the core starts (Rust addition, F-020): the
/// desktop opens its window where it was, with the saved theme and panels from the first frame.
/// `None` when nothing was saved or it cannot be read (logged).
pub async fn peek_session_window(
    options: &gitaverse_host::CoreOptions,
) -> Option<(Option<WindowGeometry>, SessionLayout)> {
    match gitaverse_host::peek_app_state(options, AppStateKey::Window).await {
        Ok(Some(AppStateDocument::Window(doc))) => Some((
            doc.geometry.as_ref().map(window_geometry_of),
            session_layout_of(&doc.layout),
        )),
        Ok(_) => None,
        Err(e) => {
            tracing::debug!(code = e.code().as_str(), "ui.repo.sessionPeekFailed");
            None
        }
    }
}
