//! The changed-files tree (Rust addition, board A of the change map): a commit's, the staged or
//! the unstaged files grouped by crate, folder and file with `+`/`−` counts and bars, badges for
//! new, deleted, renamed, binary, untracked and uncounted files, and tests under their code
//! ([`gitaverse_ui_model::file_tree`]).
//!
//! [`ChangedFiles`] is one tree. It keeps a frame of rows, rebuilt only when the files, the
//! grouping, the expansion or the filter change; the selection and the keyboard cursor are read
//! while the visible rows draw, so hovering or selecting never rebuilds it. The rows are
//! virtualised (GPUI Kit's `v_virtual_list`): only the visible ones are built.
//!
//! Keyboard (the tree region is a tab stop, `Role::Tree`): Up and Down move the cursor, Left
//! closes a group or goes to its parent, Right opens a group or goes to its first child, Home
//! and End jump, Enter or Space opens the file (or toggles the group). The cursor row is the
//! active descendant screen readers follow; it is scrolled into view first, so it is always a
//! rendered row. Other keys (the global `s` and `u`) pass through.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::demo::wip_stats as demo_wip_stats;
use gitaverse_ui_model::file_tree::{
    Badge, BuildOptions, FileTree, Flat, RowKind, TreeRow, TreeSide, bar_widths,
};
use gitaverse_ui_model::graph::fmt_thousands;
use gitaverse_ui_model::{
    AppState, AppStore, FileArea, FileChange, FileSource, FileStat, FileStatus, LayerMap,
    Selection, StageState, ToastOptions, WipFile,
};
use gitaverse_ui_theme::metrics::{font, radius, row, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, IconButton, static_text};
use gitaverse_ui_theme::{Icon, IconName, StatusBadge, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Role, ScrollStrategy,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative, size,
};
use gpui_component::{VirtualListScrollHandle, v_virtual_list};

use crate::details::restore_message;

/// How far each level of the tree is indented.
const INDENT: Pixels = px(14.0);
/// The width of a row's `+`/`−` bar.
const BAR_WIDTH: Pixels = px(36.0);
/// The height of a row's `+`/`−` bar.
const BAR_HEIGHT: Pixels = px(4.0);

// ------------------------------------------------------------------ what a tree shows

/// Where a tree's files come from, cheap to compare on every render: the loaded counts by
/// identity, or what the counts are made from when there are none yet.
#[derive(Debug, Clone)]
pub(crate) enum InputKey {
    /// Loaded counts (a real commit's details, the working copy's counts).
    Stats(Arc<[FileStat]>),
    /// A demo commit: counts made from its demo hunks.
    DemoCommit(String),
    /// The working copy's files before their counts load (real) or in the demo.
    Wip {
        /// The files.
        files: Vec<WipFile>,
        /// The staged side.
        staged: bool,
        /// The demo (counts from demo hunks; else not counted yet).
        demo: bool,
    },
    /// A real commit whose details are loading.
    Loading,
}

impl PartialEq for InputKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stats(a), Self::Stats(b)) => Arc::ptr_eq(a, b),
            (Self::DemoCommit(a), Self::DemoCommit(b)) => a == b,
            (
                Self::Wip {
                    files: a,
                    staged: sa,
                    demo: da,
                },
                Self::Wip {
                    files: b,
                    staged: sb,
                    demo: db,
                },
            ) => sa == sb && da == db && a == b,
            (Self::Loading, Self::Loading) => true,
            _ => false,
        }
    }
}

/// The input of the tree of `side` in `s`.
pub(crate) fn input_key(s: &AppState, side: TreeSide) -> InputKey {
    match side {
        TreeSide::Commit => {
            let Selection::Commit(id) = &s.sel else {
                return InputKey::Loading;
            };
            if let Some(stats) = s.extras.get(id).and_then(|e| e.stats.clone()) {
                return InputKey::Stats(stats);
            }
            if s.commit_stats(id).is_some() {
                InputKey::DemoCommit(id.clone())
            } else {
                InputKey::Loading
            }
        }
        TreeSide::Staged | TreeSide::Unstaged => {
            let staged = side == TreeSide::Staged;
            let loaded = if staged {
                &s.wip_stats.staged
            } else {
                &s.wip_stats.unstaged
            };
            match (s.repo.is_some(), loaded) {
                (true, Some(stats)) => InputKey::Stats(Arc::clone(stats)),
                (demo_or_loading, _) => InputKey::Wip {
                    files: s
                        .wip
                        .iter()
                        .filter(|f| match f.st {
                            StageState::Partial => true,
                            StageState::Staged => staged,
                            StageState::Unstaged => !staged,
                        })
                        .cloned()
                        .collect(),
                    staged,
                    demo: !demo_or_loading,
                },
            }
        }
    }
}

/// The files of `key`; `None` while a real commit's details load.
pub(crate) fn input_files(s: &AppState, key: &InputKey) -> Option<Arc<[FileStat]>> {
    match key {
        InputKey::Stats(stats) => Some(Arc::clone(stats)),
        InputKey::DemoCommit(id) => s.commit_stats(id),
        InputKey::Wip {
            files,
            staged,
            demo: true,
        } => Some(demo_wip_stats(files, *staged)),
        InputKey::Wip {
            files, demo: false, ..
        } => Some(
            files
                .iter()
                .map(|f| FileStat::uncounted(&f.p, f.s))
                .collect::<Vec<_>>()
                .into(),
        ),
        InputKey::Loading => None,
    }
}

/// The key of the selected file's row in the tree of `side`, if it is in that tree.
pub(crate) fn selected_key(s: &AppState, side: TreeSide) -> Option<Arc<str>> {
    let f = s.sel_file.as_ref()?;
    let here = match side {
        TreeSide::Commit => f.src == FileSource::Commit,
        TreeSide::Staged => f.src == FileSource::Wip && f.area == Some(FileArea::Staged),
        TreeSide::Unstaged => f.src == FileSource::Wip && f.area != Some(FileArea::Staged),
    };
    here.then(|| side.file_key(&f.p))
}

fn status_word(s: FileStatus) -> &'static str {
    match s {
        FileStatus::Added => "added",
        FileStatus::Modified => "modified",
        FileStatus::Deleted => "deleted",
        FileStatus::Renamed => "renamed",
        FileStatus::Copied => "copied",
    }
}

fn lines(n: u32, what: &str) -> String {
    format!("{} {what}", fmt_thousands(u64::from(n)))
}

fn files_word(n: u32) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", fmt_thousands(u64::from(n)))
    }
}

/// The accessible name of a row: `store.rs, modified, 12 added, 3 deleted` (with `renamed from
/// …`, `binary`, `untracked` or `not counted`), or for a group `src/store, folder, 4 files, 30
/// added, 2 deleted`.
pub(crate) fn row_name(r: &TreeRow, file: Option<&FileStat>) -> String {
    match (r.kind, file) {
        (RowKind::File, Some(f)) => {
            let status = match f.status {
                // The same letter `C`: a copy has its source, a file with conflicts has none.
                FileStatus::Copied if f.orig_path.is_none() => "conflicted",
                s => status_word(s),
            };
            let mut name = format!("{}, {status}", r.label);
            if let Some(from) = &f.orig_path {
                let _ = write!(name, ", from {from}");
            }
            if f.untracked {
                name.push_str(", untracked");
            }
            if f.binary {
                name.push_str(", binary");
            } else if f.uncounted {
                name.push_str(", not counted");
            } else {
                let _ = write!(
                    name,
                    ", {}, {}",
                    lines(f.add, "added"),
                    lines(f.del, "deleted")
                );
            }
            name
        }
        (kind, _) => {
            let what = match kind {
                RowKind::Package => "crate",
                RowKind::TestsGroup => "tests",
                RowKind::Folder | RowKind::File => "folder",
            };
            format!(
                "{}, {what}, {}, {}, {}",
                r.label,
                files_word(r.files),
                lines(r.add, "added"),
                lines(r.del, "deleted")
            )
        }
    }
}

/// The accessible name of the tree of `side`.
pub(crate) fn tree_name(side: TreeSide, short_oid: &str) -> String {
    match side {
        TreeSide::Commit => format!("Changed files in {short_oid}"),
        TreeSide::Staged => "Staged changes".to_owned(),
        TreeSide::Unstaged => "Unstaged changes".to_owned(),
    }
}

// ------------------------------------------------------------------ the frame

/// What the tree is built from.
#[derive(Clone)]
struct TreeKey {
    input: InputKey,
    options: BuildOptions,
    layers: Arc<LayerMap>,
}

impl PartialEq for TreeKey {
    fn eq(&self, o: &Self) -> bool {
        self.input == o.input && self.options == o.options && Arc::ptr_eq(&self.layers, &o.layers)
    }
}

/// What the rows are laid out from: the tree, the expansion and the filter (never the
/// selection).
#[derive(Clone)]
struct FrameKey {
    tree: TreeKey,
    overrides: Arc<BTreeMap<Arc<str>, bool>>,
    filter: Arc<str>,
}

impl PartialEq for FrameKey {
    fn eq(&self, o: &Self) -> bool {
        self.tree == o.tree && Arc::ptr_eq(&self.overrides, &o.overrides) && self.filter == o.filter
    }
}

/// The rows of the last render.
#[derive(Default)]
struct Frame {
    key: Option<FrameKey>,
    flat: Flat,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The largest row's line total (the bars' scale).
    max: u32,
}

/// One changed-files tree; build it with `cx.new(|cx| ChangedFiles::new(store, side, cx))`.
pub struct ChangedFiles {
    store: Entity<StoreHandle>,
    side: TreeSide,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    tree: Option<(TreeKey, Rc<FileTree>)>,
    frame: Rc<Frame>,
    /// The keyboard cursor's row key.
    active: Option<Arc<str>>,
    /// The cursor moved: scroll it into view before it becomes the active descendant.
    pending_scroll: bool,
    /// The selected row the tree last revealed.
    revealed: Option<Arc<str>>,
    /// The tree has rendered once (the selection it opens with is not scrolled to: the user
    /// has not moved it yet).
    started: bool,
    frames_built: usize,
    trees_built: usize,
}

impl ChangedFiles {
    /// The tree of `side` over `store`; it renders with its parent.
    pub fn new(store: Entity<StoreHandle>, side: TreeSide, cx: &mut Context<'_, Self>) -> Self {
        Self {
            store,
            side,
            // A tracked handle carries its own tab-stop flag (GPUI ignores the element's).
            focus: cx.focus_handle().tab_stop(true),
            scroll: VirtualListScrollHandle::new(),
            tree: None,
            frame: Rc::new(Frame::default()),
            active: None,
            pending_scroll: false,
            revealed: None,
            started: false,
            frames_built: 0,
            trees_built: 0,
        }
    }

    /// The tree region's focus handle.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// How many times the rows were laid out (tests: hovering or selecting reuses them).
    pub fn frames_built(&self) -> usize {
        self.frames_built
    }

    /// How many times the files were grouped (tests: only new files or grouping regroup).
    pub fn trees_built(&self) -> usize {
        self.trees_built
    }

    /// The visible rows (tests).
    pub fn rows(&self) -> Arc<[TreeRow]> {
        Arc::clone(&self.frame.flat.rows)
    }

    /// The keyboard cursor's row, if any (tests).
    pub fn active(&self) -> Option<Arc<str>> {
        self.active.clone()
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    fn ui<'a>(&self, s: &'a AppState) -> &'a gitaverse_ui_model::file_tree::TreeUi {
        match self.side {
            TreeSide::Commit => &s.tree_ui.commit,
            TreeSide::Staged | TreeSide::Unstaged => &s.tree_ui.wip,
        }
    }

    /// How many rows the tree shows for `s` (its parent sizes it before it renders).
    pub(crate) fn row_count(&mut self, s: &AppState) -> usize {
        self.build(s);
        self.frame.flat.rows.len()
    }

    /// Regroups the files when they changed and lays out the rows when the frame key changed.
    fn build(&mut self, s: &AppState) {
        let ui = self.ui(s);
        let tree_key = TreeKey {
            input: input_key(s, self.side),
            options: BuildOptions {
                nest_tests: ui.nest_tests,
                grouped: s.list_tree || self.side != TreeSide::Commit,
            },
            layers: Arc::clone(&s.layer_map),
        };
        let key = FrameKey {
            tree: tree_key.clone(),
            overrides: Arc::clone(&ui.overrides),
            filter: Arc::clone(&ui.filter),
        };
        if self.frame.key.as_ref() == Some(&key) {
            return;
        }
        if self.tree.as_ref().is_none_or(|(k, _)| *k != tree_key) {
            self.tree = input_files(s, &tree_key.input).map(|files| {
                self.trees_built += 1;
                (
                    tree_key.clone(),
                    Rc::new(FileTree::build(
                        files,
                        self.side,
                        tree_key.options,
                        &s.layer_map,
                    )),
                )
            });
        }
        let flat = self
            .tree
            .as_ref()
            .map(|(_, t)| t.flatten(ui))
            .unwrap_or_default();
        let sizes = flat.rows.iter().map(|_| size(px(0.0), row::FILE)).collect();
        let max = flat.rows.iter().map(|r| r.add + r.del).max().unwrap_or(0);
        self.frame = Rc::new(Frame {
            key: Some(key),
            flat,
            sizes: Rc::new(sizes),
            max,
        });
        self.frames_built += 1;
    }

    /// When the selected file changed: reveal it (open the groups above it) and put the cursor
    /// on it.
    fn follow_selection(&mut self, s: &AppState, cx: &App) {
        let selected = selected_key(s, self.side);
        if !self.started {
            self.started = true;
            self.active.clone_from(&selected);
            self.revealed = selected;
            return;
        }
        if selected == self.revealed {
            return;
        }
        self.revealed.clone_from(&selected);
        let Some(key) = selected else {
            return;
        };
        if let Some(ix) = self.frame.flat.index_of(&key) {
            self.active = Some(key);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            return;
        }
        let Some((_, tree)) = &self.tree else {
            return;
        };
        let path = key.split_once(':').map_or("", |(_, p)| p);
        let ancestors = tree.ancestors_of(path);
        if !ancestors.is_empty() {
            self.active = Some(key);
            self.pending_scroll = true;
            self.app_store(cx)
                .set_tree_nodes(self.side, &ancestors, true);
        }
    }

    /// Moves the cursor to row `ix` and scrolls it into view.
    fn move_to(&mut self, ix: usize, cx: &mut Context<'_, Self>) {
        if let Some(r) = self.frame.flat.rows.get(ix) {
            self.active = Some(Arc::clone(&r.key));
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Opens the file of row `ix`, or toggles its group.
    fn activate(&mut self, ix: usize, cx: &mut Context<'_, Self>) {
        let Some(r) = self.frame.flat.rows.get(ix).cloned() else {
            return;
        };
        let store = self.app_store(cx);
        match (r.expanded, r.file) {
            (Some(open), _) => store.toggle_tree_node(self.side, &r.key, open),
            (None, Some(i)) => {
                let Some(f) = self
                    .tree
                    .as_ref()
                    .and_then(|(_, t)| t.files().get(i as usize).cloned())
                else {
                    return;
                };
                self.revealed = Some(Arc::clone(&r.key));
                let (src, area) = match self.side {
                    TreeSide::Commit => (FileSource::Commit, None),
                    TreeSide::Staged => (FileSource::Wip, Some(FileArea::Staged)),
                    TreeSide::Unstaged => (FileSource::Wip, Some(FileArea::Unstaged)),
                };
                store.select_file(
                    &FileChange {
                        p: f.path.to_string(),
                        s: f.status,
                    },
                    src,
                    area,
                );
            }
            (None, None) => {}
        }
        self.active = Some(r.key);
        cx.notify();
    }

    /// The tree's keys (see the module docs).
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.modified() {
            return;
        }
        let rows = Arc::clone(&self.frame.flat.rows);
        if rows.is_empty() {
            return;
        }
        let last = rows.len() - 1;
        let cur = self
            .active
            .as_ref()
            .and_then(|k| self.frame.flat.index_of(k));
        let store = self.app_store(cx);
        match ks.key.as_str() {
            "down" => self.move_to(cur.map_or(0, |i| (i + 1).min(last)), cx),
            "up" => self.move_to(cur.map_or(0, |i| i.saturating_sub(1)), cx),
            "home" => self.move_to(0, cx),
            "end" => self.move_to(last, cx),
            "right" => match cur.map(|i| (i, &rows[i])) {
                Some((_, r)) if r.expanded == Some(false) => {
                    store.toggle_tree_node(self.side, &r.key, false);
                }
                Some((i, r)) if r.expanded == Some(true) => {
                    if rows.get(i + 1).is_some_and(|c| c.depth > r.depth) {
                        self.move_to(i + 1, cx);
                    }
                }
                Some(_) => {}
                None => self.move_to(0, cx),
            },
            "left" => match cur.map(|i| (i, &rows[i])) {
                Some((_, r)) if r.expanded == Some(true) => {
                    store.toggle_tree_node(self.side, &r.key, true);
                }
                Some((i, r)) => {
                    if let Some(p) = (0..i).rev().find(|&j| rows[j].depth < r.depth) {
                        self.move_to(p, cx);
                    }
                }
                None => self.move_to(0, cx),
            },
            "enter" | "space" => match cur {
                Some(i) => self.activate(i, cx),
                None => self.move_to(0, cx),
            },
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let frame = Rc::clone(&self.frame);
        let s = self.store.read(cx).state();
        let store = self.app_store(cx);
        let selected = selected_key(&s, self.side);
        let focused = self.focus.contains_focused(window, cx);
        let keyboard = window.last_input_was_keyboard();
        let files = self.tree.as_ref().map(|(_, t)| Arc::clone(t.files()));
        range
            .filter_map(|ix| {
                let r = frame.flat.rows.get(ix)?;
                let file = r
                    .file
                    .and_then(|i| files.as_ref().and_then(|f| f.get(i as usize)));
                let active = self.active.as_deref() == Some(&*r.key);
                let cursor = RowCursor {
                    active: active && focused,
                    ring: active && focused && keyboard,
                    selected: selected.as_deref() == Some(&*r.key),
                };
                let click = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.activate(ix, cx);
                });
                Some(tree_row(
                    r, file, frame.max, cursor, click, self.side, &s, &store, &t,
                ))
            })
            .collect()
    }
}

/// How the cursor and the selection mark a row.
#[derive(Clone, Copy)]
struct RowCursor {
    /// The active descendant of the focused tree.
    active: bool,
    /// The cursor ring shows (keyboard focus).
    ring: bool,
    /// The selected file.
    selected: bool,
}

#[expect(
    clippy::too_many_arguments,
    reason = "a row builder: the row, its file, its state and the shared render context"
)]
fn tree_row(
    r: &TreeRow,
    file: Option<&FileStat>,
    max: u32,
    cursor: RowCursor,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    side: TreeSide,
    s: &AppState,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let name = row_name(r, file);
    let id = format!("tree-{}", r.key);
    let debug = id.clone();
    let indent = space::PX8 + INDENT * f32::from(r.depth);
    let (add_w, del_w) = bar_widths(r.add, r.del, max);
    let uncounted = file.is_some_and(|f| f.uncounted || f.binary);
    let lead: AnyElement = match (r.kind, r.expanded) {
        (RowKind::File, _) => match file {
            Some(f) => StatusBadge::for_status(r.key.to_string(), f.status).into_any_element(),
            None => div().into_any_element(),
        },
        (_, open) => div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX2)
            .child(
                Icon::new(if open == Some(true) {
                    IconName::ExpandMore
                } else {
                    IconName::ChevronRight
                })
                .size(gitaverse_ui_theme::metrics::icon::SMALL)
                .color(t.faint),
            )
            .child(
                Icon::new(match r.kind {
                    RowKind::Package => IconName::Inventory2,
                    RowKind::TestsGroup => IconName::FilterCenterFocus,
                    _ if open == Some(true) => IconName::FolderOpen,
                    _ => IconName::Folder,
                })
                .size(gitaverse_ui_theme::metrics::icon::SMALL)
                .color(t.muted),
            )
            .into_any_element(),
    };
    let badge = r.badge.as_ref().map(|b| {
        let (fg, bg) = match b {
            Badge::New | Badge::Untracked => (t.add, t.add_bg),
            Badge::Deleted => (t.del, t.del_bg),
            Badge::Renamed { .. } | Badge::Copied { .. } => (t.accent, t.accent_soft),
            Badge::Binary | Badge::Uncounted => (t.muted, t.surface),
        };
        div()
            .flex_none()
            .px(space::PX4)
            .rounded(radius::XS)
            .bg(bg)
            .text_color(fg)
            .font_family(fonts::MONO)
            .font_weight(font::MEDIUM)
            .text_size(font::BADGE)
            .child(b.text())
    });
    let counts = (!uncounted).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX4)
            .font_family(fonts::MONO)
            .text_size(font::LABEL)
            .when(r.add > 0, |d| {
                d.child(div().text_color(t.add).child(format!("+{}", r.add)))
            })
            .when(r.del > 0, |d| {
                d.child(div().text_color(t.del).child(format!("−{}", r.del)))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(BAR_WIDTH)
                    .h(BAR_HEIGHT)
                    .rounded(radius::XS)
                    .bg(t.surface)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .bg(t.add)
                            .w(relative(f32::from(add_w) / 1000.0)),
                    )
                    .child(
                        div()
                            .h_full()
                            .bg(t.del)
                            .w(relative(f32::from(del_w) / 1000.0)),
                    ),
            )
    });
    let files_count = (r.kind != RowKind::File).then(|| {
        div()
            .flex_none()
            .font_family(fonts::MONO)
            .text_size(font::LABEL)
            .text_color(t.faint)
            .child(r.files.to_string())
    });
    let tools = file
        .map(|f| row_tools(f, side, s, store, t))
        .unwrap_or_default();
    div()
        .w_full()
        .px(space::PX8)
        .child(
            div()
                .id(SharedString::from(id))
                .debug_selector(move || debug)
                .role(Role::TreeItem)
                .aria_label(name)
                .aria_level(usize::from(r.depth) + 1)
                .aria_position_in_set(r.pos_in_set as usize)
                .aria_size_of_set(r.set_size as usize)
                .when_some(r.expanded, gpui::StatefulInteractiveElement::aria_expanded)
                .when(r.file.is_some(), |d| d.aria_selected(cursor.selected))
                .when(
                    cursor.active,
                    gpui::StatefulInteractiveElement::aria_active_descendant,
                )
                .flex()
                .items_center()
                .gap(space::PX8)
                .h(row::FILE)
                .pl(indent)
                .pr(space::PX6)
                .rounded(radius::ROW)
                .cursor_pointer()
                .when(cursor.selected, |d| d.bg(t.accent_soft))
                .when(!cursor.selected, |d| d.hover(|st| st.bg(t.surface)))
                .when(cursor.ring, |d| {
                    d.shadow(gitaverse_ui_theme::widgets::focus_ring_shadows(t))
                })
                .when(r.nested_test, |d| d.text_color(t.muted))
                .child(lead)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::UI)
                        .when(r.kind != RowKind::File, |d| d.text_color(t.muted))
                        .child(r.label.to_string()),
                )
                .children(badge)
                .children(files_count)
                .children(counts)
                .children(tools)
                .on_click(click),
        )
        .into_any_element()
}

/// The buttons of a file row: Unstage on the staged side; Discard and Stage on the unstaged
/// side; "Restore this file from the commit" on a commit's file.
#[expect(
    clippy::many_single_char_names,
    reason = "the panels' names: f (file), s (state), c (commit), o (options), t (theme)"
)]
fn row_tools(
    f: &FileStat,
    side: TreeSide,
    s: &AppState,
    store: &Arc<AppStore>,
    t: &Theme,
) -> Vec<AnyElement> {
    let path = f.path.to_string();
    match side {
        TreeSide::Staged => {
            let act = Arc::clone(store);
            vec![
                IconButton::new(
                    SharedString::from(format!("unstage-{path}")),
                    IconName::Remove,
                    format!("Unstage {path}"),
                )
                .title("Unstage (U)")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    act.set_stage(&path, StageState::Unstaged);
                })
                .into_any_element(),
            ]
        }
        TreeSide::Unstaged => {
            let (discard, stage) = (Arc::clone(store), Arc::clone(store));
            let p2 = path.clone();
            vec![
                IconButton::new(
                    SharedString::from(format!("discard-{path}")),
                    IconName::Undo,
                    format!("Discard changes to {path}"),
                )
                .title("Discard changes")
                .hover_color(t.del)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    discard.discard(&path);
                })
                .into_any_element(),
                IconButton::new(
                    SharedString::from(format!("stage-{p2}")),
                    IconName::Add,
                    format!("Stage {p2}"),
                )
                .title("Stage (S)")
                .hover_color(t.add)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    stage.set_stage(&p2, StageState::Staged);
                })
                .into_any_element(),
            ]
        }
        TreeSide::Commit => {
            let Selection::Commit(id) = &s.sel else {
                return Vec::new();
            };
            let Some(c) = s.commit(id) else {
                return Vec::new();
            };
            let change = FileChange {
                p: path.clone(),
                s: f.status,
            };
            let (msg, icon, undo) = restore_message(s, c, &change);
            let restore = Arc::clone(store);
            vec![
                IconButton::new(
                    SharedString::from(format!("restore-{path}")),
                    IconName::RestorePage,
                    format!("Restore {path} from the commit"),
                )
                .title("Restore this file from the commit")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let o = ToastOptions {
                        icon: icon.map(str::to_owned),
                        undo,
                        ..ToastOptions::default()
                    };
                    restore.toast(msg.clone(), o);
                })
                .into_any_element(),
            ]
        }
    }
}

impl Render for ChangedFiles {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        self.build(&s);
        self.follow_selection(&s, cx);
        if self.pending_scroll
            && let Some(ix) = self
                .active
                .as_ref()
                .and_then(|k| self.frame.flat.index_of(k))
        {
            self.pending_scroll = false;
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        let short = match &s.sel {
            Selection::Commit(id) => gitaverse_ui_model::demo::short_sha(id),
            Selection::Wip => String::new(),
        };
        let name = tree_name(self.side, &short);
        let rows = self.frame.flat.rows.len();
        let loading = self.tree.is_none();
        let empty_text = if loading {
            "Loading files…"
        } else if self.ui(&s).filter.is_empty() {
            "No files"
        } else {
            "No files match the filter"
        };
        let side_id = self.side.prefix();
        div()
            .id(SharedString::from(format!("changed-files-{side_id}")))
            .debug_selector(move || format!("changed-files-{side_id}"))
            .role(Role::Tree)
            .aria_label(name)
            .aria_size_of_set(rows)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .focus_ring(&t)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .map(|d| {
                if rows == 0 {
                    d.child(
                        static_text(format!("changed-files-empty-{side_id}"), empty_text)
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(row::FILE)
                            .px(space::PX16)
                            .text_size(font::SMALL)
                            .text_color(t.faint),
                    )
                } else {
                    d.child(
                        v_virtual_list(
                            cx.entity(),
                            SharedString::from(format!("changed-files-rows-{side_id}")),
                            Rc::clone(&self.frame.sizes),
                            |this: &mut Self, range, window, cx| {
                                this.render_rows(range, window, cx)
                            },
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                }
            })
    }
}

#[cfg(test)]
mod tests;
