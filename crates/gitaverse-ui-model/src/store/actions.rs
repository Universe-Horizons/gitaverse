//! Undo/redo, selection, staging, commit, remotes and stash (TS store sections of the same
//! names).

use std::collections::BTreeMap;

use super::slice::{restore_snapshot, snapshot_of};
use super::{AppStore, RunOptions, file_name};
use crate::bridge::{BridgeError, HunkSelection, PathSet, PullStrategy, RepoOp, SetUpstream};
use crate::demo::{diff_for, files_for};
use crate::graph::{head_of, lane_commits, next_seq};
use crate::state::{
    BottomPane, Confirm, FileArea, FileSource, HistoryEntry, HookState, Modal, PullMode,
    RightPanelMode, SelectedFile, Selection, ToastAction, ToastOptions,
};
use crate::types::{Commit, FileChange, StageState, WipFile};

/// The selected file for a working-copy file (TS `{ p, s, src: 'wip', area? }` with the staged
/// side for a staged file).
fn wip_selection(f: &WipFile) -> SelectedFile {
    SelectedFile {
        p: f.p.clone(),
        s: f.s,
        src: FileSource::Wip,
        area: (f.st == StageState::Staged).then_some(FileArea::Staged),
    }
}

impl AppStore {
    // ------------------------------------------------------------------ undo / redo

    /// Undoes the last change (TS `undo`): the demo restores its snapshot; a real repository
    /// asks the core to undo its last journal entry.
    pub fn undo(&self) {
        let s = self.state();
        let Some(e) = s.hist.last() else {
            self.info("Nothing to undo");
            return;
        };
        let label = e.label.clone();
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Undo,
                RunOptions::new("Undoing")
                    .done(format!("Undone: {label}"))
                    .icon("undo"),
            );
            return;
        }
        let restored = self.update(|s| {
            let current = snapshot_of(s);
            let Some(snap) = s.hist.pop().and_then(|e| e.snap) else {
                return false;
            };
            restore_snapshot(s, *snap);
            s.fut.push(HistoryEntry {
                label: label.clone(),
                snap: Some(Box::new(current)),
            });
            true
        });
        if restored {
            self.toast(format!("Undone: {label}"), ToastOptions::with_icon("undo"));
        }
    }

    /// Redoes the last undone change (TS `redo`).
    pub fn redo(&self) {
        let s = self.state();
        let Some(e) = s.fut.last() else {
            self.info("Nothing to redo");
            return;
        };
        let label = e.label.clone();
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Redo,
                RunOptions::new("Redoing")
                    .done(format!("Redone: {label}"))
                    .icon("redo"),
            );
            return;
        }
        let restored = self.update(|s| {
            let current = snapshot_of(s);
            let Some(snap) = s.fut.pop().and_then(|e| e.snap) else {
                return false;
            };
            restore_snapshot(s, *snap);
            s.hist.push(HistoryEntry {
                label: label.clone(),
                snap: Some(Box::new(current)),
            });
            true
        });
        if restored {
            self.toast(format!("Redone: {label}"), ToastOptions::with_icon("redo"));
        }
    }

    // ------------------------------------------------------------------ selection

    /// Selects a commit with its first file and scrolls to it (TS `select`); a real commit's
    /// details load in the background. Unknown ids are ignored.
    pub fn select(&self, id: &str) {
        let s = self.state();
        let Some(c) = s.commit(id).map(|c| s.detailed(c).into_owned()) else {
            return;
        };
        let f = files_for(&c).into_iter().next();
        self.set(|s| {
            s.sel = Selection::Commit(c.id.clone());
            s.rp = RightPanelMode::Auto;
            s.sel_file = f.map(|f| SelectedFile {
                p: f.p,
                s: f.s,
                src: FileSource::Commit,
                area: None,
            });
            s.bottom = BottomPane::Diff;
            s.sel_lines.clear();
        });
        self.scroll_to(&Selection::Commit(s.drawn_id(&c.id).to_owned()));
        self.analysis_selection_changed();
        if self.real().is_some() {
            if c.files.is_some() {
                self.spawn(self.load_diff());
            } else {
                // The diff waits for the details: a diff load still running is stale.
                self.cancel_load(super::Load::Diff);
                self.set(|s| s.diff = None);
                self.spawn(self.load_details(c.id));
            }
        }
    }

    /// Selects the working changes and their first file (TS `selectWip`); during the scripted
    /// rebase it shows the merge tool.
    pub fn select_wip(&self) {
        let s = self.state();
        let rebasing = s.rebase.is_some();
        let f = if rebasing { None } else { s.wip.first() };
        let sel_file = f.map(wip_selection);
        self.set(|s| {
            s.sel = Selection::Wip;
            s.rp = RightPanelMode::Auto;
            s.sel_file = sel_file;
            s.bottom = if rebasing {
                BottomPane::Merge
            } else {
                BottomPane::Diff
            };
            s.sel_lines.clear();
        });
        self.scroll_to(&Selection::Wip);
        self.analysis_selection_changed();
        self.spawn(self.load_diff());
        // Changes made while a commit was shown were not counted: count again.
        self.spawn(self.load_wip_stats());
    }

    /// Selects a file of the working copy or of the selected commit (TS `selectFile`); `area`
    /// picks the staged or unstaged side of a working-copy file. Asking for a file asks for its
    /// diff, so a hidden bottom pane comes back.
    pub fn select_file(&self, f: &FileChange, src: FileSource, area: Option<FileArea>) {
        self.set(|s| s.bottom_open = true);
        self.show_file(f, src, area);
    }

    /// [`AppStore::select_file`] for a file the app chose by itself: a hidden bottom pane stays
    /// hidden.
    pub(super) fn show_file(&self, f: &FileChange, src: FileSource, area: Option<FileArea>) {
        let selected = SelectedFile {
            p: f.p.clone(),
            s: f.s,
            src,
            area,
        };
        self.set(|s| {
            s.sel_file = Some(selected);
            s.bottom = BottomPane::Diff;
            s.sel_lines.clear();
        });
        self.spawn(self.load_diff());
    }

    /// Selects or unselects a diff line, keyed `hunk:line` (TS `toggleLine`).
    pub fn toggle_line(&self, key: &str) {
        self.set(|s| {
            if !s.sel_lines.remove(key) {
                s.sel_lines.insert(key.to_owned());
            }
        });
    }

    // ------------------------------------------------------------------ staging

    /// Stages (`Staged`) or unstages (`Unstaged`) a file (TS `setStage`; `Partial` is treated
    /// as staging).
    pub fn set_stage(&self, p: &str, st: StageState) {
        let stage = st != StageState::Unstaged;
        if self.real().is_some() {
            let paths = PathSet::Paths(vec![p.to_owned()]);
            let op = if stage {
                RepoOp::Stage { paths }
            } else {
                RepoOp::Unstage { paths }
            };
            self.run_detached(
                op,
                RunOptions::new(format!(
                    "{} {}",
                    if stage { "Staging" } else { "Unstaging" },
                    file_name(p)
                )),
            );
            return;
        }
        let st = if stage {
            StageState::Staged
        } else {
            StageState::Unstaged
        };
        self.mutate(
            &format!(
                "{} {}",
                if stage { "stage" } else { "unstage" },
                file_name(p)
            ),
            |s| {
                for f in s.wip.iter_mut().filter(|f| f.p == p) {
                    f.st = st;
                }
                let hunks: BTreeMap<usize, bool> = if stage {
                    [(0, true), (1, true)].into()
                } else {
                    BTreeMap::new()
                };
                s.hunk_staged.insert(p.to_owned(), hunks);
                true
            },
        );
    }

    /// Stages every change (TS `stageAll`).
    pub fn stage_all(&self) {
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Stage {
                    paths: PathSet::All,
                },
                RunOptions::new("Staging all changes"),
            );
            return;
        }
        self.mutate("stage all", |s| {
            for f in &mut s.wip {
                f.st = StageState::Staged;
            }
            true
        });
    }

    /// Unstages every change (TS `unstageAll`).
    pub fn unstage_all(&self) {
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Unstage {
                    paths: PathSet::All,
                },
                RunOptions::new("Unstaging all changes"),
            );
            return;
        }
        self.mutate("unstage all", |s| {
            for f in &mut s.wip {
                f.st = StageState::Unstaged;
            }
            s.hunk_staged.clear();
            true
        });
    }

    /// Asks to discard the working-copy changes of a file (TS `discard`); Undo brings them
    /// back.
    pub fn discard(&self, p: &str) {
        let name = file_name(p).to_owned();
        let real = self.real().is_some();
        let body = if real {
            format!(
                "The working-copy changes in {p} will be thrown away (a new file is deleted). Undo (Ctrl+Z) brings them back."
            )
        } else {
            format!(
                "The working-copy changes in {p} will be thrown away. You can bring them back with Undo (Ctrl+Z) until you close this repository."
            )
        };
        let path = p.to_owned();
        let label = name.clone();
        let run = self.callback(move |store| {
            if real {
                store.run_detached(
                    RepoOp::Discard {
                        paths: vec![path.clone()],
                    },
                    RunOptions::new(format!("Discarding {label}"))
                        .done(format!("Discarded changes to {label}"))
                        .undoable(),
                );
                return;
            }
            store.mutate(&format!("discard {label}"), |s| {
                s.wip.retain(|f| f.p != path);
                s.sel_file = None;
                true
            });
            store.toast(
                format!("Discarded changes to {label}"),
                ToastOptions::default().and_undo(),
            );
        });
        self.confirm(Confirm {
            title: format!("Discard changes to {name}?"),
            body,
            lost: Vec::new(),
            label: "Discard changes".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Discards one hunk of the selected working file (TS `discardHunk`; the demo discards the
    /// whole file).
    pub fn discard_hunk(&self, hi: usize) {
        let Some(f) = self.state().sel_file.clone() else {
            return;
        };
        if self.real().is_none() {
            self.discard(&f.p);
            return;
        }
        let path = f.p.clone();
        let run = self.callback(move |store| {
            store.run_detached(
                RepoOp::DiscardHunks {
                    path: path.clone(),
                    hunks: vec![HunkSelection {
                        hunk: hi,
                        lines: None,
                    }],
                },
                RunOptions::new("Discarding hunk")
                    .done("Discarded the hunk")
                    .undoable(),
            );
        });
        self.confirm(Confirm {
            title: "Discard this hunk?".to_owned(),
            body: format!(
                "The change is removed from {}. Undo (Ctrl+Z) brings it back.",
                f.p
            ),
            lost: Vec::new(),
            label: "Discard hunk".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Stages (or, on the staged side, unstages) one hunk of the selected file (TS
    /// `stageHunk`; the demo toggles the hunk).
    pub fn stage_hunk(&self, hi: usize) {
        let s = self.state();
        let Some(f) = s.sel_file.clone() else {
            return;
        };
        if self.real().is_some() {
            let staged = f.area == Some(FileArea::Staged);
            let hunks = vec![HunkSelection {
                hunk: hi,
                lines: None,
            }];
            let op = if staged {
                RepoOp::UnstageHunks { path: f.p, hunks }
            } else {
                RepoOp::StageHunks { path: f.p, hunks }
            };
            self.run_detached(
                op,
                RunOptions::new(if staged {
                    "Unstaging hunk"
                } else {
                    "Staging hunk"
                }),
            );
            return;
        }
        let mut cur = s.hunk_staged.get(&f.p).cloned().unwrap_or_default();
        let now = !cur.get(&hi).copied().unwrap_or(false);
        cur.insert(hi, now);
        let n = cur.values().filter(|v| **v).count();
        let total = diff_for(&f.p, f.s).len();
        let st = if n == 0 {
            StageState::Unstaged
        } else if n >= total {
            StageState::Staged
        } else {
            StageState::Partial
        };
        self.mutate(
            &format!("{} hunk", if now { "stage" } else { "unstage" }),
            |s| {
                s.hunk_staged.insert(f.p.clone(), cur);
                for w in s.wip.iter_mut().filter(|w| w.p == f.p) {
                    w.st = st;
                }
                true
            },
        );
    }

    /// Stages (or unstages) the selected diff lines of the selected file (TS `stageLines`).
    pub fn stage_lines(&self) {
        let s = self.state();
        let Some(f) = s.sel_file.clone() else {
            return;
        };
        let n = s.sel_lines.len();
        if self.real().is_some() {
            let mut by_hunk: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for key in &s.sel_lines {
                let Some((hunk, line)) = key.split_once(':') else {
                    continue;
                };
                let (Ok(hunk), Ok(line)) = (hunk.parse::<usize>(), line.parse::<usize>()) else {
                    continue;
                };
                by_hunk.entry(hunk).or_default().push(line);
            }
            let hunks: Vec<HunkSelection> = by_hunk
                .into_iter()
                .map(|(hunk, mut lines)| {
                    lines.sort_unstable();
                    HunkSelection {
                        hunk,
                        lines: Some(lines),
                    }
                })
                .collect();
            let staged = f.area == Some(FileArea::Staged);
            self.set(|s| s.sel_lines.clear());
            let name = file_name(&f.p).to_owned();
            let op = if staged {
                RepoOp::UnstageHunks { path: f.p, hunks }
            } else {
                RepoOp::StageHunks { path: f.p, hunks }
            };
            self.run_detached(
                op,
                RunOptions::new(format!(
                    "{} {n} lines",
                    if staged { "Unstaging" } else { "Staging" }
                ))
                .done(format!(
                    "{} {n} lines of {name}",
                    if staged { "Unstaged" } else { "Staged" }
                ))
                .undoable(),
            );
            return;
        }
        self.mutate(&format!("stage {n} lines"), |s| {
            s.sel_lines.clear();
            for w in s
                .wip
                .iter_mut()
                .filter(|w| w.p == f.p && w.st == StageState::Unstaged)
            {
                w.st = StageState::Partial;
            }
            true
        });
        self.toast(
            format!("Staged {n} lines of {}", file_name(&f.p)),
            ToastOptions::default().and_undo(),
        );
    }

    // ------------------------------------------------------------------ commit

    /// Commits the staged changes with the commit form's message, then pushes when `and_push`
    /// (TS `commit`). The demo runs a pre-commit hook first, which fails once so its failure
    /// state can be seen.
    pub fn commit(&self, and_push: bool) {
        let s = self.state();
        if s.rebase.is_some() {
            self.info("Finish or abort the rebase first");
            return;
        }
        let staged = s.wip.iter().any(|f| f.st != StageState::Unstaged);
        if !staged && !s.amend {
            self.info(
                "Nothing staged — press S on a file or Ctrl+Shift+Enter to stage all and commit",
            );
            return;
        }
        if s.summary.trim().is_empty() {
            self.info("Write a summary first");
            return;
        }
        if self.real().is_some() {
            self.real_commit(and_push);
            return;
        }
        if !s.skip_hooks {
            self.set(|s| {
                s.hook = Some(HookState {
                    running: true,
                    failed: false,
                });
            });
            self.after(1100, move |store| {
                if store.state().hook_failed_once {
                    store.set(|s| s.hook = None);
                    store.do_commit(and_push);
                } else {
                    store.set(|s| {
                        s.hook = Some(HookState {
                            running: false,
                            failed: true,
                        });
                        s.hook_failed_once = true;
                    });
                }
            });
            return;
        }
        self.do_commit(and_push);
    }

    fn real_commit(&self, and_push: bool) {
        let s = self.state();
        let summary = s.summary.trim().to_owned();
        let body = s.desc.trim();
        let message = if body.is_empty() {
            summary.clone()
        } else {
            format!("{summary}\n\n{body}")
        };
        let run = self.run(
            RepoOp::Commit {
                message,
                amend: s.amend,
                no_verify: s.skip_hooks,
            },
            RunOptions::new(if s.skip_hooks {
                "Committing"
            } else {
                "Committing · running hooks"
            })
            .done(format!(
                "{} \"{summary}\"",
                if s.amend { "Amended" } else { "Committed" }
            ))
            .undoable(),
        );
        let me = self.me.clone();
        self.spawn(async move {
            if run.await.is_none() {
                return;
            }
            let Some(store) = me.upgrade() else {
                return;
            };
            store.set(|s| {
                s.summary.clear();
                s.desc.clear();
                s.amend = false;
            });
            if and_push {
                store.push();
            }
        });
    }

    /// Commits in the demo without the hook (TS `doCommit`): a new commit on HEAD's lane, or
    /// the head commit amended.
    pub fn do_commit(&self, and_push: bool) {
        let s0 = self.state();
        let msg = s0.summary.trim().to_owned();
        let amended = s0.amend;
        let id = self.new_id();
        let now = self.now_ms();
        self.mutate(&format!("commit \"{msg}\""), |s| {
            let h = head_of(&s.commits, s.head).cloned();
            let files: Vec<FileChange> = s
                .wip
                .iter()
                .filter(|f| f.st != StageState::Unstaged)
                .map(|f| FileChange {
                    p: f.p.clone(),
                    s: f.s,
                })
                .collect();
            if let (Some(h), true) = (&h, s.amend) {
                for c in s.commits.iter_mut().filter(|c| c.id == h.id) {
                    let mut all = files_for(c);
                    all.extend(files.iter().cloned());
                    c.msg.clone_from(&msg);
                    c.body.clone_from(&s.desc);
                    c.files = Some(all);
                }
            } else {
                let commit = Commit {
                    id: id.clone(),
                    lane: s.head,
                    parents: h.iter().map(|h| h.id.clone()).collect(),
                    msg: msg.clone(),
                    body: s.desc.clone(),
                    author: "AR".to_owned(),
                    seq: next_seq(&s.commits),
                    ts: now,
                    committed: None,
                    tags: Vec::new(),
                    co: Vec::new(),
                    files: Some(files),
                    churn: None,
                    signed: None,
                };
                s.commits.push(commit);
            }
            s.wip.retain(|f| f.st != StageState::Staged);
            for f in &mut s.wip {
                f.st = StageState::Unstaged;
            }
            s.hunk_staged.clear();
            if !s.amend
                && let Some(l) = s.lanes.get_mut(s.head)
            {
                l.ahead += 1;
            }
            s.summary.clear();
            s.desc.clear();
            s.amend = false;
            s.hook = None;
            true
        });
        self.toast(
            format!(
                "{} \"{msg}\"",
                if amended { "Amended" } else { "Committed" }
            ),
            ToastOptions::with_icon("check_circle").and_undo(),
        );
        if and_push {
            self.push();
        }
    }

    /// Runs the failed pre-commit hook again (TS `retryHook`).
    pub fn retry_hook(&self) {
        self.set(|s| s.hook = None);
        self.commit(false);
    }

    /// Commits with `--no-verify` after the hook failed (TS `commitWithoutHooks`).
    pub fn commit_without_hooks(&self) {
        self.set(|s| {
            s.hook = None;
            s.skip_hooks = true;
        });
        self.do_commit(false);
    }

    /// Turns amend on (filling the summary with the head commit's message) or off (TS
    /// `toggleAmend`).
    pub fn toggle_amend(&self) {
        self.set(|s| {
            let head = head_of(&s.commits, s.head).map(|h| h.msg.clone());
            s.summary = match (s.amend, head) {
                (false, Some(msg)) => msg,
                _ => String::new(),
            };
            s.amend = !s.amend;
        });
    }

    // ------------------------------------------------------------------ remotes

    /// Fetches all remotes (TS `fetch`); does nothing while an operation runs.
    pub fn fetch(&self) {
        if self.state().op.is_some() {
            return;
        }
        if self.real().is_some() {
            let run = self.run(
                RepoOp::Fetch,
                RunOptions::new("Fetching all remotes")
                    .done("Fetched all remotes")
                    .icon("sync"),
            );
            let me = self.me.clone();
            self.spawn(async move {
                if run.await.is_some()
                    && let Some(store) = me.upgrade()
                {
                    store.set(|s| "just now".clone_into(&mut s.last_fetch));
                }
            });
            return;
        }
        self.run_op("Fetching origin, upstream".to_owned(), 1600, |store| {
            store.set(|s| "just now".clone_into(&mut s.last_fetch));
        });
    }

    /// Pulls the checked-out branch from its upstream, in the default pull mode (TS `pull`).
    pub fn pull(&self) {
        let s = self.state();
        let Some(l) = s.lanes.get(s.head).cloned() else {
            return;
        };
        if s.rebase.is_some() {
            self.info("Finish or abort the rebase first");
            return;
        }
        if self.real().is_some() {
            let Some(up) = l.up.clone() else {
                self.toast(
                    format!("{} has no upstream branch to pull from.", l.name),
                    ToastOptions::with_icon("info"),
                );
                return;
            };
            let mode = match s.pull_mode {
                PullMode::FfOnly => PullStrategy::FfOnly,
                PullMode::Rebase => PullStrategy::Rebase,
                PullMode::Ff => PullStrategy::Auto,
            };
            self.run_detached(
                RepoOp::Pull { mode },
                RunOptions::new(format!("Pulling {} from {up}", l.name))
                    .done(format!("Pulled {up} into {}", l.name))
                    .icon("south")
                    .undoable(),
            );
            return;
        }
        if l.behind == 0 {
            let name = l.name.clone();
            self.run_op(format!("Pulling {}", l.name), 900, move |store| {
                store.toast(
                    format!("{name} is already up to date"),
                    ToastOptions::with_icon("check_circle"),
                );
            });
            return;
        }
        let mode = s.pull_mode;
        self.run_op(
            format!("Pulling {} from origin", l.name),
            1300,
            move |store| {
                let id = store.new_id();
                let ts = store.now_ms() - 3_600_000;
                store.mutate(&format!("pull {}", l.name), |s| {
                    let li = s.head;
                    let Some(rem) = s
                        .lanes
                        .get(li)
                        .and_then(|lane| lane.remote.as_deref())
                        .and_then(|r| s.commits.iter().find(|c| c.id == r))
                        .cloned()
                    else {
                        return false;
                    };
                    let local: Vec<Commit> = lane_commits(&s.commits, li)
                        .into_iter()
                        .filter(|c| c.seq > rem.seq)
                        .cloned()
                        .collect();
                    let mut mx = next_seq(&s.commits);
                    let up = Commit {
                        id: id.clone(),
                        lane: li,
                        parents: vec![rem.id.clone()],
                        msg: "Palette: recent commands section".to_owned(),
                        author: "PN".to_owned(),
                        seq: mx,
                        ts,
                        ..Commit::default()
                    };
                    let mut prev = up.id.clone();
                    let moved: Vec<Commit> = local
                        .iter()
                        .map(|c| {
                            mx += 1;
                            let n = Commit {
                                parents: vec![prev.clone()],
                                seq: mx,
                                committed: Some(ts),
                                ..c.clone()
                            };
                            prev.clone_from(&c.id);
                            n
                        })
                        .collect();
                    s.commits.retain(|c| !local.iter().any(|l| l.id == c.id));
                    s.commits.push(up);
                    s.commits.extend(moved);
                    if let Some(lane) = s.lanes.get_mut(li) {
                        lane.behind = 0;
                        lane.remote = Some(id.clone());
                    }
                    true
                });
                store.toast(
                    format!(
                        "Pulled 1 commit · rebased {} local commit ({})",
                        l.ahead,
                        if mode == PullMode::Rebase {
                            "rebase"
                        } else {
                            "fast-forward if possible"
                        }
                    ),
                    ToastOptions::with_icon("south").and_undo(),
                );
            },
        );
    }

    fn push_rejected(&self, name: &str, detail: String) {
        let fix = if detail.is_empty() {
            "Pull first, or force push with lease if you rewrote history on purpose.".to_owned()
        } else {
            detail
        };
        self.error(
            format!("Push of {name} was rejected."),
            ToastOptions::default()
                .and_fix(fix)
                .and_actions(self.rejected_actions("Pull")),
        );
    }

    /// The buttons of a rejected push: pull, or force push with lease.
    fn rejected_actions(&self, pull_label: &str) -> Vec<ToastAction> {
        vec![
            ToastAction {
                label: pull_label.to_owned(),
                run: self.callback(AppStore::pull),
            },
            ToastAction {
                label: "Force push with lease…".to_owned(),
                run: self.callback(|store| store.open_modal(Modal::ForcePush)),
            },
        ]
    }

    /// Pushes the checked-out branch (TS `push`); a branch without upstream asks where to
    /// push, a rejected push offers pull or force push.
    pub fn push(&self) {
        let s = self.state();
        let Some(l) = s.lanes.get(s.head).cloned() else {
            return;
        };
        if s.rebase.is_some() {
            self.info("Finish or abort the rebase first");
            return;
        }
        let Some(up) = l.up.clone() else {
            self.set(|s| {
                s.modal = Some(Modal::PushUpstream);
                s.new_branch.clone_from(&l.name);
            });
            return;
        };
        if self.real().is_some() {
            let name = l.name.clone();
            let mut o = RunOptions::new(format!("Pushing {} to {up}", l.name))
                .done(format!("Pushed {} to {up}", l.name))
                .icon("cloud_done");
            o.on_fail = Some(Box::new(move |store: &AppStore, e: BridgeError| {
                store.push_rejected(&name, e.message);
            }));
            self.run_detached(
                RepoOp::Push {
                    force: false,
                    set_upstream: None,
                },
                o,
            );
            return;
        }
        if l.behind > 0 {
            self.toast(
                format!(
                    "Push rejected — origin/{} has {} commit you don't have.",
                    l.name, l.behind
                ),
                ToastOptions::error()
                    .and_fix(
                        "Pull first, or force push with lease if you rewrote history on purpose.",
                    )
                    .and_actions(self.rejected_actions("Pull (rebase)")),
            );
            return;
        }
        if l.ahead == 0 {
            self.info(format!("{} is already pushed", l.name));
            return;
        }
        let name = l.name.clone();
        self.run_op(
            format!("Pushing {} → origin · writing objects", l.name),
            1500,
            move |store| {
                store.mutate(&format!("push {name}"), |s| {
                    let head = head_of(&s.commits, s.head).map(|c| c.id.clone());
                    if let Some(lane) = s.lanes.get_mut(s.head) {
                        lane.ahead = 0;
                        if head.is_some() {
                            lane.remote = head;
                        }
                    }
                    true
                });
                store.toast(
                    format!("Pushed {name} to origin"),
                    ToastOptions::with_icon("cloud_done"),
                );
            },
        );
    }

    /// Force-pushes the checked-out branch with lease (TS `forcePush`).
    pub fn force_push(&self) {
        let s = self.state();
        let Some(l) = s.lanes.get(s.head).cloned() else {
            return;
        };
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Push {
                    force: true,
                    set_upstream: None,
                },
                RunOptions::new(format!("Force pushing {} (with lease)", l.name))
                    .done(format!("Force-pushed {} with lease", l.name))
                    .icon("cloud_done"),
            );
            return;
        }
        let name = l.name.clone();
        self.run_op(
            format!("Force pushing {} (with lease)", l.name),
            1500,
            move |store| {
                store.mutate(&format!("force push {name}"), |s| {
                    let head = head_of(&s.commits, s.head).map(|c| c.id.clone());
                    if let Some(lane) = s.lanes.get_mut(s.head) {
                        lane.ahead = 0;
                        lane.behind = 0;
                        if head.is_some() {
                            lane.remote = head;
                        }
                    }
                    true
                });
                store.toast(
                    format!(
                        "Force-pushed {name} with lease — origin matched what you last fetched"
                    ),
                    ToastOptions::with_icon("cloud_done"),
                );
            },
        );
    }

    /// Pushes the checked-out branch to a new remote branch named by the dialog and sets it as
    /// upstream (TS `pushUpstream`).
    pub fn push_upstream(&self) {
        let s = self.state();
        let name = s.new_branch.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            let remote = s.push_remote.clone();
            self.run_detached(
                RepoOp::Push {
                    force: false,
                    set_upstream: Some(SetUpstream {
                        remote: remote.clone(),
                        branch: name.clone(),
                    }),
                },
                RunOptions::new(format!("Pushing {name} → {remote} (new branch)"))
                    .done(format!("Created {remote}/{name} and set it as upstream"))
                    .icon("cloud_done"),
            );
            return;
        }
        self.run_op(
            format!("Pushing {name} → origin (new branch)"),
            1300,
            move |store| {
                store.mutate(&format!("push {name}"), |s| {
                    let head = head_of(&s.commits, s.head).map(|c| c.id.clone());
                    if let Some(lane) = s.lanes.get_mut(s.head) {
                        lane.up = Some(format!("origin/{name}"));
                        lane.ahead = 0;
                        if head.is_some() {
                            lane.remote = head;
                        }
                    }
                    true
                });
                store.toast(
                    format!("Created origin/{name} and set it as upstream"),
                    ToastOptions::with_icon("cloud_done"),
                );
            },
        );
    }

    // ------------------------------------------------------------------ stash

    /// Stashes every local change (TS `stash`).
    pub fn stash(&self) {
        let s = self.state();
        if s.wip.is_empty() {
            self.info("No local changes to stash");
            return;
        }
        let n = s.wip.len();
        if self.real().is_some() {
            self.run_detached(
                RepoOp::StashPush { message: None },
                RunOptions::new("Stashing changes")
                    .done(format!("Stashed {n} files"))
                    .icon("inventory_2")
                    .undoable(),
            );
            return;
        }
        let Some(h) = head_of(&s.commits, s.head).cloned() else {
            return;
        };
        self.mutate("stash changes", |s| {
            let msg = format!("WIP on {}: {}", s.lane_name(s.head), h.msg);
            let files = std::mem::take(&mut s.wip);
            s.stashes.insert(
                0,
                crate::types::Stash {
                    base: h.id.clone(),
                    msg,
                    files,
                },
            );
            s.sel_file = None;
            true
        });
        self.toast(
            format!("Stashed {n} files"),
            ToastOptions::with_icon("inventory_2").and_undo(),
        );
    }

    /// Pops stash `i` (TS `pop`).
    pub fn pop(&self, i: usize) {
        let Some(st) = self.state().stashes.get(i).cloned() else {
            self.info("No stashes");
            return;
        };
        if self.real().is_some() {
            self.run_detached(
                RepoOp::StashPop { index: i },
                RunOptions::new("Popping stash")
                    .done(format!("Popped \"{}\"", st.msg))
                    .icon("unarchive")
                    .undoable(),
            );
            return;
        }
        self.mutate("pop stash", |s| {
            if i < s.stashes.len() {
                s.stashes.remove(i);
            }
            let add: Vec<WipFile> = st
                .files
                .iter()
                .filter(|f| !s.wip.iter().any(|w| w.p == f.p))
                .cloned()
                .collect();
            s.wip.extend(add);
            true
        });
        self.toast(
            format!("Popped \"{}\"", st.msg),
            ToastOptions::with_icon("unarchive").and_undo(),
        );
    }

    /// Pops the latest stash (TS `popTop`).
    pub fn pop_top(&self) {
        self.pop(0);
    }

    /// Asks to drop stash `i` (TS `dropStash`).
    pub fn drop_stash(&self, i: usize) {
        let Some(st) = self.state().stashes.get(i).cloned() else {
            return;
        };
        let run = self.callback(move |store| {
            if store.real().is_some() {
                store.run_detached(
                    RepoOp::StashDrop { index: i },
                    RunOptions::new("Dropping stash")
                        .done("Dropped stash")
                        .undoable(),
                );
                return;
            }
            store.mutate("drop stash", |s| {
                if i >= s.stashes.len() {
                    return false;
                }
                s.stashes.remove(i);
                true
            });
            store.toast("Dropped stash", ToastOptions::default().and_undo());
        });
        self.confirm(Confirm {
            title: "Drop stash?".to_owned(),
            body: format!(
                "\"{}\" will be deleted. Undo (Ctrl+Z) brings it back.",
                st.msg
            ),
            lost: Vec::new(),
            label: "Drop stash".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }
}
