//! What can be done with a worktree of the list: its menu, each entry with the reason why it is
//! off, and the words that describe a row.

use super::{LOCK_MAIN, Missing, OPEN_MISSING, TAB_REMOVED, Worktree, Worktrees};
use crate::folder_repos::{MENU_COPY_PATH, MENU_OPEN, MENU_REVEAL, MENU_TERMINAL};

/// Why "Open" is off for the worktree of the tab in front.
pub const OPEN_CURRENT: &str = "This tab shows it";
/// Why a missing worktree that is locked can't be cleaned up.
pub const CLEAN_UP_LOCKED: &str = "It is locked, so git keeps it. Unlock it first";

/// An open menu of a worktree in the left panel.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeMenu {
    /// Window x, in pixels.
    pub x: f64,
    /// Window y, in pixels.
    pub y: f64,
    /// The folder of the worktree.
    pub path: String,
}

/// An action of a worktree's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorktreeAction {
    /// Opens its tab.
    Open,
    /// Opens a terminal in its folder.
    Terminal,
    /// Shows its folder in the file browser.
    Reveal,
    /// Copies its path.
    CopyPath,
    /// Locks it.
    Lock,
    /// Unlocks it.
    Unlock,
    /// Asks whether to remove it.
    Remove,
    /// Asks whether to forget the missing ones.
    CleanUp,
}

impl WorktreeAction {
    /// What the menu says.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => MENU_OPEN,
            Self::Terminal => MENU_TERMINAL,
            Self::Reveal => MENU_REVEAL,
            Self::CopyPath => MENU_COPY_PATH,
            Self::Lock => "Lock",
            Self::Unlock => "Unlock",
            Self::Remove => "Remove…",
            Self::CleanUp => "Clean up…",
        }
    }

    /// Git does it, in the repository of the tab in front.
    fn needs_git(self) -> bool {
        matches!(
            self,
            Self::Lock | Self::Unlock | Self::Remove | Self::CleanUp
        )
    }
}

/// An entry of a worktree's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// What it does.
    pub action: WorktreeAction,
    /// Why it is off, or `None` when it can be used.
    pub off: Option<&'static str>,
}

impl Worktrees {
    /// The menu of the worktree in the folder `path`, in groups with a line between them. From a
    /// tab whose own folder was removed git can't be asked for anything.
    pub fn menu(&self, path: &str) -> Vec<Vec<WorktreeEntry>> {
        let mut menu = self.at(path).map(Worktree::menu).unwrap_or_default();
        if self.removed.is_some() {
            for e in menu.iter_mut().flatten().filter(|e| e.action.needs_git()) {
                e.off = Some(TAB_REMOVED);
            }
        }
        menu
    }
}

impl Worktree {
    /// Its menu, in groups with a line between them.
    pub fn menu(&self) -> Vec<Vec<WorktreeEntry>> {
        let entry = |action, off| WorktreeEntry { action, off };
        let no_folder = (self.missing == Some(Missing::NoFolder)).then_some(OPEN_MISSING);
        let open = self
            .why_not_open()
            .or_else(|| self.is_current.then_some(OPEN_CURRENT));
        let lock = if self.locked {
            WorktreeAction::Unlock
        } else {
            WorktreeAction::Lock
        };
        let last = if self.is_forgettable() {
            let off = self.locked.then_some(CLEAN_UP_LOCKED);
            entry(WorktreeAction::CleanUp, off)
        } else {
            entry(WorktreeAction::Remove, self.why_not_remove())
        };
        vec![
            vec![
                entry(WorktreeAction::Open, open),
                entry(WorktreeAction::Terminal, no_folder),
                entry(WorktreeAction::Reveal, no_folder),
                entry(WorktreeAction::CopyPath, None),
            ],
            vec![entry(lock, self.is_main.then_some(LOCK_MAIN)), last],
        ]
    }

    /// Where it stands, in words: "branch x", or "commit 1a2b3c4".
    fn place_words(&self) -> Option<String> {
        let place = self.place();
        let kind = if self.branch.is_some() {
            "branch"
        } else {
            "commit"
        };
        let held = self
            .held_branch
            .as_ref()
            .map(|b| format!(", a rebase or bisect of {b}"))
            .unwrap_or_default();
        (!place.is_empty()).then(|| format!("{kind} {place}{held}"))
    }

    /// Its marks in words: what the icons and the number of its row stand for.
    fn state_words(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.is_main {
            out.push("main folder".to_owned());
        }
        if self.is_current {
            out.push("shown in this tab".to_owned());
        }
        if self.is_bare {
            out.push("only the history, no files".to_owned());
        }
        match self.changes {
            Some(0) => out.push("no changes".to_owned()),
            Some(1) => out.push("1 changed file".to_owned()),
            Some(n) => out.push(format!("{n} changed files")),
            None => {}
        }
        if self.locked {
            out.push(match self.lock_reason.as_deref().map(str::trim) {
                Some(why) if !why.is_empty() => format!("locked: {why}"),
                _ => "locked".to_owned(),
            });
        }
        if let Some(why) = self.missing {
            out.push(match why {
                Missing::NoFolder => "missing: the folder isn't there".to_owned(),
                other => format!("can't be used: {}", other.why()),
            });
        }
        out
    }

    /// Everything a row shows, in words: the branch or commit, then its marks.
    pub fn in_words(&self) -> String {
        let mut out: Vec<String> = self.place_words().into_iter().collect();
        out.extend(self.state_words());
        out.join(" · ")
    }

    /// The row's tooltip: the whole path, then the rest in words.
    pub fn tooltip(&self) -> String {
        format!("{}\n{}", self.path, self.in_words())
    }
}
