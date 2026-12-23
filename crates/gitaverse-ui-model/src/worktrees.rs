//! The worktrees of a repository (Rust addition, F-066).
//!
//! A worktree is a second folder of the same repository with another branch checked out. The
//! store reads the list of the open repositories ([`AppState::worktrees`]) and has the actions;
//! this module holds what they show and decide: the rows ([`Worktree`]), what removing one loses
//! ([`WorktreeLoss`]) and the question about it ([`RemoveWorktree`]), the "New worktree" dialog's
//! form ([`NewWorktree`]) and the folder it suggests ([`suggested_folder`]).
//!
//! [`AppState::worktrees`]: crate::AppState::worktrees

mod choose;
mod menu;

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

pub(crate) use self::choose::checked_out;
pub use self::choose::{StartChoice, chosen_after_filter, matching_branches, step_branch};
pub use self::menu::{CLEAN_UP_LOCKED, OPEN_CURRENT, WorktreeAction, WorktreeEntry, WorktreeMenu};
use crate::bridge::{HeadState, OperationKind};
use crate::demo::short_sha;
use crate::init::check_branch_name;
use crate::state::{RepoMeta, folder_name};

/// The key of the left panel's section in [`AppState::collapsed`] for a repository with more than
/// its main folder. Not its title: sessions saved before the section could do anything hold the
/// title as collapsed. While it is not in the map, the section is open.
///
/// [`AppState::collapsed`]: crate::AppState::collapsed
pub const WORKTREES_SECTION: &str = "worktrees";
/// The same while the main folder is alone, where the section is closed until it is opened. A key
/// of its own: closing it there says nothing about the repositories with worktrees to show.
pub const MAIN_FOLDER_SECTION: &str = "worktrees:main-folder";
/// The "New worktree" dialog's title.
pub const NEW_WORKTREE_TITLE: &str = "New worktree";
/// The dialog's first sentence: what a worktree is.
pub const NEW_WORKTREE_LEAD: &str = "A second folder of this repository with another branch, so \
                                     you can work on both at the same time. What isn't \
                                     committed stays in the folder where it is.";
/// Why the worktree of the tab in front can't be removed.
pub const REMOVE_CURRENT: &str = "Open another folder of this repository to remove this one";
/// Why the main folder can't be removed.
pub const REMOVE_MAIN: &str = "The main folder of a repository can't be removed";
/// Why the main folder can't be locked.
pub const LOCK_MAIN: &str = "The main folder of a repository can't be locked";
/// Why a worktree without its folder can't be opened.
pub const OPEN_MISSING: &str = "The folder isn't there";
/// Why a folder without its `.git` file can't be opened as a worktree.
pub const OPEN_UNLINKED: &str = "This folder is no longer connected to the repository";
/// Why a folder that was replaced by a link can't be opened or removed.
pub const OPEN_LINK: &str = "This folder is a link to another worktree";
/// Why a folder where another repository was made can't be opened or removed as a worktree.
pub const OPEN_FOREIGN: &str = "This folder belongs to another repository now";
/// Why a folder without read permission can't be opened, removed or cleaned up.
pub const OPEN_UNREADABLE: &str = "This folder can't be read";
/// Why a bare main folder can't be opened.
pub const OPEN_BARE: &str = "This folder holds only the history, no files";
/// What every question about a removal says about Undo.
pub const UNDO_COMMITTED: &str = "Undo brings back only the committed files.";
/// Why the other worktrees can't be changed from a tab whose own folder was removed.
pub const TAB_REMOVED: &str =
    "The folder of this tab was removed. Do this in the tab of another folder";
/// What the question says when it is asked again.
pub const CHANGED_MEANWHILE: &str =
    "The folder changed while this question was open. Look again at what is lost.";

/// File names a line of the question lists before "and N more".
const NAMED: usize = 3;
/// The longest suggested folder name, in characters (file systems stop at 255 bytes).
const NAME_MAX: usize = 60;

/// Why the folder of a worktree can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Nothing is there.
    NoFolder,
    /// The folder is there without the `.git` file that connects it.
    Unlinked,
    /// The folder is a link to another worktree of the list: what is in it is not its own.
    Link,
    /// Another repository stands in its place.
    Foreign,
    /// The folder is there and can't be read, which git takes for a missing one.
    Unreadable,
}

impl Missing {
    /// The reason in words.
    pub fn why(self) -> &'static str {
        match self {
            Self::NoFolder => OPEN_MISSING,
            Self::Unlinked => OPEN_UNLINKED,
            Self::Link => OPEN_LINK,
            Self::Foreign => OPEN_FOREIGN,
            Self::Unreadable => OPEN_UNREADABLE,
        }
    }
}

/// One worktree of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts git reports about a worktree"
)]
pub struct Worktree {
    /// Its folder, an absolute path.
    pub path: String,
    /// The branch checked out in it; `None` when it stands on a commit, or is bare.
    pub branch: Option<String>,
    /// The branch that a rebase or a bisect in it goes back to: it stands on a commit until
    /// then, and git keeps the branch for it all the same.
    pub held_branch: Option<String>,
    /// The commit it stands on.
    pub head: Option<String>,
    /// The tab shows this one.
    pub is_current: bool,
    /// The main folder of the repository, which holds its history.
    pub is_main: bool,
    /// The main folder has no files checked out.
    pub is_bare: bool,
    /// Locked: git neither removes nor cleans it up.
    pub locked: bool,
    /// Why it is locked, when git was told.
    pub lock_reason: Option<String>,
    /// Its folder can't be used, and why.
    pub missing: Option<Missing>,
    /// For a missing one on no branch: the commits that nothing else holds, which go when git
    /// forgets it. `None` when that can't be read.
    pub loose_commits: Option<u32>,
    /// For a missing one: the changes that a rebase or a merge in it set aside, which go too.
    pub set_aside: Vec<SetAside>,
    /// For a missing one: whether it set changes aside can't be read.
    pub set_aside_unread: bool,
    /// Where its folder is now, once it was moved from `path`.
    pub moved_to: Option<String>,
    /// Changed files in it: `None` until read, or when they can't be read.
    /// [`AppState::worktree_changes`](crate::AppState::worktree_changes) also knows them for the
    /// tab's own worktree.
    pub changes: Option<u32>,
}

impl Worktree {
    /// What its tab says once another program removed or moved the folder.
    pub fn removed_words(&self) -> String {
        match &self.moved_to {
            Some(to) => format!("The worktree {} is now in {to}", self.name()),
            None => format!("The worktree {} was removed", self.name()),
        }
    }

    /// `other` is this worktree in another folder: git lets a branch be in one worktree only.
    /// On no branch the commit has to do.
    fn is_moved(&self, other: &Self) -> bool {
        match self.uses() {
            Some(branch) => other.uses() == Some(branch),
            None => other.uses().is_none() && self.head.is_some() && self.head == other.head,
        }
    }

    /// The name of its folder.
    pub fn name(&self) -> &str {
        folder_name(&self.path)
    }

    /// Its branch, or the short commit it stands on; empty for a bare folder.
    pub fn place(&self) -> String {
        self.branch.clone().unwrap_or_else(|| {
            self.head
                .as_deref()
                .filter(|_| !self.is_bare)
                .map(short_sha)
                .unwrap_or_default()
        })
    }

    /// The branch that git lets no other folder check out: the one checked out in it, or the
    /// one that a rebase or a bisect in it goes back to.
    pub fn uses(&self) -> Option<&str> {
        self.branch.as_deref().or(self.held_branch.as_deref())
    }

    /// How it uses its branch, in words.
    fn using(&self) -> &'static str {
        if self.branch.is_some() {
            "checked out"
        } else {
            "being rebased or bisected"
        }
    }

    /// `branch` is in use here, in words: "x is checked out in the worktree shop-login".
    pub fn in_use(&self, branch: &str) -> String {
        format!(
            "{branch} is {} in the worktree {}",
            self.using(),
            self.name()
        )
    }

    /// The same for a place that names the branch already: "checked out in shop-login".
    pub fn used_here(&self) -> String {
        format!("{} in {}", self.using(), self.name())
    }

    /// The same as a line of its own: "Checked out in shop-login".
    pub fn used_here_line(&self) -> String {
        let mut line = self.used_here();
        if let Some(first) = line.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        line
    }

    /// Git forgets it when the missing ones are cleaned up, unless it is locked.
    pub fn is_forgettable(&self) -> bool {
        !self.is_main && matches!(self.missing, Some(Missing::NoFolder | Missing::Unlinked))
    }

    /// Why it can't be opened, or `None` when it can.
    pub fn why_not_open(&self) -> Option<&'static str> {
        self.missing
            .map(Missing::why)
            .or(self.is_bare.then_some(OPEN_BARE))
    }

    /// Why "Remove" is off, or `None`. A locked worktree is not among them: the action then
    /// offers to unlock it first.
    pub fn why_not_remove(&self) -> Option<&'static str> {
        if self.is_main {
            return Some(REMOVE_MAIN);
        }
        if let Some(why @ (Missing::Link | Missing::Foreign | Missing::Unreadable)) = self.missing {
            return Some(why.why());
        }
        self.is_current.then_some(REMOVE_CURRENT)
    }

    /// Why "Lock" and "Unlock" are off, or `None`.
    pub fn why_not_lock(&self) -> Option<&'static str> {
        self.is_main.then_some(LOCK_MAIN)
    }

    /// The folder `inner` is inside this one.
    fn holds(&self, inner: &str) -> bool {
        inner
            .strip_prefix(self.path.trim_end_matches(['/', '\\']))
            .is_some_and(|rest| rest.starts_with(['/', '\\']))
    }
}

/// The worktrees of one repository, the main folder first, then by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Worktrees {
    /// The rows.
    pub list: Vec<Worktree>,
    /// The worktree that the tab shows, once its folder was removed by another program. The rows
    /// are the other ones as they were before: nothing can be read from here any more.
    pub removed: Option<Worktree>,
}

impl Worktrees {
    /// `list` in the order it is shown.
    pub fn new(mut list: Vec<Worktree>) -> Self {
        list.sort_by_cached_key(|w| (!w.is_main, w.name().to_lowercase(), w.path.clone()));
        Self {
            list,
            removed: None,
        }
    }

    /// This list once the folder of the tab's own worktree is gone, or was moved to `moved_to`;
    /// `None` in the tab of the main folder.
    pub(crate) fn without_own(&self, moved_to: Option<String>) -> Option<Self> {
        let mut list = self.list.clone();
        let own = list.iter().position(|w| w.is_current && !w.is_main)?;
        let mut removed = list.remove(own);
        if let Some(to) = &moved_to {
            list.retain(|w| &w.path != to);
            list.push(Worktree {
                path: to.clone(),
                is_current: false,
                ..removed.clone()
            });
        }
        removed.moved_to = moved_to;
        Some(Self {
            removed: Some(removed),
            ..Self::new(list)
        })
    }

    /// The worktrees of `before` that are no longer here, each with its new folder when it was
    /// only moved.
    pub(crate) fn gone_since(&self, before: &Self) -> Vec<Worktree> {
        let gone = before.list.iter().filter(|w| self.at(&w.path).is_none());
        gone.map(|w| {
            let new = |now: &&Worktree| before.at(&now.path).is_none() && w.is_moved(now);
            Worktree {
                moved_to: self.list.iter().find(new).map(|now| now.path.clone()),
                ..w.clone()
            }
        })
        .collect()
    }

    /// The real path of the folder that the tab shows or showed.
    pub(crate) fn own_path(&self) -> Option<&str> {
        let own = self.list.iter().find(|w| w.is_current);
        own.or(self.removed.as_ref()).map(|w| w.path.as_str())
    }

    /// The main folder, when it can be opened.
    pub fn main_to_open(&self) -> Option<&Worktree> {
        let main = self.list.iter().find(|w| w.is_main)?;
        main.why_not_open().is_none().then_some(main)
    }

    /// The worktree in the folder `path`.
    pub fn at(&self, path: &str) -> Option<&Worktree> {
        self.list.iter().find(|w| w.path == path)
    }

    /// The main folder.
    fn main_folder(&self) -> Option<&str> {
        self.list
            .iter()
            .find(|w| w.is_main)
            .map(|w| w.path.as_str())
    }

    /// The name of the repository, after its main folder.
    pub fn repository(&self) -> Option<&str> {
        self.main_folder().map(repository_name)
    }

    /// The worktree other than the tab's own that uses `branch`: git lets a branch be in one
    /// folder only.
    pub fn with_branch(&self, branch: &str) -> Option<&Worktree> {
        self.list
            .iter()
            .find(|w| !w.is_current && w.uses() == Some(branch))
    }

    /// The missing ones that "Clean up" forgets (locked ones stay).
    pub fn to_clean_up(&self) -> impl Iterator<Item = &Worktree> {
        self.list.iter().filter(|w| w.is_forgettable() && !w.locked)
    }

    /// A worktree whose folder is inside the folder of `outer`: removing that one would delete
    /// this one too.
    pub fn inside(&self, outer: &Worktree) -> Option<&Worktree> {
        self.list.iter().find(|w| outer.holds(&w.path))
    }

    /// The counts of `before` for the rows that are still here and have none.
    pub(crate) fn keep_counts(&mut self, before: &Self) {
        for w in self.list.iter_mut().filter(|w| w.changes.is_none()) {
            w.changes = before.at(&w.path).and_then(|b| b.changes);
        }
    }
}

// ---------------------------------------------------------------------- removing one

/// What removing a worktree loses, read before asking.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts the core reads about a worktree"
)]
pub struct WorktreeLoss {
    /// The commit it stands on.
    pub head: Option<String>,
    /// Its branch.
    pub branch: Option<String>,
    /// It is locked.
    pub locked: bool,
    /// The folder isn't there: removing it only makes git forget it.
    pub missing: bool,
    /// Staged files.
    pub staged: Vec<String>,
    /// Changed files.
    pub unstaged: Vec<String>,
    /// New files.
    pub untracked: Vec<String>,
    /// Files with conflicts.
    pub conflicted: Vec<String>,
    /// Changed files that git was told not to look at.
    pub unwatched: Vec<String>,
    /// The rebase, merge or other operation in progress.
    pub operation: OperationKind,
    /// Commits that no branch, tag or remote holds once the folder is gone.
    pub commits: u32,
    /// Commits that nothing else holds once its branch is deleted as well.
    pub branch_commits: u32,
    /// Ignored files that look like local settings, keys or data.
    pub settings: Vec<String>,
    /// The other ignored files and folders that no known tool makes.
    pub ignored: Vec<String>,
    /// Those of `ignored` that could not be looked through to their end.
    pub unread: Vec<String>,
    /// Ignored files and folders that are build output, which can be made again.
    pub build: Vec<String>,
    /// Folders inside it that are repositories of their own.
    pub nested: Vec<String>,
    /// Folders inside it that are other worktrees of the repository.
    pub worktrees: Vec<String>,
    /// It has submodules, so git removes it only with force.
    pub has_submodules: bool,
    /// The repositories of its submodules are stored with it and go too.
    pub submodule_data: bool,
    /// Changes that a rebase or a merge set aside, which only the worktree keeps.
    pub set_aside: Vec<SetAside>,
    /// It has git settings that hold for it alone.
    pub own_config: bool,
    /// The files that are named above, as they were then.
    pub written: Vec<LostFile>,
    /// The core's mark of all of it: the removal goes on only while it stays the same.
    pub fingerprint: String,
}

/// Changes that a rebase or a merge with `--autostash` took out of a worktree until it ends. No
/// stash list has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    /// The commit that holds them.
    pub commit: String,
    /// The changed files.
    pub files: Vec<String>,
}

/// A file that goes with a worktree: its size and the time tell whether somebody went on writing
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LostFile {
    /// Where it is, relative to the worktree.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last written, in milliseconds since the Unix epoch.
    pub modified: i64,
}

impl Default for WorktreeLoss {
    fn default() -> Self {
        Self {
            head: None,
            branch: None,
            locked: false,
            missing: false,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
            conflicted: Vec::new(),
            unwatched: Vec::new(),
            operation: OperationKind::None,
            commits: 0,
            branch_commits: 0,
            settings: Vec::new(),
            ignored: Vec::new(),
            unread: Vec::new(),
            build: Vec::new(),
            nested: Vec::new(),
            worktrees: Vec::new(),
            has_submodules: false,
            submodule_data: false,
            set_aside: Vec::new(),
            own_config: false,
            written: Vec::new(),
            fingerprint: String::new(),
        }
    }
}

impl WorktreeLoss {
    /// The changed, staged, new and conflicted files, which git protects.
    fn protected(&self) -> impl Iterator<Item = &String> {
        [
            &self.staged,
            &self.unstaged,
            &self.untracked,
            &self.conflicted,
        ]
        .into_iter()
        .flatten()
    }

    /// Every file with changes, also those that git doesn't look at.
    fn files(&self) -> impl Iterator<Item = &String> {
        self.protected().chain(&self.unwatched)
    }

    /// git refuses to remove it without force.
    pub fn needs_force(&self) -> bool {
        self.has_submodules || self.protected().next().is_some()
    }

    /// Everything `now` would lose was already named by the question that showed this one, and
    /// answered with yes; `with_branch` when its branch goes too. A file that was written since
    /// is not what was named. Build output is not lost: it is made again.
    pub fn covers(&self, now: &Self, with_branch: bool) -> bool {
        let named = |before: &[String], after: &[String]| after.iter().all(|p| before.contains(p));
        let files: Vec<&String> = self.files().collect();
        let branch = !with_branch
            || (self.branch == now.branch
                && (now.branch_commits == 0
                    || (self.head == now.head && now.branch_commits <= self.branch_commits)));
        let commits = now.commits == 0 || (self.head == now.head && now.commits <= self.commits);
        let written: HashSet<&LostFile> = self.written.iter().collect();
        now.files().all(|p| files.contains(&p))
            && now.written.iter().all(|f| written.contains(f))
            && named(&self.settings, &now.settings)
            && named(&self.nested, &now.nested)
            && named(&self.ignored, &now.ignored)
            && named(&self.unread, &now.unread)
            && named(&self.worktrees, &now.worktrees)
            && branch
            && commits
            && self.missing == now.missing
            && (self.locked || !now.locked)
            && (now.operation == OperationKind::None || now.operation == self.operation)
            && (self.has_submodules || !now.has_submodules)
            && (self.submodule_data || !now.submodule_data)
            && now.set_aside.iter().all(|s| self.set_aside.contains(s))
            && (self.own_config || !now.own_config)
    }
}

/// How far the question about a removal is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveStage {
    /// Reading what would be lost: nothing can be answered yet.
    Reading,
    /// The question shows what is lost and waits for the answer.
    Asking,
    /// What would be lost can't be read, and why: the worktree can't be removed from here.
    Unreadable(String),
    /// The answer was yes: it is being removed.
    Removing,
}

/// The question "Remove the worktree x?" ([`Modal::RemoveWorktree`](crate::Modal)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveWorktree {
    /// Its number: an answer that was read for an earlier question is not for this one.
    pub number: u64,
    /// The repository whose tab asks.
    pub repo_id: String,
    /// The worktree.
    pub worktree: Worktree,
    /// How far it is.
    pub stage: RemoveStage,
    /// What is lost, once read.
    pub loss: WorktreeLoss,
    /// Its tab has a commit message that was not used yet.
    pub unsaved: bool,
    /// "Also delete the branch".
    pub delete_branch: bool,
    /// It is asked again: something changed that the question did not name.
    pub again: bool,
}

impl RemoveWorktree {
    /// The question before anything is read.
    pub fn of(repo_id: impl Into<String>, worktree: Worktree) -> Self {
        Self {
            number: 0,
            repo_id: repo_id.into(),
            worktree,
            stage: RemoveStage::Reading,
            loss: WorktreeLoss::default(),
            unsaved: false,
            delete_branch: false,
            again: false,
        }
    }

    /// The dialog's title.
    pub fn title(&self) -> String {
        let name = self.worktree.name();
        match self.stage {
            RemoveStage::Unreadable(_) => format!("Can't remove {name}"),
            _ => format!("Remove the worktree {name}?"),
        }
    }

    /// The button that leaves everything as it is.
    pub fn close_button(&self) -> &'static str {
        match self.stage {
            RemoveStage::Unreadable(_) => "Close",
            _ => "Cancel",
        }
    }

    /// The first sentence: what happens to the folder.
    pub fn lead(&self) -> String {
        let path = &self.worktree.path;
        match &self.stage {
            RemoveStage::Reading => format!("Reading what is in {path}"),
            RemoveStage::Unreadable(why) => format!(
                "Gitaverse can't read what is in {path}, so it can't say what would be lost and \
                 doesn't remove it. {why}"
            ),
            RemoveStage::Asking | RemoveStage::Removing if self.loss.missing => format!(
                "The folder {path} isn't there, so git only forgets it. If it is on a disk that \
                 isn't connected, connect the disk first."
            ),
            RemoveStage::Asking | RemoveStage::Removing => {
                format!("The folder {path} is deleted with everything in it.")
            }
        }
    }

    /// What is lost, one line each; empty when every file is committed and nothing else is lost.
    /// Build output is apart, in [`made_again`](Self::made_again).
    pub fn lost(&self) -> Vec<String> {
        let l = &self.loss;
        let mut out = Vec::new();
        let mut files = |list: &[String], one: &str, many: &str| {
            if !list.is_empty() {
                out.push(format!(
                    "{}: {}",
                    counted(list.len(), one, many),
                    names(list)
                ));
            }
        };
        files(&l.unstaged, "changed file", "changed files");
        files(&l.staged, "staged file", "staged files");
        files(&l.untracked, "new file", "new files");
        files(&l.conflicted, "file with conflicts", "files with conflicts");
        files(
            &l.unwatched,
            "changed file that git was told not to look at",
            "changed files that git was told not to look at",
        );
        // Without the folder git no longer says which operation it was.
        let by = operation_name(l.operation).map_or("git".to_owned(), |o| format!("the {o}"));
        for set_aside in &l.set_aside {
            files(
                &set_aside.files,
                &format!("changed file that {by} set aside"),
                &format!("changed files that {by} set aside"),
            );
        }
        if let Some(operation) = operation_name(l.operation) {
            out.push(format!("The {operation} in progress"));
        }
        if l.commits > 0 {
            out.push(format!(
                "{} that no branch, tag or remote has",
                counted(l.commits as usize, "commit", "commits")
            ));
        }
        if self.unsaved {
            out.push("The commit message written in its tab".to_owned());
        }
        if !l.nested.is_empty() {
            out.push(format!(
                "{} inside it: {}",
                counted(l.nested.len(), "other repository", "other repositories"),
                names(&l.nested)
            ));
        }
        if l.submodule_data {
            out.push("The repositories of its submodules".to_owned());
        }
        if !l.settings.is_empty() {
            out.push(format!(
                "Local settings that git ignores: {}",
                names(&l.settings)
            ));
        }
        let ignored: Vec<String> = l
            .ignored
            .iter()
            .filter(|p| !l.unread.contains(p))
            .cloned()
            .collect();
        if !ignored.is_empty() {
            out.push(format!("Other files that git ignores: {}", names(&ignored)));
        }
        if l.own_config {
            out.push("Git settings of this worktree only".to_owned());
        }
        if !l.unread.is_empty() {
            out.push(format!(
                "{} that could not be looked through completely: {}",
                counted(l.unread.len(), "ignored folder", "ignored folders"),
                names(&l.unread)
            ));
        }
        out
    }

    /// What goes too and is not lost, because a build or an install makes it again.
    pub fn made_again(&self) -> Option<String> {
        let build = &self.loss.build;
        (!build.is_empty()).then(|| format!("Build output: {}", names(build)))
    }

    /// What is said about Undo; `None` when no file is deleted, or nothing is known yet.
    pub fn undo_note(&self) -> Option<&'static str> {
        let known = matches!(self.stage, RemoveStage::Asking | RemoveStage::Removing);
        (known && !self.loss.missing).then_some(UNDO_COMMITTED)
    }

    /// The branch that can be deleted as well ("Also delete the branch x"), if there is one.
    pub fn branch(&self) -> Option<&str> {
        self.loss
            .branch
            .as_deref()
            .filter(|_| self.stage != RemoveStage::Reading)
    }

    /// That the branch stays, while the question is not about it.
    pub fn branch_stays(&self) -> Option<String> {
        let branch = self.branch().filter(|_| !self.delete_branch)?;
        Some(format!("The branch {branch} and its commits stay."))
    }

    /// What to know before the branch is deleted as well: it is not merged.
    pub fn branch_note(&self) -> Option<String> {
        let branch = self.branch()?;
        (self.loss.branch_commits > 0).then(|| {
            format!(
                "{branch} isn't merged: {} only on it.",
                match self.loss.branch_commits {
                    1 => "1 commit is".to_owned(),
                    n => format!("{n} commits are"),
                }
            )
        })
    }

    /// The question can be answered with yes.
    pub fn can_remove(&self) -> bool {
        self.stage == RemoveStage::Asking
    }

    /// Something is lost that nothing brings back; build output doesn't count, it can be made
    /// again.
    pub fn loses(&self) -> bool {
        let l = &self.loss;
        l.files().next().is_some()
            || l.operation != OperationKind::None
            || l.commits > 0
            || self.unsaved
            || !l.nested.is_empty()
            || l.submodule_data
            || !l.set_aside.is_empty()
            || l.own_config
            || !l.settings.is_empty()
            || !l.ignored.is_empty()
            || (self.delete_branch && l.branch_commits > 0)
    }

    /// The button that removes it.
    pub fn button(&self) -> &'static str {
        if self.loss.files().next().is_some() || !self.loss.set_aside.is_empty() {
            "Lose the changes and remove"
        } else {
            "Remove worktree"
        }
    }
}

/// An operation in progress, in words.
fn operation_name(kind: OperationKind) -> Option<&'static str> {
    Some(match kind {
        OperationKind::None => return None,
        OperationKind::Merge => "merge",
        OperationKind::Rebase => "rebase",
        OperationKind::CherryPick => "cherry-pick",
        OperationKind::Revert => "revert",
        OperationKind::Bisect => "bisect",
    })
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first names of `list`, and how many more there are.
fn names(list: &[String]) -> String {
    let shown = list
        .iter()
        .take(NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    match list.len().saturating_sub(NAMED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The title of the question about cleaning up.
pub fn clean_up_title(missing: &[Worktree]) -> &'static str {
    match missing {
        [_] => "Clean up the missing worktree?",
        _ => "Clean up missing worktrees?",
    }
}

/// The body of the question about cleaning up: the folders on a line each and what is wrong with
/// them, what stays, and what to do instead when a worktree is only somewhere else or cut off.
pub fn clean_up_text(missing: &[Worktree]) -> String {
    let one = missing.len() == 1;
    let mut out = String::from(if one {
        "Git forgets this worktree; no file is deleted.\n"
    } else {
        "Git forgets these worktrees; no file is deleted.\n"
    });
    for w in missing {
        let why = match w.missing {
            Some(Missing::Unlinked) => "the folder is there, but no longer connected",
            _ => "the folder isn't there",
        };
        let _ = write!(out, "\n{} ({why})", w.path);
    }
    out.push_str("\n\n");
    match missing.iter().filter(|w| w.branch.is_some()).count() {
        0 => {}
        1 => out.push_str("The branch stays. "),
        _ => out.push_str("The branches stay. "),
    }
    let unlinked: Vec<String> = missing
        .iter()
        .filter(|w| w.missing == Some(Missing::Unlinked))
        .map(|w| w.name().to_owned())
        .collect();
    if unlinked.len() < missing.len() {
        out.push_str(if one {
            "If its disk isn't connected, connect it first. If you moved the folder, run “git \
             worktree repair” in it instead. "
        } else {
            "If they are on a disk that isn't connected, connect it first. If you moved a folder, \
             run “git worktree repair” in it instead. "
        });
    }
    if !unlinked.is_empty() {
        let _ = write!(
            out,
            "The files in {} stay, but git forgets what was staged there. To connect {} again, \
             run “git worktree repair” in the main folder instead. ",
            names(&unlinked),
            if unlinked.len() == 1 { "it" } else { "them" }
        );
    }
    out.push_str("This can't be undone.");
    out
}

/// What is lost when git forgets `missing`, a line each: the commits that only they hold, and
/// the changes that a rebase or a merge in them set aside.
pub fn clean_up_lost(missing: &[Worktree]) -> Vec<String> {
    let commits = with_loose_commits(missing).map(|w| {
        let head = w.head.as_deref().map(short_sha).unwrap_or_default();
        let name = w.name();
        match w.loose_commits {
            Some(1) => format!("1 commit of {name} that is on no branch: {head}"),
            Some(n) => {
                format!("{n} commits of {name} that are on no branch, the last one is {head}")
            }
            None => {
                format!("Perhaps commits of {name}: whether a branch has {head} can't be read")
            }
        }
    });
    let changes = missing.iter().flat_map(|w| {
        let name = w.name();
        let read = w.set_aside.iter().map(move |s| {
            format!(
                "{} of {name} that git set aside: {}",
                counted(s.files.len(), "changed file", "changed files"),
                names(&s.files)
            )
        });
        let unread = w
            .set_aside_unread
            .then(|| format!("Perhaps changes of {name} that git set aside: they can't be read"));
        read.chain(unread)
    });
    commits.chain(changes).collect()
}

/// What `missing` lose, in a word for the buttons and the message: "commits", "changes" or both.
pub(crate) fn clean_up_loses(missing: &[Worktree]) -> Option<&'static str> {
    let commits = with_loose_commits(missing).next().is_some();
    let changes = missing
        .iter()
        .any(|w| w.set_aside_unread || !w.set_aside.is_empty());
    match (commits, changes) {
        (true, true) => Some("commits and changes"),
        (true, false) => Some("commits"),
        (false, true) => Some("changes"),
        (false, false) => None,
    }
}

/// The missing worktrees whose commits may be lost when git forgets them.
pub(crate) fn with_loose_commits(missing: &[Worktree]) -> impl Iterator<Item = &Worktree> {
    missing
        .iter()
        .filter(|w| w.branch.is_none() && w.head.is_some() && w.loose_commits != Some(0))
}

/// A free name for the branch that keeps something of `w`: `kept-<folder>`, with `what` after it.
pub(crate) fn kept_branch_name(w: &Worktree, what: &str, taken: &[String]) -> String {
    let base = format!("kept-{}{what}", file_name_of(w.name()));
    let mut name = base.clone();
    let mut n = 1_u32;
    while taken.contains(&name) {
        n += 1;
        name = format!("{base}-{n}");
    }
    name
}

// ---------------------------------------------------------------------- making one

/// What a new worktree checks out.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WorktreeSource {
    /// A local branch.
    Branch(String),
    /// A branch of a remote (`origin/x`): it gets the local branch `name`, which follows it.
    Remote {
        /// The remote branch, with its remote.
        branch: String,
        /// The local branch.
        name: String,
    },
    /// A new branch.
    New {
        /// The branch.
        name: String,
        /// The branch, tag or commit it starts at.
        at: String,
    },
}

/// A branch the dialog can check out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchChoice {
    /// Its name (`origin/x` for a remote one).
    pub name: String,
    /// It is only on a remote.
    pub remote: bool,
    /// How and where a worktree uses it ("checked out in shop-login"): it can't be chosen.
    pub used_by: Option<String>,
}

/// The branches "Existing branch" offers: the local ones, then the remote ones without a local
/// branch of the same name.
pub fn branch_choices(repo: &RepoMeta, worktrees: &Worktrees) -> Vec<BranchChoice> {
    let local = repo.branches.iter().map(|b| BranchChoice {
        name: b.name.clone(),
        remote: false,
        used_by: worktrees
            .list
            .iter()
            .find(|w| w.uses() == Some(&b.name))
            .map(Worktree::used_here),
    });
    let remote = repo.remotes.iter().flat_map(|r| {
        r.branches
            .iter()
            .filter(|b| {
                let short = local_name(&r.remote, &b.name);
                !repo.branches.iter().any(|l| l.name == short)
            })
            .map(|b| BranchChoice {
                name: b.name.clone(),
                remote: true,
                used_by: None,
            })
    });
    local.chain(remote).collect()
}

/// `origin/x` of the remote `origin` → `x`.
fn local_name<'a>(remote: &str, branch: &'a str) -> &'a str {
    branch
        .strip_prefix(remote)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(branch)
}

/// Why the new branch `name` can't be beside the branches there are: git keeps `a/b` in a folder
/// `a`, so the branch `a` can't exist at the same time.
fn name_clash(repo: &RepoMeta, name: &str) -> Option<String> {
    let below = |outer: &str, inner: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    let other = repo
        .branches
        .iter()
        .find(|b| below(name, &b.name) || below(&b.name, name))?;
    Some(format!(
        "{name} can't be used, because the branch {} exists.",
        other.name
    ))
}

/// A field of the "New worktree" dialog, where what is wrong with it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorktreeField {
    /// The new branch's name.
    Name,
    /// Where the new branch starts.
    Start,
    /// The existing branch.
    Branch,
    /// The folder.
    Folder,
}

/// The "New worktree" dialog's form ([`Modal::NewWorktree`](crate::Modal)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorktree {
    /// The repository whose tab asks.
    pub repo_id: String,
    /// "New branch" (else "Existing branch").
    pub new_branch: bool,
    /// The new branch's name, as typed.
    pub name: String,
    /// The branch, tag or commit the new branch starts at.
    pub start: String,
    /// The start the dialog was opened for: it stays among the choices.
    pub asked: String,
    /// The existing branch chosen (`origin/x` for a remote one); empty when none is.
    pub branch: String,
    /// The filter of the existing branches, as typed.
    pub filter: String,
    /// The folder.
    pub folder: String,
    /// The folder was typed or picked, so the branch no longer changes it.
    pub folder_set: bool,
    /// It is being made (the buttons are disabled).
    pub running: bool,
    /// What is wrong, in words, by field.
    pub errors: BTreeMap<WorktreeField, String>,
    /// Why git could not make it.
    pub error: Option<String>,
}

impl NewWorktree {
    /// The dialog for a new branch that starts at `start`.
    pub fn at(repo_id: impl Into<String>, start: impl Into<String>) -> Self {
        let start = start.into();
        Self {
            repo_id: repo_id.into(),
            new_branch: true,
            name: String::new(),
            asked: start.clone(),
            start,
            branch: String::new(),
            filter: String::new(),
            folder: String::new(),
            folder_set: false,
            running: false,
            errors: BTreeMap::new(),
            error: None,
        }
    }

    /// The branch the worktree gets, as far as it is known: what the folder is named after.
    pub fn branch_name(&self, repo: &RepoMeta) -> String {
        if self.new_branch {
            return self.name.trim().to_owned();
        }
        repo.remotes
            .iter()
            .find(|r| r.branches.iter().any(|b| b.name == self.branch))
            .filter(|_| !repo.branches.iter().any(|b| b.name == self.branch))
            .map_or(self.branch.as_str(), |r| {
                local_name(&r.remote, &self.branch)
            })
            .to_owned()
    }

    /// What to check out.
    ///
    /// # Errors
    ///
    /// What is wrong with each field.
    pub fn source(
        &self,
        repo: &RepoMeta,
        worktrees: &Worktrees,
    ) -> Result<WorktreeSource, BTreeMap<WorktreeField, String>> {
        let mut errors = BTreeMap::new();
        let source = if self.new_branch {
            self.new_source(repo, &mut errors)
        } else {
            self.existing_source(repo, worktrees, &mut errors)
        };
        let folder = self.folder.trim();
        if folder.is_empty() {
            errors.insert(WorktreeField::Folder, "Enter a folder.".to_owned());
        } else if !is_absolute(folder) {
            errors.insert(
                WorktreeField::Folder,
                "Enter the whole path of the folder, from the root of the disk.".to_owned(),
            );
        } else if let Some(w) = worktrees.at(folder.trim_end_matches(['/', '\\'])) {
            errors.insert(
                WorktreeField::Folder,
                format!(
                    "The worktree {} has this folder. Choose another one.",
                    w.name()
                ),
            );
        }
        if errors.is_empty() {
            Ok(source)
        } else {
            Err(errors)
        }
    }

    fn new_source(
        &self,
        repo: &RepoMeta,
        errors: &mut BTreeMap<WorktreeField, String>,
    ) -> WorktreeSource {
        let name = self.name.trim();
        let at = self.start.trim();
        if let Some(why) = check_branch_name(name) {
            errors.insert(WorktreeField::Name, why.to_owned());
        } else if repo.branches.iter().any(|b| b.name == name) {
            errors.insert(
                WorktreeField::Name,
                format!("The branch {name} exists already. Use \"Existing branch\" for it."),
            );
        } else if let Some(why) = name_clash(repo, name) {
            errors.insert(WorktreeField::Name, why);
        }
        if repo.head_state == HeadState::Unborn {
            errors.insert(
                WorktreeField::Start,
                "This repository has no commits yet. Make the first one, then add a worktree."
                    .to_owned(),
            );
        } else if at.is_empty() {
            errors.insert(
                WorktreeField::Start,
                "Choose where the branch starts.".to_owned(),
            );
        }
        WorktreeSource::New {
            name: name.to_owned(),
            at: at.to_owned(),
        }
    }

    fn existing_source(
        &self,
        repo: &RepoMeta,
        worktrees: &Worktrees,
        errors: &mut BTreeMap<WorktreeField, String>,
    ) -> WorktreeSource {
        let choices = branch_choices(repo, worktrees);
        match choices.iter().find(|c| c.name == self.branch) {
            None => {
                errors.insert(WorktreeField::Branch, "Choose a branch.".to_owned());
            }
            Some(c) => {
                if let Some(user) = &c.used_by {
                    errors.insert(WorktreeField::Branch, format!("{} is {user}.", c.name));
                }
                if c.remote {
                    let name = self.branch_name(repo);
                    if let Some(why) = name_clash(repo, &name) {
                        errors.insert(WorktreeField::Branch, why);
                    }
                    return WorktreeSource::Remote {
                        branch: c.name.clone(),
                        name,
                    };
                }
            }
        }
        WorktreeSource::Branch(self.branch.clone())
    }
}

/// `path` starts at the root of a disk (`/…`, `C:\…`, `\\server\…`).
fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
        || path.starts_with("\\\\")
        || matches!(path.as_bytes(), [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic())
}

/// The folder `path` is in; `None` at a root.
fn parent(path: &str) -> Option<&str> {
    let path = path.trim_end_matches(['/', '\\']);
    let i = path.rfind(['/', '\\'])?;
    // "/x" is in "/".
    Some(if i == 0 { &path[..1] } else { &path[..i] })
}

/// `name` in the folder `dir`, with the separator `dir` uses.
fn join(dir: &str, name: &str) -> String {
    let separator = if dir.contains('\\') && !dir.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!("{}{separator}{name}", dir.trim_end_matches(['/', '\\']))
}

/// The system empties this folder by itself.
fn is_temporary(path: &str) -> bool {
    [
        "/tmp",
        "/private/tmp",
        "/var/folders",
        "/private/var/folders",
    ]
    .iter()
    .any(|t| {
        path.strip_prefix(t)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// `text` in characters every file system takes: letters, digits, `.`, `_` and `-`.
fn file_name_of(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_') {
            c
        } else {
            '-'
        };
        if c != '-' || !out.ends_with('-') {
            out.push(c);
        }
    }
    let cut: String = out
        .trim_matches(['-', '.'])
        .chars()
        .take(NAME_MAX)
        .collect();
    cut.trim_end_matches(['-', '.']).to_owned()
}

/// The name of the repository whose main folder is `main`.
fn repository_name(main: &str) -> &str {
    let own = folder_name(main);
    // A bare repository is often `shop.git`, or `.bare` or `.git` inside the project's folder.
    if own.starts_with('.') {
        parent(main).map_or(own, folder_name)
    } else {
        own.strip_suffix(".git").unwrap_or(own)
    }
}

/// The folder name of a new worktree: `<repository>-<branch>`.
fn suggested_name(main: &str, branch: &str) -> String {
    let own = repository_name(main);
    let branch = if branch.is_empty() {
        "worktree"
    } else {
        branch
    };
    file_name_of(&format!("{own}-{branch}"))
}

/// The folder for a new worktree on `branch`: where the other worktrees live when they share a
/// parent folder, else beside the main folder. A shared folder that the system empties by itself
/// is passed over, unless the repository is there too.
pub fn suggested_folder(worktrees: &Worktrees, repo_path: &str, branch: &str) -> String {
    let main = worktrees.main_folder().unwrap_or(repo_path);
    let mut parents = worktrees
        .list
        .iter()
        .filter(|w| !w.is_main && w.missing.is_none())
        .filter_map(|w| parent(&w.path));
    let shared = parents
        .next()
        .filter(|first| parents.all(|p| p == *first))
        .filter(|p| is_temporary(main) || !is_temporary(p));
    let dir = shared.or_else(|| parent(main)).unwrap_or(main);
    join(dir, &suggested_name(main, branch))
}

/// Where the picked folder `dir` puts a new worktree on `branch`.
pub fn folder_in(dir: &str, worktrees: &Worktrees, repo_path: &str, branch: &str) -> String {
    let main = worktrees.main_folder().unwrap_or(repo_path);
    join(dir, &suggested_name(main, branch))
}

#[cfg(test)]
mod tests;
