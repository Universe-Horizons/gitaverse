//! Tab state: the per-tab slice of [`AppState`] (TS `SLICE_KEYS`, `pickSlice`, `demoSlice`,
//! `emptySlice`), the initial states (TS `initialState`), snapshots for Undo (TS
//! `snapshotOf`) and the tab state of a real repository's snapshot (TS `mergeCommits`,
//! `sliceFromSnapshot`).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use gitaverse_change_map::LayerMap;

use crate::analysis::TourPos;
use crate::bridge::{RepoSnapshot, StatusSnapshot};
use crate::demo::{self, lane};
use crate::fold::Fold;
use crate::merge::no_choices;
use crate::shared::{Extras, Shared};
use crate::state::{
    AnalysisState, AppState, Board, BottomPane, DiffState, FileArea, FileSource, HistoryEntry,
    HookState, MergeChoices, RebaseState, RepoMeta, RightPanelMode, SelectedFile, Selection,
    Snapshot, Tab, TabKind, TreeUiState, WipStats,
};
use crate::types::{BranchRef, Commit, FileStatus, Lane, StageState, Stash, WipFile};

/// The state that belongs to one tab, saved and restored when switching tabs (TS `Slice`,
/// the `SLICE_KEYS` of `AppState`).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the TS state's flags, field for field"
)]
pub(super) struct Slice {
    pub(super) commits: Shared<Commit>,
    pub(super) folds: Shared<Fold>,
    pub(super) lanes: Shared<Lane>,
    pub(super) extras: Extras,
    pub(super) head: usize,
    pub(super) sel: Selection,
    pub(super) wip: Vec<WipFile>,
    pub(super) stashes: Vec<Stash>,
    pub(super) refs: Vec<BranchRef>,
    pub(super) rebase: Option<Box<RebaseState>>,
    pub(super) hunk_staged: BTreeMap<String, BTreeMap<usize, bool>>,
    pub(super) mc: MergeChoices,
    pub(super) bottom: BottomPane,
    pub(super) sel_file: Option<SelectedFile>,
    pub(super) sel_lines: BTreeSet<String>,
    pub(super) hist: Vec<HistoryEntry>,
    pub(super) fut: Vec<HistoryEntry>,
    pub(super) summary: String,
    pub(super) desc: String,
    pub(super) amend: bool,
    pub(super) hidden: BTreeMap<usize, bool>,
    pub(super) solo: Option<usize>,
    pub(super) focus_head: bool,
    pub(super) search: String,
    pub(super) loaded: usize,
    pub(super) repo: Option<RepoMeta>,
    pub(super) diff: Option<DiffState>,
    pub(super) rp: RightPanelMode,
    pub(super) show_base: bool,
    pub(super) hook: Option<HookState>,
    pub(super) hook_failed_once: bool,
    pub(super) last_fetch: String,
    pub(super) wip_stats: WipStats,
    pub(super) tree_ui: TreeUiState,
    pub(super) layer_map: Arc<LayerMap>,
    /// The bottom pane's board, the tour position and the analysis target (results reload
    /// from the disk cache, so none is kept here).
    pub(super) analysis: AnalysisTab,
}

/// The per-tab part of [`AnalysisState`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct AnalysisTab {
    pub(super) board: Board,
    pub(super) tour_pos: TourPos,
    pub(super) target_key: Option<String>,
}

impl AnalysisTab {
    fn of(a: &AnalysisState) -> Self {
        Self {
            board: a.board,
            tour_pos: a.tour_pos,
            target_key: a.target_key.clone(),
        }
    }

    /// Puts the tab's part into `a`, resetting the rest of the tab's view; the window-wide
    /// fields (settings, key status, cache offer) stay.
    fn put(self, a: &mut AnalysisState) {
        *a = AnalysisState {
            board: self.board,
            tour_pos: self.tour_pos,
            target_key: self.target_key,
            settings: a.settings.take(),
            key_status: a.key_status.take(),
            cache_offer: a.cache_offer.take(),
            ..AnalysisState::default()
        };
    }
}

impl Slice {
    /// The active tab's slice of `s` (TS `pickSlice`).
    pub(super) fn pick(s: &AppState) -> Self {
        Self {
            commits: s.commits.clone(),
            folds: s.folds.clone(),
            lanes: s.lanes.clone(),
            extras: s.extras.clone(),
            head: s.head,
            sel: s.sel.clone(),
            wip: s.wip.clone(),
            stashes: s.stashes.clone(),
            refs: s.refs.clone(),
            rebase: s.rebase.clone(),
            hunk_staged: s.hunk_staged.clone(),
            mc: s.mc.clone(),
            bottom: s.bottom,
            sel_file: s.sel_file.clone(),
            sel_lines: s.sel_lines.clone(),
            hist: s.hist.clone(),
            fut: s.fut.clone(),
            summary: s.summary.clone(),
            desc: s.desc.clone(),
            amend: s.amend,
            hidden: s.hidden.clone(),
            solo: s.solo,
            focus_head: s.focus_head,
            search: s.search.clone(),
            loaded: s.loaded,
            repo: s.repo.clone(),
            diff: s.diff.clone(),
            rp: s.rp,
            show_base: s.show_base,
            hook: s.hook,
            hook_failed_once: s.hook_failed_once,
            last_fetch: s.last_fetch.clone(),
            wip_stats: s.wip_stats.clone(),
            tree_ui: s.tree_ui.clone(),
            layer_map: Arc::clone(&s.layer_map),
            analysis: AnalysisTab::of(&s.analysis),
        }
    }

    /// [`pick`](Self::pick) by moving instead of cloning, for callers that [`put`](Self::put)
    /// another slice right after: a tab switch or a snapshot applied to the active tab copies no
    /// history. The fields of `s` it moves out are left empty.
    pub(super) fn take(s: &mut AppState) -> Self {
        use std::mem::take;
        Self {
            commits: take(&mut s.commits),
            folds: take(&mut s.folds),
            lanes: take(&mut s.lanes),
            extras: take(&mut s.extras),
            head: s.head,
            sel: std::mem::replace(&mut s.sel, Selection::Wip),
            wip: take(&mut s.wip),
            stashes: take(&mut s.stashes),
            refs: take(&mut s.refs),
            rebase: take(&mut s.rebase),
            hunk_staged: take(&mut s.hunk_staged),
            mc: take(&mut s.mc),
            bottom: s.bottom,
            sel_file: take(&mut s.sel_file),
            sel_lines: take(&mut s.sel_lines),
            hist: take(&mut s.hist),
            fut: take(&mut s.fut),
            summary: take(&mut s.summary),
            desc: take(&mut s.desc),
            amend: s.amend,
            hidden: take(&mut s.hidden),
            solo: s.solo,
            focus_head: s.focus_head,
            search: take(&mut s.search),
            loaded: s.loaded,
            repo: take(&mut s.repo),
            diff: take(&mut s.diff),
            rp: s.rp,
            show_base: s.show_base,
            hook: take(&mut s.hook),
            hook_failed_once: s.hook_failed_once,
            last_fetch: take(&mut s.last_fetch),
            wip_stats: take(&mut s.wip_stats),
            tree_ui: {
                let nest = s.tree_ui.commit.nest_tests;
                let ui = take(&mut s.tree_ui);
                s.tree_ui.commit.nest_tests = nest;
                s.tree_ui.wip.nest_tests = nest;
                ui
            },
            layer_map: Arc::clone(&s.layer_map),
            analysis: AnalysisTab::of(&s.analysis),
        }
    }

    /// Makes this the active tab's state (TS `set({ ...slice })`).
    pub(super) fn put(self, s: &mut AppState) {
        s.commits = self.commits;
        s.folds = self.folds;
        s.lanes = self.lanes;
        s.extras = self.extras;
        s.head = self.head;
        s.sel = self.sel;
        s.wip = self.wip;
        s.stashes = self.stashes;
        s.refs = self.refs;
        s.rebase = self.rebase;
        s.hunk_staged = self.hunk_staged;
        s.mc = self.mc;
        s.bottom = self.bottom;
        s.sel_file = self.sel_file;
        s.sel_lines = self.sel_lines;
        s.hist = self.hist;
        s.fut = self.fut;
        s.summary = self.summary;
        s.desc = self.desc;
        s.amend = self.amend;
        s.hidden = self.hidden;
        s.solo = self.solo;
        s.focus_head = self.focus_head;
        s.search = self.search;
        s.loaded = self.loaded;
        s.repo = self.repo;
        s.diff = self.diff;
        s.rp = self.rp;
        s.show_base = self.show_base;
        s.hook = self.hook;
        s.hook_failed_once = self.hook_failed_once;
        s.last_fetch = self.last_fetch;
        s.wip_stats = self.wip_stats;
        // "Tests under code" is a profile setting: the window's value wins over the tab's.
        let nest = s.tree_ui.commit.nest_tests;
        s.tree_ui = self.tree_ui;
        s.tree_ui.commit.nest_tests = nest;
        s.tree_ui.wip.nest_tests = nest;
        s.layer_map = self.layer_map;
        self.analysis.put(&mut s.analysis);
    }

    /// The tab state for a snapshot of a real repository, keeping the selection and loaded
    /// details where possible (TS `sliceFromSnapshot`, merged into this slice). Returns whether
    /// the history changed: an equal one keeps its list, so the graph keeps its index.
    pub(super) fn apply_snapshot(&mut self, snap: &RepoSnapshot) -> bool {
        let history = self.commits != snap.commits || self.folds != snap.folds;
        if history {
            keep_extras(&mut self.extras, &snap.commits, &snap.folds);
        }
        let known = |id: &str| {
            snap.commits.iter().any(|c| c.id == id)
                || snap
                    .folds
                    .iter()
                    .any(|f| f.commits.iter().any(|c| c.id == id))
        };
        let sel = match &self.sel {
            Selection::Commit(id) if known(id) => self.sel.clone(),
            _ => Selection::Wip,
        };
        let sel_file = reselect(self.sel_file.clone(), &sel, &snap.wip);
        let lane_count = snap.lanes.len();
        if history {
            self.commits = snap.commits.clone().into();
            self.folds = snap.folds.clone().into();
        }
        if self.lanes != snap.lanes {
            self.lanes = snap.lanes.clone().into();
        }
        self.head = snap.head;
        self.wip.clone_from(&snap.wip);
        self.stashes.clone_from(&snap.stashes);
        self.refs.clone_from(&snap.refs);
        self.sel = sel;
        self.sel_file = sel_file;
        self.loaded = snap.loaded;
        self.hist = snap
            .journal
            .iter()
            .filter(|j| !j.undone)
            .map(|j| HistoryEntry {
                label: j.label.clone(),
                snap: None,
            })
            .collect();
        self.fut = snap
            .journal
            .iter()
            .rev()
            .filter(|j| j.undone)
            .map(|j| HistoryEntry {
                label: j.label.clone(),
                snap: None,
            })
            .collect();
        self.rebase = None;
        self.bottom = BottomPane::Diff;
        self.hidden.retain(|k, _| *k < lane_count);
        self.solo = self.solo.filter(|solo| *solo < lane_count);
        self.repo = Some(RepoMeta {
            path: snap.path.clone(),
            name: snap.name.clone(),
            head_name: snap.head_name.clone(),
            head_state: snap.head_state,
            branches: snap.branches.clone(),
            tags: snap.tags.clone(),
            remotes: snap.remotes.clone(),
            operation: snap.operation.clone(),
            conflicted: snap.conflicted.clone(),
            journal: snap.journal.clone(),
            complete: snap.complete,
        });
        history
    }

    /// The working copy of a status load: the files, the operation in progress and the
    /// conflicts, keeping the selection where possible. The history, lanes, refs and panes stay.
    pub(super) fn apply_status(&mut self, st: &StatusSnapshot) {
        self.sel_file = reselect(self.sel_file.take(), &self.sel, &st.wip);
        self.wip.clone_from(&st.wip);
        if let Some(repo) = self.repo.as_mut() {
            repo.operation.clone_from(&st.operation);
            repo.conflicted.clone_from(&st.conflicted);
        }
    }
}

/// The selected file once the working-copy files are `wip` and the selection `sel` (TS
/// `sliceFromSnapshot`): a working-copy file that is gone moves the selection to the first
/// file, one that changed side follows it, and a commit's file goes with its commit.
pub(super) fn reselect(
    mut sel_file: Option<SelectedFile>,
    sel: &Selection,
    wip: &[WipFile],
) -> Option<SelectedFile> {
    if let Some(f) = sel_file.clone().filter(|f| f.src == FileSource::Wip) {
        match wip.iter().find(|w| w.p == f.p) {
            None => {
                sel_file = match (wip.first(), sel) {
                    (Some(first), Selection::Wip) => Some(SelectedFile {
                        p: first.p.clone(),
                        s: first.s,
                        src: FileSource::Wip,
                        area: None,
                    }),
                    _ => None,
                };
            }
            Some(w) => {
                if f.area == Some(FileArea::Staged) && w.st == StageState::Unstaged {
                    sel_file = Some(SelectedFile {
                        area: Some(FileArea::Unstaged),
                        ..f
                    });
                } else if f.area != Some(FileArea::Staged) && w.st == StageState::Staged {
                    sel_file = Some(SelectedFile {
                        area: Some(FileArea::Staged),
                        ..f
                    });
                }
            }
        }
    }
    if sel_file
        .as_ref()
        .is_some_and(|f| f.src == FileSource::Commit)
        && *sel == Selection::Wip
    {
        sel_file = None;
    }
    if sel_file.is_none()
        && *sel == Selection::Wip
        && let Some(first) = wip.first()
    {
        sel_file = Some(SelectedFile {
            p: first.p.clone(),
            s: first.s,
            src: FileSource::Wip,
            area: (first.st == StageState::Staged).then_some(FileArea::Staged),
        });
    }
    sel_file
}

/// The demo repository's tab state: the prototype's starting point (TS `demoSlice`).
pub(super) fn demo_slice() -> Slice {
    Slice {
        commits: demo::make_commits().into(),
        folds: demo::folds().into(),
        lanes: demo::lanes().into(),
        extras: Extras::default(),
        head: lane::DEVELOP,
        sel: Selection::Wip,
        wip: demo::wip0(),
        stashes: demo::stash0(),
        refs: Vec::new(),
        rebase: None,
        hunk_staged: [("src/palette/rank.ts".to_owned(), [(1, true)].into())].into(),
        mc: no_choices(),
        bottom: BottomPane::Diff,
        sel_file: Some(SelectedFile {
            p: "src/palette/rank.ts".to_owned(),
            s: FileStatus::Modified,
            src: FileSource::Wip,
            area: None,
        }),
        sel_lines: BTreeSet::new(),
        hist: Vec::new(),
        fut: Vec::new(),
        summary: String::new(),
        desc: String::new(),
        amend: false,
        hidden: BTreeMap::new(),
        solo: None,
        focus_head: false,
        search: String::new(),
        loaded: 2000,
        repo: None,
        diff: None,
        rp: RightPanelMode::Auto,
        show_base: false,
        hook: None,
        hook_failed_once: false,
        last_fetch: "4 min ago".to_owned(),
        wip_stats: WipStats::default(),
        tree_ui: TreeUiState::default(),
        layer_map: Arc::new(demo::layer_map()),
        analysis: AnalysisTab::default(),
    }
}

/// An empty tab, behind the start screen (TS `emptySlice`).
pub(super) fn empty_slice() -> Slice {
    Slice {
        commits: Shared::new(),
        folds: Shared::new(),
        lanes: Shared::new(),
        head: 0,
        wip: Vec::new(),
        stashes: Vec::new(),
        hunk_staged: BTreeMap::new(),
        sel_file: None,
        loaded: 0,
        last_fetch: "never".to_owned(),
        layer_map: Arc::new(LayerMap::default_rules()),
        ..demo_slice()
    }
}

/// The demo tab (TS `DEMO_TAB`).
pub(super) fn demo_tab() -> Tab {
    Tab {
        id: "demo".to_owned(),
        name: "gitaverse-demo".to_owned(),
        kind: TabKind::Repo,
        path: None,
        repo_id: None,
    }
}

/// The start tab of a new window or a new tab (TS `{ id, name: 'New tab', kind: 'start' }`).
pub(super) fn start_tab(id: String) -> Tab {
    Tab {
        id,
        name: "New tab".to_owned(),
        kind: TabKind::Start,
        path: None,
        repo_id: None,
    }
}

/// The initial state of a window (TS `initialState`): with a bridge, one start tab over an
/// empty tab state ([`AppState::start_screen`]); without one, the demo repository plus a
/// `linux` tab that is still loading.
pub fn initial_state(with_bridge: bool) -> AppState {
    let mut s = AppState::start_screen();
    if with_bridge {
        empty_slice().put(&mut s);
        s.tabs = vec![start_tab("start".to_owned())];
    } else {
        demo_slice().put(&mut s);
        s.tabs = vec![
            demo_tab(),
            Tab {
                id: "linux".to_owned(),
                name: "linux".to_owned(),
                kind: TabKind::Loading,
                path: None,
                repo_id: None,
            },
        ];
    }
    s
}

/// The part of the state that Undo/Redo restores (TS `snapshotOf`): an independent copy.
pub fn snapshot_of(s: &AppState) -> Snapshot {
    Snapshot {
        commits: s.commits.clone(),
        folds: s.folds.clone(),
        lanes: s.lanes.clone(),
        wip: s.wip.clone(),
        stashes: s.stashes.clone(),
        refs: s.refs.clone(),
        rebase: s.rebase.clone(),
        head: s.head,
        hunk_staged: s.hunk_staged.clone(),
        mc: s.mc.clone(),
        bottom: s.bottom,
        sel: s.sel.clone(),
    }
}

/// Puts a snapshot's fields back into `s` (TS `set({ ...snap })`).
pub fn restore_snapshot(s: &mut AppState, snap: Snapshot) {
    s.commits = snap.commits;
    s.folds = snap.folds;
    s.lanes = snap.lanes;
    s.wip = snap.wip;
    s.stashes = snap.stashes;
    s.refs = snap.refs;
    s.rebase = snap.rebase;
    s.head = snap.head;
    s.hunk_staged = snap.hunk_staged;
    s.mc = snap.mc;
    s.bottom = snap.bottom;
    s.sel = snap.sel;
}

/// Keeps what was already loaded for the commits of `next` and its `folds` (files, body, size,
/// signature) across a refresh, and drops what was loaded for commits that are gone (TS
/// `mergeCommits`, which copied it into the new list; here it stays in [`Extras`] beside it).
pub(super) fn keep_extras(extras: &mut Extras, next: &[Commit], folds: &[Fold]) {
    if extras.is_empty() {
        return;
    }
    let ids: HashSet<&str> = next
        .iter()
        .chain(folds.iter().flat_map(|f| f.commits.iter()))
        .map(|c| c.id.as_str())
        .collect();
    extras.retain(|id| ids.contains(id));
}
