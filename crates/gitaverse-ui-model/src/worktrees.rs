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

use std::collections::BTreeMap;

pub(crate) use self::choose::checked_out;
pub use self::choose::{StartChoice, chosen_after_filter, matching_branches, step_branch};
pub use self::menu::{CLEAN_UP_LOCKED, OPEN_CURRENT, WorktreeAction, WorktreeEntry, WorktreeMenu};
use crate::bridge::{HeadState, OperationKind};
use crate::demo::short_sha;
use crate::init::check_branch_name;
use crate::state::{RepoMeta, folder_name};

/// The key of the left panel's section in [`AppState::collapsed`]. Not its title: sessions saved
/// before the section could do anything hold the title as collapsed, and it starts open.
///
/// [`AppState::collapsed`]: crate::AppState::collapsed
pub const WORKTREES_SECTION: &str = "worktrees";
/// The "New worktree" dialog's title.
pub const NEW_WORKTREE_TITLE: &str = "New worktree";
/// The dialog's first sentence: what a worktree is.
pub const NEW_WORKTREE_LEAD: &str = "A second folder of this repository with another branch, so \
                                     you can work on both at the same time.";
/// Why the worktree of the tab in front can't be removed.
pub const REMOVE_CURRENT: &str = "Open another folder of this repository to remove this one";
/// Why the main folder can't be removed.
pub const REMOVE_MAIN: &str = "The main folder of a repository can't be removed";
/// Why the main folder can't be locked.
pub const LOCK_MAIN: &str = "The main folder of a repository can't be locked";
/// Why a worktree without its folder can't be opened.
pub const OPEN_MISSING: &str = "The folder isn't there";
/// Why a bare main folder can't be opened.
pub const OPEN_BARE: &str = "This folder holds only the history, no files";
/// What every question about a removal says about Undo.
pub const UNDO_COMMITTED: &str = "Undo brings back only the committed files.";
/// What the question says when it is asked again.
pub const CHANGED_MEANWHILE: &str =
    "The folder changed while this question was open. Look again at what is lost.";

/// File names a line of the question lists before "and N more".
const NAMED: usize = 3;
/// The longest suggested folder name, in characters (file systems stop at 255 bytes).
const NAME_MAX: usize = 60;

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
    /// Its folder isn't there, and why git thinks so.
    pub missing: Option<String>,
    /// Changed files in it: `None` until read, or when they can't be read.
    /// [`AppState::worktree_changes`](crate::AppState::worktree_changes) also knows them for the
    /// tab's own worktree.
    pub changes: Option<u32>,
}

impl Worktree {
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

    /// Why it can't be opened, or `None` when it can.
    pub fn why_not_open(&self) -> Option<&'static str> {
        if self.missing.is_some() {
            return Some(OPEN_MISSING);
        }
        self.is_bare.then_some(OPEN_BARE)
    }

    /// Why "Remove" is off, or `None`. A locked worktree is not among them: the action then
    /// offers to unlock it first.
    pub fn why_not_remove(&self) -> Option<&'static str> {
        if self.is_main {
            return Some(REMOVE_MAIN);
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
}

impl Worktrees {
    /// `list` in the order it is shown.
    pub fn new(mut list: Vec<Worktree>) -> Self {
        list.sort_by_cached_key(|w| (!w.is_main, w.name().to_lowercase(), w.path.clone()));
        Self { list }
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

    /// The worktree other than the tab's own that has `branch` checked out: git lets a branch
    /// be in one folder only.
    pub fn with_branch(&self, branch: &str) -> Option<&Worktree> {
        self.list
            .iter()
            .find(|w| !w.is_current && w.branch.as_deref() == Some(branch))
    }

    /// The missing ones that "Clean up" forgets (locked ones stay).
    pub fn to_clean_up(&self) -> impl Iterator<Item = &Worktree> {
        self.list
            .iter()
            .filter(|w| w.missing.is_some() && !w.locked && !w.is_main)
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
    /// The rebase, merge or other operation in progress.
    pub operation: OperationKind,
    /// Commits that no branch, tag or remote holds once the folder is gone.
    pub commits: u32,
    /// Commits that nothing else holds once its branch is deleted as well.
    pub branch_commits: u32,
    /// Ignored files that look like local settings, keys or data.
    pub settings: Vec<String>,
    /// The other ignored files and folders.
    pub ignored: Vec<String>,
    /// Folders inside it that are repositories of their own.
    pub nested: Vec<String>,
    /// It has submodules, so git removes it only with force.
    pub has_submodules: bool,
    /// The repositories of its submodules are stored with it and go too.
    pub submodule_data: bool,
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
            operation: OperationKind::None,
            commits: 0,
            branch_commits: 0,
            settings: Vec::new(),
            ignored: Vec::new(),
            nested: Vec::new(),
            has_submodules: false,
            submodule_data: false,
        }
    }
}

impl WorktreeLoss {
    /// The changed, staged, new and conflicted files.
    fn files(&self) -> impl Iterator<Item = &String> {
        [
            &self.staged,
            &self.unstaged,
            &self.untracked,
            &self.conflicted,
        ]
        .into_iter()
        .flatten()
    }

    /// git refuses to remove it without force.
    pub fn needs_force(&self) -> bool {
        self.has_submodules || self.files().next().is_some()
    }

    /// Everything `now` would lose was already named by the question that showed this one, and
    /// answered with yes; `with_branch` when its branch goes too.
    pub fn covers(&self, now: &Self, with_branch: bool) -> bool {
        let named = |before: &[String], after: &[String]| after.iter().all(|p| before.contains(p));
        let files: Vec<&String> = self.files().collect();
        // The question says that build output goes, without counting it.
        let ignored = !self.ignored.is_empty() || now.ignored.is_empty();
        let branch = !with_branch
            || (self.branch == now.branch
                && (now.branch_commits == 0
                    || (self.head == now.head && now.branch_commits <= self.branch_commits)));
        let commits = now.commits == 0 || (self.head == now.head && now.commits <= self.commits);
        now.files().all(|p| files.contains(&p))
            && named(&self.settings, &now.settings)
            && named(&self.nested, &now.nested)
            && ignored
            && branch
            && commits
            && self.missing == now.missing
            && (now.operation == OperationKind::None || now.operation == self.operation)
            && (self.has_submodules || !now.has_submodules)
            && (self.submodule_data || !now.submodule_data)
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
        format!("Remove the worktree {}?", self.worktree.name())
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
        if !l.ignored.is_empty() {
            out.push(format!(
                "Other ignored files, such as build output: {}",
                names(&l.ignored)
            ));
        }
        out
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
            || !l.settings.is_empty()
            || (self.delete_branch && l.branch_commits > 0)
    }

    /// The button that removes it.
    pub fn button(&self) -> &'static str {
        if self.loss.files().next().is_some() {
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

/// The body of the question "Clean up missing worktrees?".
pub fn clean_up_text(missing: &[Worktree]) -> String {
    let rows: Vec<&str> = missing.iter().map(|w| w.path.as_str()).collect();
    let rows = rows.join("\n");
    format!(
        "Git forgets these worktrees; no file is deleted.\n{rows}\nA worktree on a disk that isn't \
         connected looks missing too: connect the disk first to keep it. This can't be undone."
    )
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
    /// The worktree that has it checked out, by folder name: it can't be chosen.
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
            .find(|w| w.branch.as_deref() == Some(&b.name))
            .map(|w| w.name().to_owned()),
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
                    errors.insert(
                        WorktreeField::Branch,
                        format!("{} is checked out in the worktree {user}.", c.name),
                    );
                }
                if c.remote {
                    return WorktreeSource::Remote {
                        branch: c.name.clone(),
                        name: self.branch_name(repo),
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
