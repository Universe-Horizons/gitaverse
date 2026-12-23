//! Folders without git (Rust addition, F-028): the folder tab, its home, and the "Initialize
//! git repository" dialog ([`Modal::Init`]) that turns the folder into a repository.
//!
//! A folder whose open fails with `NotARepository` opens in a folder tab (the home folder and a
//! file system root ask first). Initialising runs the core's `init.create`, opens the new
//! repository in the folder tab's place and, when asked, stages everything and commits
//! "Initial commit" through the ordinary staging and commit operations; without a git identity
//! that commit is skipped with a toast pointing to the profile editor.

use gitaverse_kernel::BoxFuture;

use super::repos::TabPlace;
use super::slice::empty_slice;
use super::{AppStore, RunOptions, ready};
use crate::bridge::{BridgeError, PathSet, RepoOp};
use crate::init::{
    FIRST_COMMIT_MESSAGE, FolderHome, FolderSummary, InitDone, InitError, InitField, InitForm,
    folder_tab_id, is_filesystem_root,
};
use crate::state::{Confirm, Modal, Tab, TabKind, ToastAction, ToastOptions, folder_name};
use crate::types::StageState;

/// The toast of "Init new" without a backend (the demo).
pub(crate) const INIT_IN_DEMO: &str = "Init: choose folder, .gitignore template, licence, README";
/// The body of the confirmation before opening the home folder or a file system root.
pub(crate) const WHOLE_FOLDER_BODY: &str = "Imagination will save drawings in it.";

impl AppStore {
    /// The end of [`open_repository`](Self::open_repository) for a folder that is not a
    /// repository (`open_error`): a folder tab, after a confirmation for the home folder or a
    /// file system root. A path that is not a folder keeps the open's error toast.
    pub(super) fn open_folder(
        &self,
        path: String,
        open_error: BridgeError,
    ) -> BoxFuture<'static, bool> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(false);
        };
        let pending = bridge.folder_summary(path.clone(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let summary = pending.await;
            let Some(store) = me.upgrade() else {
                return false;
            };
            let summary = match summary {
                Ok(summary) => Some(summary),
                Err(e) if e.code == "NotFound" || e.code == "NotADirectory" => {
                    tracing::debug!(code = %e.code, "ui.store.openFailed");
                    store.error(
                        format!("Could not open {path}"),
                        ToastOptions::default().and_fix(open_error.message),
                    );
                    return false;
                }
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.folderSummaryFailed");
                    None
                }
            };
            let home = summary.as_ref().is_some_and(|s| s.home);
            if home || is_filesystem_root(&path) {
                let title = if home {
                    "Open your whole home folder?"
                } else {
                    "Open the whole disk?"
                };
                let shown = path.clone();
                let run = store.callback(move |store| {
                    store.show_folder_tab(&shown, summary.clone());
                });
                store.confirm(Confirm {
                    title: title.to_owned(),
                    body: WHOLE_FOLDER_BODY.to_owned(),
                    lost: Vec::new(),
                    label: "Open folder".to_owned(),
                    danger: false,
                    undoable: false,
                    run,
                    alternative: None,
                });
                return false;
            }
            store.show_folder_tab(&path, summary);
            true
        })
    }

    /// Shows the folder tab of `path` (switching to it when it is open) with its home's
    /// `summary`, and remembers the folder in the recent list.
    fn show_folder_tab(&self, path: &str, summary: Option<FolderSummary>) {
        let id = folder_tab_id(path);
        let existing = self.state().tabs.iter().position(|t| t.id == id);
        // The home folder and a disk root are not scanned until the user asks.
        let ask = summary.as_ref().is_some_and(|s| s.home) || is_filesystem_root(path);
        let error = summary
            .is_none()
            .then(|| "Could not read this folder.".to_owned());
        self.set(|s| {
            s.no_git.insert(path.to_owned());
            s.folder_homes
                .insert(path.to_owned(), FolderHome { summary, error });
        });
        self.ensure_folder_repos(path, ask);
        if let Some(i) = existing {
            self.activate_tab(i);
            return;
        }
        self.show_tab(
            Tab {
                id,
                name: folder_name(path).to_owned(),
                kind: TabKind::Folder,
                path: Some(path.to_owned()),
                repo_id: None,
            },
            empty_slice(),
        );
        self.scan_folder_repos_if_idle(path);
        if let Some(bridge) = self.deps.bridge.clone() {
            let remember = bridge.remember_folder(path.to_owned(), self.call_options());
            let me = self.me.clone();
            self.spawn(async move {
                remember.await;
                if let Some(store) = me.upgrade() {
                    store.load_recents().await;
                }
            });
        }
    }

    /// Reads the active folder tab's home again (drawings and files; on tab activation, and
    /// for the view to call when the window gets focus back). A folder that has a `.git` now
    /// (`git init` in a terminal) turns into its repository's tab in place. Its repositories
    /// are then refreshed: scanned when never scanned, scanned again when the scan is older than
    /// a minute or the folder's top-level folder count changed, their summaries reloaded when
    /// older than five seconds.
    pub fn refresh_folder_home(&self) -> BoxFuture<'static, ()> {
        let Some(path) = self.state().active_folder().map(str::to_owned) else {
            return ready(());
        };
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(());
        };
        let pending = bridge.folder_summary(path.clone(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            let became_repo = result.as_ref().is_ok_and(|s| s.has_git);
            let mut folders_changed = false;
            store.update(|s| {
                let before = s
                    .folder_homes
                    .get(&path)
                    .and_then(|h| h.summary.as_ref())
                    .map(|x| x.folders);
                let after = result.as_ref().ok().map(|x| x.folders);
                folders_changed = matches!((before, after), (Some(b), Some(a)) if a != b);
                let home = match result {
                    Ok(summary) => FolderHome {
                        summary: Some(summary),
                        error: None,
                    },
                    Err(e) => FolderHome {
                        summary: None,
                        error: Some(e.message),
                    },
                };
                if s.folder_homes.get(&path) == Some(&home) {
                    return false;
                }
                s.folder_homes.insert(path.clone(), home);
                true
            });
            if became_repo {
                let id = folder_tab_id(&path);
                store.adopt_repository(path, id, None).await;
            } else {
                store.refresh_folder_repos(&path, folders_changed);
            }
        })
    }

    /// Opens the repository now at `path` (just initialised, or initialised outside) in the
    /// place of the folder tab `tab_id`, or in a new tab when there is none; `form` is the init
    /// dialog's choices when it was initialised from it (its first commit is made then).
    /// Resolves to whether the repository is shown.
    fn adopt_repository(
        &self,
        path: String,
        tab_id: String,
        form: Option<InitForm>,
    ) -> BoxFuture<'static, bool> {
        let Some(bridge) = self.deps.bridge.clone() else {
            return ready(false);
        };
        let asked = self.next_seq();
        let pending = bridge.open(path.clone(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else {
                return false;
            };
            let folder = form.as_ref().map(|f| f.folder.clone());
            store.set(|s| {
                for p in std::iter::once(&path).chain(folder.as_ref()) {
                    s.no_git.remove(p);
                    s.folder_homes.remove(p);
                }
            });
            for p in std::iter::once(&path).chain(folder.as_ref()) {
                store.forget_folder_repos(p);
            }
            let snap = match result {
                Ok(snap) => snap,
                Err(e) => {
                    tracing::debug!(code = %e.code, "ui.store.openFailed");
                    store.error(
                        format!("Could not open {path}"),
                        ToastOptions::default().and_fix(e.message),
                    );
                    return false;
                }
            };
            let repo_id = snap.repo_id.clone();
            store.show_snapshot(&snap, asked, &TabPlace::Replace(tab_id));
            let Some(form) = form else { return true };
            store.toast(
                format!("Initialized a git repository in {}", folder_name(&path)),
                ToastOptions::with_icon("check_circle"),
            );
            if form.first_commit {
                store.first_commit(&repo_id).await;
            }
            true
        })
    }

    /// Stages everything and commits [`FIRST_COMMIT_MESSAGE`] in the active repository
    /// `repo_id` (the init dialog's "Make a first commit"). Without a git name and email it is
    /// skipped with a toast pointing to the profile editor.
    fn first_commit(&self, repo_id: &str) -> BoxFuture<'static, ()> {
        let identity_missing = self
            .state()
            .profile
            .view
            .as_ref()
            .is_some_and(|v| !v.global.complete());
        if identity_missing {
            self.skipped_first_commit();
            return ready(());
        }
        let on_repo = |store: &AppStore, repo_id: &str| {
            store
                .active_tab()
                .and_then(|t| t.repo_id)
                .is_some_and(|r| r == repo_id)
        };
        if !on_repo(self, repo_id) {
            return ready(());
        }
        let stage = self.run(
            RepoOp::Stage {
                paths: PathSet::All,
            },
            RunOptions::new("Staging all changes"),
        );
        let repo_id = repo_id.to_owned();
        let me = self.me.clone();
        Box::pin(async move {
            if stage.await.is_none() {
                return;
            }
            let Some(store) = me.upgrade() else { return };
            if !on_repo(&store, &repo_id) {
                return;
            }
            let staged = store
                .state()
                .wip
                .iter()
                .any(|f| f.st != StageState::Unstaged);
            if !staged {
                store.info("Nothing to commit yet: the folder is empty");
                return;
            }
            let mut options = RunOptions::new("Committing · running hooks")
                .done(format!("Committed \"{FIRST_COMMIT_MESSAGE}\""));
            options.on_fail = Some(Box::new(|store: &AppStore, e: BridgeError| {
                store.error(
                    "The first commit was not made",
                    ToastOptions::default().and_fix(e.message),
                );
            }));
            store
                .run(
                    RepoOp::Commit {
                        message: FIRST_COMMIT_MESSAGE.to_owned(),
                        amend: false,
                        no_verify: false,
                    },
                    options,
                )
                .await;
        })
    }

    /// The toast of a first commit skipped for want of a git identity.
    fn skipped_first_commit(&self) {
        let edit = ToastAction {
            label: "Edit profile".to_owned(),
            run: self.callback(AppStore::open_profile_editor),
        };
        self.toast(
            "Skipped the first commit: git doesn't know your name and email yet",
            ToastOptions::with_icon("info")
                .and_fix(
                    "Set them in Profile and git identity (the profile button in the title \
                     bar), then commit.",
                )
                .and_actions(vec![edit])
                .and_ms(9000),
        );
    }

    // ------------------------------------------------------------------ the init dialog

    /// Opens "Initialize git repository" for `folder` with its defaults and loads the template
    /// catalogue (and the profile, for the first commit's label). Without a backend (the demo)
    /// a toast says what it would do.
    pub fn open_init(&self, folder: impl Into<String>) {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(INIT_IN_DEMO, ToastOptions::default());
            return;
        };
        let folder = folder.into();
        if self.state().init.running {
            return;
        }
        let form = InitForm::for_folder(folder.clone());
        self.set(|s| {
            s.init = form;
            s.modal = Some(Modal::Init);
        });
        if self.state().profile.view.is_none() {
            self.spawn(self.load_profile());
        }
        let pending = bridge.init_templates(self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            store.update(|s| {
                if s.init.folder != folder {
                    return false;
                }
                match result {
                    Ok(t) => {
                        s.init.templates = Some(t);
                        s.init.templates_error = None;
                    }
                    Err(e) => s.init.templates_error = Some(e.message),
                }
                true
            });
        });
    }

    /// "Initialize git repository" from the toolbar, the folder home, the status bar or the
    /// palette: the dialog for the active folder tab's folder (or the active Imagination tab's
    /// folder without git); elsewhere it asks for a folder first, as [`init_new`](Self::init_new).
    pub fn init_active(&self) {
        let s = self.state();
        let folder = s.active_folder().map(str::to_owned).or_else(|| {
            let tab = s.active_tab()?;
            (tab.kind == TabKind::Imagination)
                .then(|| s.imagination_git(tab))
                .and_then(|g| match g {
                    crate::imagination::ImaginationGitState::NoGit { folder } => Some(folder),
                    crate::imagination::ImaginationGitState::Repository => None,
                })
        });
        match folder {
            Some(folder) => self.open_init(folder),
            None => self.spawn(self.init_new()),
        }
    }

    /// "Init new" on the start screen: asks for a folder with the picker, then opens the init
    /// dialog for it. Without a backend (the demo) a toast says what it would do.
    pub fn init_new(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.toast(INIT_IN_DEMO, ToastOptions::default());
            return ready(());
        };
        let pending = bridge.pick_folder();
        let me = self.me.clone();
        Box::pin(async move {
            let Some(path) = pending.await else { return };
            if let Some(store) = me.upgrade() {
                store.open_init(path);
            }
        })
    }

    /// Changes the dialog's form (a field typed or toggled); the error of the field changed is
    /// cleared by the specific setters. Ignored while the repository is being created.
    pub fn edit_init(&self, f: impl FnOnce(&mut InitForm)) {
        self.update(|s| {
            if s.init.running {
                return false;
            }
            let before = s.init.clone();
            f(&mut s.init);
            s.init != before
        });
    }

    /// Clears the dialog's error at `field` (and the error of no field).
    fn clear_init_error(form: &mut InitForm, field: Option<InitField>) {
        if form
            .error
            .as_ref()
            .is_some_and(|e| e.field.is_none() || e.field == field)
        {
            form.error = None;
        }
    }

    /// "Default branch" typed.
    pub fn set_init_branch(&self, branch: impl Into<String>) {
        let branch = branch.into();
        self.edit_init(|f| {
            f.branch = branch;
            Self::clear_init_error(f, Some(InitField::Branch));
        });
    }

    /// ".gitignore" picked from a single-choice list: `None` for none.
    pub fn set_init_gitignore(&self, name: Option<String>) {
        self.edit_init(|f| {
            f.gitignore = name.into_iter().collect();
            Self::clear_init_error(f, Some(InitField::Gitignore));
        });
    }

    /// ".gitignore" set `name` toggled in a multiple-choice list.
    pub fn toggle_init_gitignore(&self, name: &str) {
        self.edit_init(|f| {
            if let Some(i) = f.gitignore.iter().position(|n| n == name) {
                f.gitignore.remove(i);
            } else {
                f.gitignore.push(name.to_owned());
            }
            Self::clear_init_error(f, Some(InitField::Gitignore));
        });
    }

    /// "Add a README.md" toggled.
    pub fn set_init_readme(&self, on: bool) {
        self.edit_init(|f| f.readme = on);
    }

    /// "Add a licence" toggled.
    pub fn set_init_licence(&self, on: bool) {
        self.edit_init(|f| {
            f.licence = on;
            Self::clear_init_error(f, Some(InitField::Licence));
        });
    }

    /// The licence picked.
    pub fn set_init_licence_id(&self, id: impl Into<String>) {
        let id = id.into();
        self.edit_init(|f| {
            f.licence_id = id;
            Self::clear_init_error(f, Some(InitField::Licence));
        });
    }

    /// "Make a first commit" toggled.
    pub fn set_init_first_commit(&self, on: bool) {
        self.edit_init(|f| f.first_commit = on);
    }

    /// Cancel or Escape: closes the dialog (not while the repository is being created).
    pub fn cancel_init(&self) {
        self.update(|s| {
            if s.init.running || s.modal != Some(Modal::Init) {
                return false;
            }
            s.modal = None;
            s.init.error = None;
            true
        });
    }

    /// Initialize or Enter: checks the form (its finding is shown at its field and nothing is
    /// sent), then creates the repository. On success the dialog closes and the folder tab
    /// becomes the repository's tab (then the first commit, when asked); on failure the dialog
    /// stays open with the error and the tab stays a folder tab.
    pub fn submit_init(&self) {
        let s = self.state();
        if s.init.running || s.modal != Some(Modal::Init) {
            return;
        }
        let form = s.init.clone();
        let request = match form.request() {
            Ok(r) => r,
            Err(e) => {
                self.set(|s| s.init.error = Some(e));
                return;
            }
        };
        let Some(bridge) = self.deps.bridge.clone() else {
            self.set(|s| s.init.error = Some(InitError::general(INIT_IN_DEMO)));
            return;
        };
        self.set(|s| {
            s.init.running = true;
            s.init.error = None;
        });
        let pending = bridge.init_repository(request, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            let done: InitDone = match result {
                Ok(done) => done,
                Err(e) => {
                    tracing::debug!("ui.store.initFailed");
                    store.set(|s| {
                        s.init.running = false;
                        s.init.error = Some(e);
                    });
                    return;
                }
            };
            store.set(|s| {
                s.init.running = false;
                if s.modal == Some(Modal::Init) {
                    s.modal = None;
                }
            });
            let path = if done.path.is_empty() {
                form.folder.clone()
            } else {
                done.path
            };
            // The folder tab is keyed by the folder the dialog was opened for.
            let tab_id = folder_tab_id(&form.folder);
            store.adopt_repository(path, tab_id, Some(form)).await;
        });
    }
}
