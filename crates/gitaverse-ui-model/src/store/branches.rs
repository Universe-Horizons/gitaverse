//! Branches, merge and rebase, interactive rebase, commit actions, pull requests and clone (TS
//! store sections of the same names).

use std::collections::HashSet;

use super::slice::snapshot_of;
use super::{AppStore, RunOptions, Slot, Tick, percent};
use crate::bridge::{CheckoutPolicy, RepoOp, ResetMode};
use crate::demo::{files_for, lane, sha, short_sha};
use crate::graph::{head_of, lane_commits, next_seq};
use crate::merge::{all_resolved, no_choices};
use crate::rebase::{plan_rebase, replay_lane};
use crate::state::{
    BottomPane, Confirm, Modal, PrForm, RebaseAction, RebaseState, RightPanelMode, Selection,
    ToastAction, ToastOptions, TodoItem,
};
use crate::types::{BranchRef, Commit, LaneKind, StageState, WipFile};

/// What happens to local changes when checking out with a dirty working copy (TS
/// `'stash' | 'bring'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckoutMode {
    /// `stash`: stash them first.
    Stash,
    /// `bring`: carry them along.
    Bring,
}

/// A step of a real repository's merge, rebase, cherry-pick or revert (TS
/// `'continue' | 'skip' | 'abort'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SequencerStep {
    /// `continue`.
    Continue,
    /// `skip`.
    Skip,
    /// `abort`.
    Abort,
}

impl ResetMode {
    /// The TS name (`soft`, `mixed`, `hard`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Mixed => "mixed",
            Self::Hard => "hard",
        }
    }

    /// The name with a capital (`Soft`, `Mixed`, `Hard`), as dialogs and toasts show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => "Soft",
            Self::Mixed => "Mixed",
            Self::Hard => "Hard",
        }
    }
}

impl AppStore {
    /// What `git checkout` gets for a lane (TS `checkoutTarget`): the branch name, the local
    /// name of a remote-only branch (which creates the tracking branch), or `None` when the
    /// lane is not one branch (merged history, branches without a lane, detached HEAD).
    pub fn checkout_target(&self, li: usize) -> Option<String> {
        let s = self.state();
        let l = s.lanes.get(li)?;
        match l.kind {
            Some(LaneKind::Merged | LaneKind::Overflow | LaneKind::Detached) => None,
            Some(LaneKind::Remote) => Some(
                l.name
                    .split_once('/')
                    .map_or_else(String::new, |(_, rest)| rest.to_owned()),
            ),
            _ => Some(l.name.clone()),
        }
    }

    /// Checks out lane `li` (TS `checkout`); with local changes it asks what to do with them.
    pub fn checkout(&self, li: usize) {
        let s = self.state();
        if s.rebase.is_some() {
            self.info("Finish or abort the rebase first");
            return;
        }
        if li == s.head {
            return;
        }
        let real = self.real().is_some();
        if real && self.checkout_target(li).is_none() {
            self.toast(
                "That line is not one branch. Pick a commit and use \"Create branch here\".",
                ToastOptions::with_icon("info"),
            );
            return;
        }
        if let Some(target) = self.checkout_target(li)
            && self.held_by_worktree(&target)
        {
            return;
        }
        if !s.wip.is_empty() {
            self.set(|s| {
                s.modal = Some(Modal::Checkout);
                s.co_target = Some(li);
            });
            return;
        }
        let name = s.lane_name(li).to_owned();
        if real {
            self.checkout_branch(
                &self.checkout_target(li).unwrap_or(name),
                CheckoutPolicy::Refuse,
            );
            return;
        }
        self.mutate(&format!("checkout {name}"), |s| {
            s.head = li;
            true
        });
        self.toast(
            format!("Checked out {name}"),
            ToastOptions::with_icon("fork_right").and_undo(),
        );
    }

    /// Checks out a branch by name in a real repository (TS `checkoutBranch`; TS defaulted the
    /// policy to `refuse`). A branch that another worktree has is not asked of git, which would
    /// refuse: a toast offers to open that worktree.
    pub fn checkout_branch(&self, name: &str, policy: CheckoutPolicy) {
        if self.real().is_none() || self.held_by_worktree(name) {
            return;
        }
        self.run_detached(
            RepoOp::Checkout {
                target: name.to_owned(),
                policy: Some(policy),
                detach: None,
            },
            RunOptions::new(format!("Checking out {name}"))
                .done(format!("Checked out {name}"))
                .icon("fork_right")
                .undoable(),
        );
    }

    /// Checks out a commit (detached HEAD) (TS `checkoutCommit`; the demo only says it did).
    pub fn checkout_commit(&self, id: &str) {
        if self.real().is_none() {
            self.toast(
                format!("Checked out {} (detached HEAD)", short_sha(id)),
                ToastOptions::default().and_undo(),
            );
            return;
        }
        self.run_detached(
            RepoOp::Checkout {
                target: id.to_owned(),
                policy: None,
                detach: Some(true),
            },
            RunOptions::new(format!("Checking out {}", short_sha(id)))
                .done(format!("Checked out {} (detached HEAD)", short_sha(id)))
                .icon("fork_right")
                .undoable(),
        );
    }

    /// Asks to delete a local branch of a real repository (TS `deleteBranch`), unless another
    /// worktree has it checked out.
    pub fn delete_branch(&self, name: &str) {
        if self.held_by_worktree(name) {
            return;
        }
        let branch = name.to_owned();
        let run = self.callback(move |store| {
            store.run_detached(
                RepoOp::DeleteBranch {
                    name: branch.clone(),
                    force: true,
                },
                RunOptions::new(format!("Deleting {branch}"))
                    .done(format!("Deleted {branch}"))
                    .undoable(),
            );
        });
        self.confirm(Confirm {
            title: format!("Delete {name}?"),
            body: format!(
                "The local branch {name} is deleted; its remote branch stays. Undo (Ctrl+Z) restores it."
            ),
            lost: Vec::new(),
            label: "Delete branch".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Copies text to the clipboard through the view hook and says what was copied (TS
    /// `copyText`).
    pub fn copy_text(&self, text: &str, what: &str) {
        self.write_clipboard(text);
        self.toast(
            format!("Copied {what}"),
            ToastOptions::with_icon("content_copy"),
        );
    }

    /// Finishes a checkout with local changes (TS `doCheckout`).
    pub fn do_checkout(&self, mode: CheckoutMode) {
        let s = self.state();
        let Some(li) = s.co_target else {
            return;
        };
        let name = s.lane_name(li).to_owned();
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            let target = self.checkout_target(li).unwrap_or(name);
            // Before the changes are stashed for nothing.
            if self.held_by_worktree(&target) {
                return;
            }
            if mode == CheckoutMode::Bring {
                self.checkout_branch(&target, CheckoutPolicy::Autostash);
                return;
            }
            let stash = self.run(
                RepoOp::StashPush { message: None },
                RunOptions::new("Stashing changes"),
            );
            let me = self.me.clone();
            self.spawn(async move {
                if stash.await.is_some()
                    && let Some(store) = me.upgrade()
                {
                    store.checkout_branch(&target, CheckoutPolicy::Refuse);
                }
            });
            return;
        }
        if mode == CheckoutMode::Stash {
            self.stash();
        }
        self.mutate(&format!("checkout {name}"), |s| {
            s.head = li;
            true
        });
        self.toast(
            format!(
                "Checked out {name}{}",
                if mode == CheckoutMode::Stash {
                    " · changes stashed"
                } else {
                    " · changes brought along"
                }
            ),
            ToastOptions::with_icon("fork_right").and_undo(),
        );
    }

    /// Creates the branch named in the dialog at its commit (TS `createBranch`).
    pub fn create_branch(&self) {
        let s = self.state();
        let name = s.new_branch.trim().to_owned();
        let Some(at) = s.branch_at.clone() else {
            return;
        };
        if name.is_empty() {
            return;
        }
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            self.run_detached(
                RepoOp::CreateBranch {
                    name: name.clone(),
                    at: at.clone(),
                    checkout: false,
                },
                RunOptions::new(format!("Creating {name}"))
                    .done(format!("Created {name} at {}", short_sha(&at)))
                    .icon("fork_right")
                    .undoable(),
            );
            return;
        }
        let pill = BranchRef {
            name: name.clone(),
            at: at.clone(),
        };
        self.mutate(&format!("create branch {name}"), |s| {
            s.refs.push(pill);
            true
        });
        self.toast(
            format!("Created {name} at {}", short_sha(&at)),
            ToastOptions::with_icon("fork_right").and_undo(),
        );
    }

    /// Opens the branch dialog at the selected commit, or at HEAD for the working changes (TS
    /// `newBranchHere`).
    pub fn new_branch_here(&self) {
        self.set(|s| {
            let at = match &s.sel {
                Selection::Wip => head_of(&s.commits, s.head).map(|c| c.id.clone()),
                Selection::Commit(id) => Some(id.clone()),
            };
            s.modal = Some(Modal::Branch);
            s.new_branch.clear();
            s.branch_at = at;
        });
    }

    /// Opens the branch dialog at a commit (TS `openBranchAt`).
    pub fn open_branch_at(&self, id: &str) {
        self.set(|s| {
            s.modal = Some(Modal::Branch);
            s.new_branch.clear();
            s.branch_at = Some(id.to_owned());
        });
    }

    /// Merges lane `src` into lane `dst` (TS `merge`); in a real repository `dst` must be
    /// checked out.
    pub fn merge(&self, src: usize, dst: usize) {
        let s = self.state();
        let src_name = s.lane_name(src).to_owned();
        let dst_name = s.lane_name(dst).to_owned();
        if self.real().is_some() {
            if dst != s.head {
                // It can't be checked out here: the advice below would lead nowhere.
                if self.held_by_worktree(&dst_name) {
                    return;
                }
                self.toast(
                    format!(
                        "Check out {dst_name} first: a merge goes into the checked-out branch."
                    ),
                    ToastOptions::with_icon("info"),
                );
                return;
            }
            self.run_detached(
                RepoOp::Merge {
                    source: src_name.clone(),
                },
                RunOptions::new(format!("Merging {src_name} into {dst_name}"))
                    .done(format!("Merged {src_name} into {dst_name}"))
                    .icon("call_merge")
                    .undoable(),
            );
            return;
        }
        let (Some(a), Some(b)) = (head_of(&s.commits, dst), head_of(&s.commits, src)) else {
            return;
        };
        let parents = vec![a.id.clone(), b.id.clone()];
        let id = self.new_id();
        let ts = self.now_ms();
        let msg = format!("Merge {src_name} into {dst_name}");
        self.mutate(&format!("merge {src_name} into {dst_name}"), |s| {
            let seq = next_seq(&s.commits);
            s.commits.push(Commit {
                id,
                lane: dst,
                parents,
                msg,
                author: "AR".to_owned(),
                seq,
                ts,
                ..Commit::default()
            });
            true
        });
        self.toast(
            format!("Merged {src_name} into {dst_name}"),
            ToastOptions::with_icon("call_merge").and_undo(),
        );
    }

    /// Rebases lane `src` onto lane `dst` (TS `rebaseOnto`); in a real repository `src` must be
    /// checked out. In the demo, `fix/crlf-diff` onto `main` runs the scripted conflict.
    pub fn rebase_onto(&self, src: usize, dst: usize) {
        let s = self.state();
        if s.rebase.is_some() {
            return;
        }
        let src_name = s.lane_name(src).to_owned();
        let dst_name = s.lane_name(dst).to_owned();
        if self.real().is_some() {
            if src != s.head {
                if self.held_by_worktree(&src_name) {
                    return;
                }
                self.toast(
                    format!("Check out {src_name} first: rebase moves the checked-out branch."),
                    ToastOptions::with_icon("info"),
                );
                return;
            }
            self.run_detached(
                RepoOp::Rebase {
                    onto: dst_name.clone(),
                },
                RunOptions::new(format!("Rebasing {src_name} onto {dst_name}"))
                    .done(format!("Rebased {src_name} onto {dst_name}"))
                    .icon("alt_route")
                    .undoable(),
            );
            return;
        }
        if src == lane::CRLF && dst == lane::MAIN {
            self.start_conflict_rebase();
            return;
        }
        let Some(onto) = head_of(&s.commits, dst).map(|c| c.id.clone()) else {
            return;
        };
        let now = self.now_ms();
        self.mutate(&format!("rebase {src_name} onto {dst_name}"), |s| {
            let items: Vec<Commit> = lane_commits(&s.commits, src).into_iter().cloned().collect();
            s.commits = replay_lane(&s.commits, src, &onto, &items, now).into();
            if let Some(l) = s.lanes.get_mut(src) {
                l.behind = 0;
            }
            true
        });
        self.toast(
            format!("Rebased {src_name} onto {dst_name}"),
            ToastOptions::with_icon("alt_route").and_undo(),
        );
    }

    /// The scripted rebase of `fix/crlf-diff` onto `main`, which stops on a conflict in its
    /// last commit (TS `startConflictRebase`).
    pub fn start_conflict_rebase(&self) {
        let s = self.state();
        if s.rebase.is_some() || self.real().is_some() {
            return;
        }
        let Some(onto) = head_of(&s.commits, lane::MAIN).map(|c| c.id.clone()) else {
            return;
        };
        let lc: Vec<Commit> = lane_commits(&s.commits, lane::CRLF)
            .into_iter()
            .cloned()
            .collect();
        let Some(pending) = lc.get(2).cloned() else {
            return;
        };
        self.run_op(
            "Rebasing fix/crlf-diff onto main".to_owned(),
            900,
            move |store| {
                let now = store.now_ms();
                store.mutate("rebase fix/crlf-diff onto main", |s| {
                    let snap = snapshot_of(s);
                    s.commits = replay_lane(&s.commits, lane::CRLF, &onto, &lc[..2], now).into();
                    s.rebase = Some(Box::new(RebaseState {
                        snap,
                        pending,
                        resolved: false,
                    }));
                    s.mc = no_choices();
                    s.bottom = BottomPane::Merge;
                    s.bottom_open = true;
                    s.sel = Selection::Wip;
                    s.rp = RightPanelMode::Auto;
                    true
                });
                store.toast(
                    "Rebase paused on \"Handle mixed line endings\" — 1 conflicted file",
                    ToastOptions::with_icon("warning"),
                );
                store.scroll_to(&Selection::Wip);
            },
        );
    }

    /// Continue, Skip or Abort of a real repository's merge, rebase, cherry-pick or revert (TS
    /// `sequencer`).
    pub fn sequencer(&self, step: SequencerStep) {
        let (op, label, done) = match step {
            SequencerStep::Continue => (RepoOp::Continue, "Continuing", "Continued"),
            SequencerStep::Skip => (RepoOp::Skip, "Skipping commit", "Skipped the commit"),
            SequencerStep::Abort => (
                RepoOp::Abort,
                "Aborting",
                "Aborted — back where you started",
            ),
        };
        let mut o = RunOptions::new(label).done(done);
        o.undoable = step != SequencerStep::Abort;
        self.run_detached(op, o);
    }

    /// Continues the rebase (TS `continueRebase`): the demo replays the conflicted commit
    /// once it is resolved.
    pub fn continue_rebase(&self) {
        if self.real().is_some() {
            self.sequencer(SequencerStep::Continue);
            return;
        }
        let Some(rb) = self.state().rebase.clone() else {
            return;
        };
        if !rb.resolved {
            self.info("Resolve src/diff/eol.ts before continuing");
            return;
        }
        let now = self.now_ms();
        self.mutate("rebase fix/crlf-diff onto main", |s| {
            let Some(prev) = head_of(&s.commits, lane::CRLF).map(|c| c.id.clone()) else {
                return false;
            };
            let seq = next_seq(&s.commits);
            s.commits.push(Commit {
                parents: vec![prev],
                seq,
                committed: Some(now),
                ..rb.pending.clone()
            });
            s.rebase = None;
            s.bottom = BottomPane::Diff;
            if let Some(l) = s.lanes.get_mut(lane::CRLF) {
                l.conflict = None;
            }
            s.sel = Selection::Commit(rb.pending.id.clone());
            true
        });
        self.toast(
            "Rebased fix/crlf-diff onto main — 3 commits replayed",
            ToastOptions::with_icon("check_circle").and_undo(),
        );
    }

    /// Aborts the rebase (TS `abortRebase`): the demo puts the branch back exactly.
    pub fn abort_rebase(&self) {
        if self.real().is_some() {
            self.sequencer(SequencerStep::Abort);
            return;
        }
        let restored = self.update(|s| {
            let Some(rb) = s.rebase.take() else {
                return false;
            };
            super::slice::restore_snapshot(s, rb.snap);
            s.rebase = None;
            s.bottom = BottomPane::Diff;
            true
        });
        if restored {
            self.toast(
                "Rebase aborted — fix/crlf-diff is back where it was",
                ToastOptions::with_icon("undo"),
            );
        }
    }

    /// Skips the conflicted commit (TS `skipRebase`).
    pub fn skip_rebase(&self) {
        if self.real().is_some() {
            self.sequencer(SequencerStep::Skip);
            return;
        }
        self.mutate("skip commit", |s| {
            s.rebase = None;
            s.bottom = BottomPane::Diff;
            if let Some(l) = s.lanes.get_mut(lane::CRLF) {
                l.conflict = None;
                l.ahead = 2;
            }
            true
        });
        self.toast(
            "Skipped \"Handle mixed line endings\" — rebase finished with 2 commits",
            ToastOptions::default().and_undo(),
        );
    }

    /// Marks the merge tool's file resolved once a side is chosen for every conflict (TS
    /// `markResolved`).
    pub fn mark_resolved(&self) {
        let s = self.state();
        if !all_resolved(&s.mc) || s.rebase.is_none() {
            self.info("Choose a side for every conflict first");
            return;
        }
        self.set(|s| {
            if let Some(rb) = s.rebase.as_mut() {
                rb.resolved = true;
            }
            s.bottom = BottomPane::Diff;
            s.sel_file = None;
        });
        self.toast(
            "Marked src/diff/eol.ts resolved — press Continue",
            ToastOptions::with_icon("check_circle"),
        );
    }

    // ------------------------------------------------------------------ interactive rebase

    /// Opens the interactive-rebase dialog for lane `li` onto lane `onto`, every commit picked
    /// (TS `openInteractiveRebase`).
    pub fn open_interactive_rebase(&self, li: usize, onto: usize) {
        if self.real().is_some() {
            self.not_connected("Interactive rebase");
            return;
        }
        self.set(|s| {
            s.ir = lane_commits(&s.commits, li)
                .into_iter()
                .map(|c| TodoItem {
                    id: c.id.clone(),
                    action: RebaseAction::Pick,
                    msg: c.msg.clone(),
                })
                .collect();
            s.modal = Some(Modal::InteractiveRebase);
            s.ir_lane = li;
            s.ir_onto = onto;
            s.ir_focus = 0;
        });
    }

    /// Applies the interactive-rebase plan (TS `runInteractiveRebase`).
    pub fn run_interactive_rebase(&self) {
        let s = self.state();
        let plan = plan_rebase(&s.ir);
        let Some(onto) = head_of(&s.commits, s.ir_onto).map(|c| c.id.clone()) else {
            return;
        };
        let lane_name = s.lane_name(s.ir_lane).to_owned();
        let onto_name = s.lane_name(s.ir_onto).to_owned();
        self.set(|s| s.modal = None);
        let count = plan.len();
        let now = self.now_ms();
        self.mutate(&format!("interactive rebase {lane_name}"), |s| {
            let items: Vec<Commit> = plan
                .iter()
                .filter_map(|r| {
                    s.commit(&r.id).map(|c| Commit {
                        msg: r.msg.clone(),
                        ..c.clone()
                    })
                })
                .collect();
            s.commits = replay_lane(&s.commits, s.ir_lane, &onto, &items, now).into();
            true
        });
        self.toast(
            format!("Rebased {lane_name} onto {onto_name} — {count} commits"),
            ToastOptions::with_icon("alt_route").and_undo(),
        );
    }

    // ------------------------------------------------------------------ commit actions

    /// Cherry-picks a commit onto HEAD (TS `cherryPick`).
    pub fn cherry_pick(&self, id: &str) {
        let s = self.state();
        let Some(c) = s.commit(id).cloned() else {
            return;
        };
        let head_name = s.lane_name(s.head).to_owned();
        if self.real().is_some() {
            self.run_detached(
                RepoOp::CherryPick { oid: id.to_owned() },
                RunOptions::new(format!("Cherry-picking {}", short_sha(id)))
                    .done(format!("Cherry-picked \"{}\" onto {head_name}", c.msg))
                    .undoable(),
            );
            return;
        }
        let Some(h) = head_of(&s.commits, s.head).map(|h| h.id.clone()) else {
            return;
        };
        let new_id = self.new_id();
        let files = files_for(&c);
        let picked = c.clone();
        let now = self.now_ms();
        self.mutate(&format!("cherry-pick {}", short_sha(id)), |s| {
            let seq = next_seq(&s.commits);
            s.commits.push(Commit {
                id: new_id,
                lane: s.head,
                parents: vec![h],
                seq,
                tags: Vec::new(),
                files: Some(files),
                committed: Some(now),
                ..picked
            });
            true
        });
        self.toast(
            format!("Cherry-picked \"{}\" onto {head_name}", c.msg),
            ToastOptions::with_icon("check_circle").and_undo(),
        );
    }

    /// Asks to revert a commit (TS `revert`).
    pub fn revert(&self, id: &str) {
        let s = self.state();
        let Some(c) = s.commit(id).cloned() else {
            return;
        };
        let msg = c.msg.clone();
        let oid = id.to_owned();
        let run = self.callback(move |store| {
            if store.real().is_some() {
                store.run_detached(
                    RepoOp::Revert { oid: oid.clone() },
                    RunOptions::new(format!("Reverting {}", short_sha(&oid)))
                        .done(format!("Reverted \"{}\"", c.msg))
                        .undoable(),
                );
                return;
            }
            let new_id = store.new_id();
            let ts = store.now_ms();
            let files = files_for(&c);
            store.mutate(&format!("revert {}", short_sha(&oid)), |s| {
                let Some(h) = head_of(&s.commits, s.head).map(|h| h.id.clone()) else {
                    return false;
                };
                let seq = next_seq(&s.commits);
                s.commits.push(Commit {
                    id: new_id,
                    lane: s.head,
                    parents: vec![h],
                    msg: format!("Revert \"{}\"", c.msg),
                    author: "AR".to_owned(),
                    seq,
                    ts,
                    files: Some(files),
                    ..Commit::default()
                });
                true
            });
            store.toast(
                format!("Reverted \"{}\"", c.msg),
                ToastOptions::default().and_undo(),
            );
        });
        self.confirm(Confirm {
            title: "Revert this commit?".to_owned(),
            body: format!(
                "Creates a new commit on {}:\n\nRevert \"{msg}\"\n\nThis reverts commit {}.",
                s.lane_name(s.head),
                sha(id, 40)
            ),
            lost: Vec::new(),
            label: "Revert".to_owned(),
            danger: false,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Asks to drop a demo commit, relinking its children (TS `dropCommit`).
    pub fn drop_commit(&self, id: &str) {
        if self.real().is_some() {
            self.not_connected("Dropping a commit");
            return;
        }
        let s = self.state();
        let Some(c) = s.commit(id).cloned() else {
            return;
        };
        let lane_name = s.lane_name(c.lane).to_owned();
        let msg = c.msg.clone();
        let oid = id.to_owned();
        let run = self.callback(move |store| {
            let replacement = c.parents.first().cloned();
            store.mutate(&format!("drop {}", short_sha(&oid)), |s| {
                s.commits.retain(|x| x.id != oid);
                for x in &mut s.commits {
                    for p in &mut x.parents {
                        if *p == oid
                            && let Some(r) = &replacement
                        {
                            p.clone_from(r);
                        }
                    }
                }
                true
            });
            store.toast(
                format!("Dropped \"{}\"", c.msg),
                ToastOptions::default().and_undo(),
            );
        });
        self.confirm(Confirm {
            title: "Drop this commit?".to_owned(),
            body: format!(
                "\"{msg}\" will be removed from {lane_name} and later commits replayed. Undo (Ctrl+Z) restores it."
            ),
            lost: Vec::new(),
            label: "Drop commit".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }

    /// Opens the reset dialog for a commit, in mixed mode (TS `openReset`).
    pub fn open_reset(&self, id: &str) {
        self.set(|s| {
            s.modal = Some(Modal::Reset);
            s.reset_target = Some(id.to_owned());
            s.reset_mode = ResetMode::Mixed;
        });
    }

    /// The commits that leave the checked-out branch when it is reset to `target` (TS
    /// `resetLost`).
    pub fn reset_lost(&self, target: Option<&Commit>) -> Vec<Commit> {
        let s = self.state();
        let Some(target) = target else {
            return Vec::new();
        };
        s.commits
            .iter()
            .filter(|c| c.lane == s.head && c.lane == target.lane && c.seq > target.seq)
            .cloned()
            .collect()
    }

    /// Resets the checked-out branch to the dialog's commit in the dialog's mode (TS
    /// `doReset`).
    pub fn do_reset(&self) {
        let s = self.state();
        let Some(t) = s
            .reset_target
            .as_deref()
            .and_then(|id| s.commit(id))
            .cloned()
        else {
            return;
        };
        let mode = s.reset_mode;
        let label = mode.label();
        let head_name = s.lane_name(s.head).to_owned();
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            self.run_detached(
                RepoOp::Reset {
                    oid: t.id.clone(),
                    mode,
                },
                RunOptions::new(format!("{label} reset to {}", short_sha(&t.id)))
                    .done(format!("{label} reset {head_name} to {}", short_sha(&t.id)))
                    .icon("restart_alt")
                    .undoable(),
            );
            return;
        }
        let gone = self.reset_lost(Some(&t));
        self.mutate(
            &format!("{} reset to {}", mode.as_str(), short_sha(&t.id)),
            |s| {
                let mut files: Vec<WipFile> = Vec::new();
                for c in &gone {
                    for f in files_for(c) {
                        if !files.iter().any(|x| x.p == f.p) {
                            files.push(WipFile {
                                p: f.p,
                                s: f.s,
                                st: if mode == ResetMode::Soft {
                                    StageState::Staged
                                } else {
                                    StageState::Unstaged
                                },
                            });
                        }
                    }
                }
                let ids: HashSet<&str> = gone.iter().map(|c| c.id.as_str()).collect();
                s.commits.retain(|c| !ids.contains(c.id.as_str()));
                if mode == ResetMode::Hard {
                    s.wip.clear();
                } else {
                    let add: Vec<WipFile> = files
                        .into_iter()
                        .filter(|f| !s.wip.iter().any(|w| w.p == f.p))
                        .collect();
                    s.wip.extend(add);
                }
                true
            },
        );
        self.toast(
            format!("{label} reset {head_name} to {}", short_sha(&t.id)),
            ToastOptions::with_icon("restart_alt").and_undo(),
        );
    }

    /// Copies a commit's full SHA (TS `copySha`).
    pub fn copy_sha(&self, id: &str) {
        self.write_clipboard(&sha(id, 40));
        self.toast(
            format!("Copied {}", short_sha(id)),
            ToastOptions::with_icon("content_copy"),
        );
    }

    // ------------------------------------------------------------------ pull requests

    /// Opens the pull request of the dialog (TS `createPullRequest`; demo only).
    pub fn create_pull_request(&self) {
        let s = self.state();
        let f = s.pr_form.clone();
        self.set(|s| s.modal = None);
        if self.real().is_some() {
            self.not_connected("Pull requests");
            return;
        }
        self.mutate("open PR", |s| {
            if let Some(l) = s.lanes.get_mut(f.src) {
                l.pr = Some(45);
            }
            true
        });
        let title = if f.title.is_empty() {
            s.lane_name(f.src).to_owned()
        } else {
            f.title.clone()
        };
        self.toast(
            format!(
                "{}{title}",
                if f.draft {
                    "Opened draft PR #45: "
                } else {
                    "Opened PR #45: "
                }
            ),
            ToastOptions::with_icon("call_merge").and_undo(),
        );
    }

    /// Opens the create-PR dialog from lane `src` into lane `dst` (TS `openPullRequestForm`;
    /// `None` keeps the dialog's target, as TS defaulted `dst`).
    pub fn open_pull_request_form(&self, src: usize, dst: Option<usize>) {
        if self.real().is_some() {
            self.not_connected("Pull requests");
            return;
        }
        self.set(|s| {
            let dst = dst.unwrap_or(s.pr_form.dst);
            s.modal = Some(Modal::PullRequest);
            s.pr_form = PrForm {
                src,
                dst,
                title: String::new(),
                draft: true,
            };
        });
    }

    /// Asks to squash-merge PR #42 despite its failing check (TS `mergePullRequest`).
    pub fn merge_pull_request(&self) {
        let run = self.callback(|store| store.merge(lane::OAUTH, lane::DEVELOP));
        self.confirm(Confirm {
            title: "Merge PR #42 with a failing check?".to_owned(),
            body: "\"test · unit\" is failing (3 tests in auth/keychain.spec.ts). Lena Fischer requested changes. You can still squash-merge into develop.".to_owned(),
            lost: Vec::new(),
            label: "Squash and merge".to_owned(),
            danger: true,
            undoable: true,
            run,
            alternative: None,
        });
    }

    // ------------------------------------------------------------------ clone

    /// Clones the dialog's URL (TS `startClone`; the demo simulates the progress).
    pub fn start_clone(&self) {
        let c = self.state().clone.clone();
        if !(c.url.starts_with("http://")
            || c.url.starts_with("https://")
            || c.url.starts_with("git@"))
        {
            self.toast(
                "That doesn't look like a Git URL",
                ToastOptions::error().and_fix("Use https://… or git@host:owner/repo.git"),
            );
            return;
        }
        if self.has_bridge() {
            self.set(|s| s.modal = None);
            self.not_connected("Cloning");
            return;
        }
        let t0 = self.now_ms();
        let dest = c.dest;
        let tick: Tick = std::sync::Arc::new(move |store: &AppStore| {
            let p = percent(store.now_ms() - t0, 2200);
            store.set(|s| s.clone.pct = Some(p));
            if p >= 100 {
                store.clear_interval(Slot::Clone);
                store.set(|s| {
                    s.modal = None;
                    s.clone.pct = None;
                });
                store.toast(
                    format!("Cloned into {dest}"),
                    ToastOptions::with_icon("check_circle").and_actions(vec![ToastAction {
                        label: "Open".to_owned(),
                        run: store.callback(|store| store.activate_tab(0)),
                    }]),
                );
            }
        });
        self.start_interval(Slot::Clone, &tick);
    }
}
