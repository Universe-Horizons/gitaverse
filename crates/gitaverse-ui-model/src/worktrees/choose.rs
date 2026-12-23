//! The two lists of the "New worktree" dialog: where a new branch starts, and the existing
//! branches with their filter.

use std::borrow::Cow;

use super::{BranchChoice, Worktrees, branch_choices};
use crate::bridge::HeadState;
use crate::demo::short_sha;
use crate::state::{AppState, RepoMeta, TabKind};

/// A place where the new branch can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartChoice {
    /// What git gets: a branch, a tag, a commit or `HEAD`.
    pub value: String,
    /// What the dialog says.
    pub label: String,
}

/// The choices whose name contains `query`, in any case.
pub fn matching_branches<'a>(choices: &'a [BranchChoice], query: &str) -> Vec<&'a BranchChoice> {
    let query = query.trim().to_lowercase();
    choices
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&query))
        .collect()
}

/// The branch that Up or Down goes to from `chosen` in the list shown: the next one that can be
/// chosen; the first or the last one when none is chosen yet. `None` at the ends.
pub fn step_branch(shown: &[&BranchChoice], chosen: &str, down: bool) -> Option<String> {
    let free: Vec<&str> = shown
        .iter()
        .filter(|c| c.used_by.is_none())
        .map(|c| c.name.as_str())
        .collect();
    let at = free.iter().position(|name| *name == chosen);
    let next = match (at, down) {
        (None, true) => 0,
        (None, false) => free.len().checked_sub(1)?,
        (Some(i), true) => i + 1,
        (Some(i), false) => i.checked_sub(1)?,
    };
    free.get(next).map(|name| (*name).to_owned())
}

/// The branch chosen after the filter changed: the same one while it is shown, else the first
/// shown that can be chosen, else none.
pub fn chosen_after_filter(shown: &[&BranchChoice], chosen: &str) -> String {
    if chosen.is_empty() || shown.iter().any(|c| c.name == chosen) {
        return chosen.to_owned();
    }
    step_branch(shown, "", true).unwrap_or_default()
}

impl AppState {
    /// The demo repository's tab is in front.
    pub(crate) fn in_demo(&self) -> bool {
        let tab = self.active_tab();
        self.repo.is_none() && tab.is_some_and(|t| t.kind == TabKind::Repo && t.path.is_none())
    }

    /// What the "New worktree" dialog knows about the repository in front: a real one's names,
    /// or the demo's made from its lanes.
    pub(crate) fn worktree_repo(&self) -> Option<Cow<'_, RepoMeta>> {
        match &self.repo {
            Some(repo) => Some(Cow::Borrowed(repo)),
            None => self
                .in_demo()
                .then(|| Cow::Owned(crate::demo::repo_meta(&self.lanes, self.head))),
        }
    }

    /// The branches the "New worktree" dialog offers under "Existing branch".
    pub fn worktree_branch_choices(&self) -> Vec<BranchChoice> {
        let worktrees = self.worktree_rows().unwrap_or_default();
        self.worktree_repo()
            .map_or_else(Vec::new, |repo| branch_choices(&repo, &worktrees))
    }

    /// Where the open "New worktree" dialog lets the new branch start: at what is checked out
    /// here, at what the dialog was opened for, and at the selected commit.
    pub fn worktree_start_choices(&self) -> Vec<StartChoice> {
        let (Some(repo), Some(form)) = (self.worktree_repo(), &self.new_worktree) else {
            return Vec::new();
        };
        let here = checked_out(&repo);
        let mut out = Vec::new();
        if !here.is_empty() {
            out.push(StartChoice {
                label: format!("{} (checked out here)", repo.head_name),
                value: here,
            });
        }
        let selected = self.sel.commit_id().unwrap_or_default();
        for value in [form.asked.as_str(), selected] {
            if value.is_empty() || out.iter().any(|c| c.value == value) {
                continue;
            }
            let label = self.commit(value).map_or_else(
                || value.to_owned(),
                |c| format!("{} {}", short_sha(&c.id), c.msg),
            );
            out.push(StartChoice {
                value: value.to_owned(),
                label,
            });
        }
        out
    }

    /// The worktrees of the active tab's repository as its tab shows them: its own with the
    /// branch and the changes of its working copy.
    pub fn worktree_rows(&self) -> Option<Worktrees> {
        let mut rows = self.active_worktrees()?.clone();
        for w in rows.list.iter_mut().filter(|w| w.is_current) {
            w.changes = self.worktree_changes(w);
            if self.in_demo() {
                w.branch = Some(self.lane_name(self.head).to_owned());
            }
        }
        Some(rows)
    }

    /// The row of the worktree that was just made ([`AppState::reveal_worktree`]), once the tab
    /// in front lists it. Its own tab may still be opening; that one's list counts. A tab keeps
    /// the spelling its folder was typed with (`/tmp/x`), while the list has the real path
    /// (`/private/tmp/x`).
    pub fn worktree_to_reveal(&self) -> Option<&str> {
        let made = self
            .reveal_worktree
            .as_ref()
            .filter(|_| self.opening.is_none())?;
        let own = self.active_tab()?.path.as_ref() == Some(made);
        let rows = &self.active_worktrees()?.list;
        rows.iter()
            .find(|w| w.path == *made || (own && w.is_current))
            .map(|w| w.path.as_str())
    }

    /// The name of the repository when the tab at `index` shows one of its linked worktrees,
    /// that is a folder other than the main one.
    pub fn worktree_tab_of(&self, index: usize) -> Option<&str> {
        let tab = self.tabs.get(index).filter(|t| t.kind == TabKind::Repo)?;
        let own = tab.repo_id.as_ref().and_then(|id| self.worktrees.get(id));
        let linked = match own {
            Some(list) => {
                list.removed.is_some() || list.list.iter().any(|w| w.is_current && !w.is_main)
            }
            None => false,
        };
        if linked {
            return own?.repository();
        }
        // Not read yet (a restored tab): the list of another tab may know its folder.
        let path = tab.path.as_deref().filter(|_| own.is_none())?;
        self.worktrees
            .values()
            .find(|list| list.at(path).is_some_and(|w| !w.is_main))?
            .repository()
    }
}

/// What is checked out in the tab: the branch, `HEAD` on a commit, nothing before the first
/// commit.
pub(crate) fn checked_out(repo: &RepoMeta) -> String {
    match repo.head_state {
        HeadState::Branch => repo.head_name.clone(),
        HeadState::Detached => "HEAD".to_owned(),
        HeadState::Unborn => String::new(),
    }
}
