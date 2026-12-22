//! Dialogs, menus, panels, the command palette and keyboard navigation (TS store sections
//! "layout and misc", "command palette" and "keyboard navigation"). Rust additions: Go to
//! branch (the palette's branches mode), going to a lane or a commit that a hidden lane holds,
//! and the branch's or the graph's first and newest commit (Home/End, Ctrl+Home/End).

use super::AppStore;
use crate::bridge::CheckoutPolicy;
use crate::demo::lane;
use crate::graph::{head_of, lane_commits, next_col};
use crate::state::{
    BottomPane, Callback, Confirm, Modal, PaletteMode, PullMode, Selection, TabKind, ThemeKind,
};
use crate::types::LaneKind;
use crate::worktrees::RemoveStage;

/// An entry of the command palette (TS `PaletteItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteItem {
    /// Section heading (`Commands`, `Settings`, `Branches`, `Files`, `Repositories`, ...).
    pub section: String,
    /// What it says; the fuzzy matcher searches it.
    pub label: String,
    /// Its shortcut as the palette shows it (`Ctrl Shift F`), empty for none.
    pub keys: String,
    /// What it does.
    pub run: Callback,
}

/// Closes the active tab's Architecture menu, if one is open.
fn close_arch_menu(s: &mut crate::state::AppState) {
    if let Some(key) = s.architecture_key()
        && let Some(v) = s.architecture.views.get_mut(&key)
    {
        v.menu = None;
    }
}

/// The open dialog stays while what it was answered with is being done: a repository or a
/// worktree is being made, or a worktree removed.
fn stays_open(s: &crate::state::AppState) -> bool {
    match s.modal {
        Some(Modal::Init) => s.init.running,
        Some(Modal::NewWorktree) => s.new_worktree.as_ref().is_some_and(|f| f.running),
        Some(Modal::RemoveWorktree) => s
            .remove_worktree
            .as_ref()
            .is_some_and(|q| q.stage == RemoveStage::Removing),
        _ => false,
    }
}

impl AppStore {
    /// Opens a confirmation dialog (TS `confirm`).
    pub fn confirm(&self, c: Confirm) {
        self.set(|s| s.confirm = Some(c));
    }

    /// Runs the open confirmation and closes it (TS `runConfirm`).
    pub fn run_confirm(&self) {
        if let Some(c) = self.take_confirm() {
            c.run.run();
        }
    }

    /// Runs the second way to go on of the confirmation and closes it.
    pub fn run_confirm_alternative(&self) {
        if let Some(other) = self.take_confirm().and_then(|c| c.alternative) {
            other.run.run();
        }
    }

    fn take_confirm(&self) -> Option<Confirm> {
        let mut taken = None;
        self.update(|s| {
            taken = s.confirm.take();
            taken.is_some()
        });
        taken
    }

    /// Opens a dialog (TS `openModal`).
    pub fn open_modal(&self, modal: Modal) {
        self.set(|s| s.modal = Some(modal));
    }

    /// Closes the dialog and the confirmation (TS `closeModal`); closing the credential
    /// dialog declines the prompt.
    pub fn close_modal(&self) {
        if self.state().modal == Some(Modal::WhatsNew) {
            // A confirmation shows over it: only the confirmation closes.
            if !self.update(|s| s.confirm.take().is_some()) {
                self.close_whats_new();
            }
            return;
        }
        if self.state().modal == Some(Modal::Credential) {
            self.spawn(self.respond_credential(crate::bridge::CredentialAnswer::Decline));
            return;
        }
        if self.state().modal == Some(Modal::AnalysisConsent) {
            self.cancel_consent();
        }
        if self.state().modal == Some(Modal::FlowsConsent) {
            self.cancel_flows_consent();
        }
        if self.state().modal == Some(Modal::ArchExport) {
            self.cancel_arch_export();
        }
        self.set(|s| {
            if s.modal == Some(Modal::Profile) {
                s.profile.error = None;
            }
            if s.modal == Some(Modal::Init) {
                s.init.error = None;
            }
            if !stays_open(s) {
                s.modal = None;
                s.new_worktree = None;
                s.remove_worktree = None;
            }
            s.confirm = None;
        });
    }

    /// Closes the context, pull and drop menus (TS `closeMenus`), and Architecture's menu.
    pub fn close_menus(&self) {
        self.update(|s| {
            let arch_menu = s.active_architecture().is_some_and(|v| v.menu.is_some());
            if s.ctx.is_none()
                && s.worktree_menu.is_none()
                && s.branch_menu.is_none()
                && !s.pull_menu
                && s.drop.is_none()
                && !arch_menu
            {
                return false;
            }
            s.ctx = None;
            s.worktree_menu = None;
            s.branch_menu = None;
            s.pull_menu = false;
            s.drop = None;
            close_arch_menu(s);
            true
        });
    }

    /// Closes the palette, dialogs, confirmations and menus (TS `closeAllOverlays`); returns
    /// whether anything was open. Closing the credential dialog declines the prompt.
    pub fn close_all_overlays(&self) -> bool {
        let s = self.state();
        let open = s.palette
            || s.modal.is_some()
            || s.confirm.is_some()
            || s.ctx.is_some()
            || s.worktree_menu.is_some()
            || s.branch_menu.is_some()
            || s.drop.is_some()
            || s.pull_menu
            || s.active_architecture().is_some_and(|v| v.menu.is_some());
        if !open {
            return false;
        }
        if s.modal == Some(Modal::Credential) {
            self.spawn(self.respond_credential(crate::bridge::CredentialAnswer::Decline));
        }
        if s.modal == Some(Modal::AnalysisConsent) {
            self.cancel_consent();
        }
        if s.modal == Some(Modal::FlowsConsent) {
            self.cancel_flows_consent();
        }
        if s.modal == Some(Modal::ArchExport) {
            self.cancel_arch_export();
        }
        if s.modal == Some(Modal::WhatsNew) {
            // Escape records "What's new" as Close does.
            self.close_whats_new();
        }
        self.set(|s| {
            // Escape discards the profile editor's error as Cancel does.
            if s.modal == Some(Modal::Profile) {
                s.profile.error = None;
            }
            if s.modal == Some(Modal::Init) {
                s.init.error = None;
            }
            s.palette = false;
            s.palette_mode = PaletteMode::Commands;
            if !stays_open(s) {
                s.modal = None;
                s.new_worktree = None;
                s.remove_worktree = None;
            }
            s.confirm = None;
            s.ctx = None;
            s.worktree_menu = None;
            s.branch_menu = None;
            s.drop = None;
            s.pull_menu = false;
            close_arch_menu(s);
        });
        true
    }

    /// Opens the keyboard shortcut sheet (TS `openShortcuts`).
    pub fn open_shortcuts(&self) {
        self.open_modal(Modal::Keys);
    }

    /// The palette's "Toggle left panel": the outline while Architecture is shown (as Ctrl+J;
    /// the owner's decision D3 of 2026-12-17), the repository's left panel otherwise.
    pub fn toggle_left_panel(&self) {
        if self.state().architecture_shown() {
            self.toggle_arch_outline();
        } else {
            self.set(|s| s.left_open = !s.left_open);
        }
    }

    /// Dark, then light, then high contrast (TS `cycleTheme`).
    pub fn cycle_theme(&self) {
        self.set(|s| {
            s.theme = match s.theme {
                ThemeKind::Dark => ThemeKind::Light,
                ThemeKind::Light => ThemeKind::HighContrast,
                ThemeKind::HighContrast => ThemeKind::Dark,
            };
        });
    }

    /// Hides or shows lane `li` in the graph; turns Focus HEAD off (TS `toggleHidden`).
    pub fn toggle_hidden(&self, li: usize) {
        self.set(|s| {
            let hidden = s.hidden.get(&li).copied().unwrap_or(false);
            s.hidden.insert(li, !hidden);
            s.focus_head = false;
        });
    }

    /// Shows only lane `li`, or every lane again (TS `toggleSolo`).
    pub fn toggle_solo(&self, li: usize) {
        self.set(|s| {
            s.solo = if s.solo == Some(li) { None } else { Some(li) };
            s.focus_head = false;
        });
    }

    /// Sets the default pull mode from the pull options menu (TS `setPullMode`).
    pub fn set_pull_mode(&self, mode: PullMode, label: &str) {
        self.set(|s| {
            s.pull_mode = mode;
            s.pull_menu = false;
        });
        self.info(format!("Default pull: {label}"));
    }

    // ------------------------------------------------------------------ command palette

    /// The palette's entries for the current state (TS `paletteItems`): commands, settings,
    /// branches, working files and open repositories; the demo adds its scripted scenarios.
    pub fn palette_items(&self) -> Vec<PaletteItem> {
        let s = self.state();
        let real = self.real().is_some();
        let item = |section: &str, label: &str, keys: &str, run: Callback| PaletteItem {
            section: section.to_owned(),
            label: label.to_owned(),
            keys: keys.to_owned(),
            run,
        };
        let mut items = vec![
            item(
                "Commands",
                "Open repository…",
                "Ctrl O",
                self.callback(|store| store.spawn(store.pick_repository())),
            ),
            item(
                "Commands",
                "Go to branch…",
                "Ctrl G",
                self.callback(AppStore::open_go_to_branch),
            ),
            item(
                "Commands",
                "Fetch all remotes",
                "Ctrl Shift F",
                self.callback(AppStore::fetch),
            ),
            item(
                "Commands",
                "Pull",
                "Ctrl Shift L",
                self.callback(AppStore::pull),
            ),
            item(
                "Commands",
                "Push",
                "Ctrl Shift P",
                self.callback(AppStore::push),
            ),
            item(
                "Commands",
                "Stage all and commit",
                "Ctrl Shift Enter",
                self.callback(|store| {
                    store.stage_all();
                    store.set(|s| s.sel = Selection::Wip);
                }),
            ),
            item(
                "Commands",
                "Stash all changes",
                "",
                self.callback(AppStore::stash),
            ),
            item(
                "Commands",
                "Pop latest stash",
                "",
                self.callback(AppStore::pop_top),
            ),
        ];
        if !real {
            items.extend([
                item(
                    "Commands",
                    "Rebase fix/crlf-diff onto main",
                    "",
                    self.callback(AppStore::start_conflict_rebase),
                ),
                item(
                    "Commands",
                    "Interactive rebase feature/graph-minimap onto develop",
                    "",
                    self.callback(|store| {
                        store.open_interactive_rebase(lane::MINIMAP, lane::DEVELOP);
                    }),
                ),
                item(
                    "Commands",
                    "Create pull request…",
                    "",
                    self.callback(|store| store.open_modal(Modal::PullRequest)),
                ),
            ]);
        }
        items.extend([
            item(
                "Commands",
                "Clone repository…",
                "Ctrl Shift O",
                self.callback(|store| store.open_modal(Modal::Clone)),
            ),
            item("Commands", "Undo", "Ctrl Z", self.callback(AppStore::undo)),
            item(
                "Commands",
                "Redo",
                "Ctrl Shift Z",
                self.callback(AppStore::redo),
            ),
            item(
                "Commands",
                "Keyboard shortcuts",
                "Ctrl /",
                self.callback(AppStore::open_shortcuts),
            ),
            item(
                "Commands",
                "What's new",
                "",
                self.callback(AppStore::open_whats_new),
            ),
            item(
                "Commands",
                "Toggle left panel",
                "Ctrl J",
                self.callback(AppStore::toggle_left_panel),
            ),
            item(
                "Commands",
                "Toggle right panel",
                "Ctrl K",
                self.callback(|store| store.set(|s| s.right_open = !s.right_open)),
            ),
            item(
                "Commands",
                "Open in terminal",
                "Ctrl `",
                self.callback(AppStore::open_terminal),
            ),
            item(
                "Commands",
                "New tab",
                "Ctrl T",
                self.callback(AppStore::new_tab),
            ),
            item(
                "Commands",
                "Open Imagination",
                crate::keyboard::imagination::OPEN_KEYS,
                self.callback(AppStore::open_imagination),
            ),
            item(
                "Commands",
                "Analyse with Claude",
                "",
                self.callback(AppStore::analyse),
            ),
            item(
                "Settings",
                "Claude analysis settings",
                "",
                self.callback(AppStore::open_analysis_settings),
            ),
            item(
                "Settings",
                "Theme: Dark",
                "",
                self.callback(|store| store.set(|s| s.theme = ThemeKind::Dark)),
            ),
            item(
                "Settings",
                "Theme: Light",
                "",
                self.callback(|store| store.set(|s| s.theme = ThemeKind::Light)),
            ),
            item(
                "Settings",
                "Theme: High contrast",
                "",
                self.callback(|store| store.set(|s| s.theme = ThemeKind::HighContrast)),
            ),
            item(
                "Settings",
                if s.show_merged {
                    "Hide merged work (fold into merge commits)"
                } else {
                    "Show merged work"
                },
                "",
                self.callback(AppStore::toggle_merged_work),
            ),
        ]);
        if s.active_tab().is_some_and(|t| t.kind == TabKind::Repo) {
            items.push(item(
                "Commands",
                "New worktree…",
                "",
                self.callback(AppStore::open_new_worktree),
            ));
        }
        // A folder without git, its Imagination, or the start screen ("Init new").
        let initable = s.active_tab().is_some_and(|t| match t.kind {
            TabKind::Folder | TabKind::Start => true,
            TabKind::Imagination => !s.imagination_git(t).has_git(),
            TabKind::Repo | TabKind::Loading => false,
        });
        if initable {
            items.push(item(
                "Commands",
                "Initialize git repository",
                "",
                self.callback(AppStore::init_active),
            ));
        }
        // Architecture (F-197, F-198), on a repository or folder tab and the demo's.
        if let Some(key) = s.architecture_key() {
            let view = s.architecture.views.get(&key);
            let shown = view.is_some_and(|v| v.shown);
            let folder = s.active_tab().is_some_and(|t| t.kind == TabKind::Folder);
            let label = match (shown, folder) {
                (false, _) => "Show architecture",
                (true, false) => "Show history",
                (true, true) => "Show folder",
            };
            items.push(item(
                "Commands",
                label,
                "Ctrl Shift A",
                self.callback(AppStore::toggle_architecture),
            ));
            let model = view.is_some_and(|v| v.model.is_some());
            if view.is_some_and(|v| v.shown) {
                items.push(item(
                    "Commands",
                    "Refresh architecture",
                    "",
                    self.callback(AppStore::refresh_architecture),
                ));
            }
            let saveable = view.is_some_and(|v| {
                v.model.is_some()
                    && v.saved_file != crate::architecture::SavedFile::Newer
                    && crate::architecture::saved_state(v) != crate::architecture::SavedState::Same
            });
            if saveable {
                items.push(item(
                    "Commands",
                    "Save architecture to repository",
                    "",
                    self.callback(AppStore::save_architecture),
                ));
            }
            if model {
                items.push(item(
                    "Commands",
                    "Export architecture diagrams…",
                    "",
                    self.callback(AppStore::open_arch_export),
                ));
            }
        }
        // The repositories below a folder tab's folder (F-195).
        if s.active_tab().is_some_and(|t| t.kind == TabKind::Folder) {
            items.push(item(
                "Commands",
                "Scan for repositories",
                "",
                self.callback(AppStore::rescan_folder_repos),
            ));
            items.push(item(
                "Commands",
                "Open all repositories in this folder",
                "",
                self.callback(AppStore::open_all_folder_repos),
            ));
        }
        if real {
            for b in s.repo.iter().flat_map(|r| r.branches.iter()) {
                let name = b.name.clone();
                items.push(item(
                    "Branches",
                    &format!("Checkout {}", b.name),
                    "",
                    self.callback(move |store| {
                        store.checkout_branch(&name, CheckoutPolicy::Refuse);
                    }),
                ));
            }
        } else {
            for (i, l) in s.lanes.iter().enumerate() {
                items.push(item(
                    "Branches",
                    &format!("Checkout {}", l.name),
                    "",
                    self.callback(move |store| store.checkout(i)),
                ));
            }
        }
        for f in &s.wip {
            let file = f.clone();
            items.push(item(
                "Files",
                &f.p,
                "",
                self.callback(move |store| {
                    let selected = crate::state::SelectedFile {
                        p: file.p.clone(),
                        s: file.s,
                        src: crate::state::FileSource::Wip,
                        area: None,
                    };
                    store.set(|s| {
                        s.sel = Selection::Wip;
                        s.sel_file = Some(selected);
                        s.bottom = BottomPane::Diff;
                    });
                    store.spawn(store.load_diff());
                }),
            ));
        }
        for (i, t) in s.tabs.iter().enumerate() {
            if t.kind == TabKind::Start {
                continue;
            }
            let keys = if i < 9 {
                format!("Ctrl {}", i + 1)
            } else {
                String::new()
            };
            items.push(item(
                "Repositories",
                &t.name,
                &keys,
                self.callback(move |store| store.activate_tab(i)),
            ));
        }
        for w in s.active_worktrees().iter().flat_map(|l| &l.list) {
            // The tab in front shows its own; the others open or show their tab. The label has the
            // word, since only labels are searched.
            if w.is_current || w.why_not_open().is_some() {
                continue;
            }
            let path = w.path.clone();
            items.push(item(
                "Worktrees",
                &format!("Open worktree {} · {}", w.name(), w.place()),
                "",
                self.callback(move |store| store.open_worktree(&path)),
            ));
        }
        if !real {
            items.push(item(
                "Profiles",
                "Switch profile: Work",
                "",
                self.callback(|store| store.info("Switched to profile Work")),
            ));
        }
        items
    }

    /// Opens the command palette with an empty query (TS `openPalette`).
    pub fn open_palette(&self) {
        self.set(|s| {
            s.palette = true;
            s.palette_mode = PaletteMode::Commands;
            s.pq.clear();
            s.p_idx = 0;
        });
    }

    /// Opens **Go to branch…** (Ctrl+G): the palette listing branches, remote branches, tags
    /// and merged work ([`branch_items`](Self::branch_items)), with an empty query.
    pub fn open_go_to_branch(&self) {
        self.set(|s| {
            s.palette = true;
            s.palette_mode = PaletteMode::Branches;
            s.pq.clear();
            s.p_idx = 0;
        });
    }

    /// Closes the palette and runs an entry (TS `runPaletteItem`).
    pub fn run_palette_item(&self, it: &PaletteItem) {
        self.set(|s| {
            s.palette = false;
            s.palette_mode = PaletteMode::Commands;
            s.pq.clear();
            s.p_idx = 0;
        });
        it.run.run();
    }

    /// What Go to branch lists: "Branches" (local, the current one first and marked `HEAD`),
    /// "Remote branches", "Tags" and "Merged work" (each fold by name, an unnamed one with its
    /// merge's short SHA, and each name of a merged row while "Show merged work" is on, going
    /// to that chain's newest commit). A branch with a lane of its own goes to that lane
    /// ([`go_to_lane`](Self::go_to_lane)); one without (a pill, or a row of branches without
    /// a lane) goes to the commit it points at ([`go_to_commit`](Self::go_to_commit)); a fold
    /// selects its merge and lists its commits.
    pub fn branch_items(&self) -> Vec<PaletteItem> {
        let s = self.state();
        let item = |section: &str, label: &str, keys: &str, run: Callback| PaletteItem {
            section: section.to_owned(),
            label: label.to_owned(),
            keys: keys.to_owned(),
            run,
        };
        let own_lane = |name: &str| {
            s.lanes.iter().position(|l| {
                l.name == name && !matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow))
            })
        };
        // A branch by name: its own lane, else the commit it points at (its pill).
        let go = |name: &str, at: &str| -> Callback {
            if let Some(li) = own_lane(name) {
                return self.callback(move |store| store.go_to_lane(li));
            }
            let at = at.to_owned();
            self.callback(move |store| store.go_to_commit(&at))
        };
        let mut items = Vec::new();
        if let Some(repo) = &s.repo {
            // The current branch first, so Enter right after Ctrl+G goes back to it.
            let current = repo.branches.iter().filter(|b| b.current);
            for b in current.chain(repo.branches.iter().filter(|b| !b.current)) {
                let keys = if b.current { "HEAD" } else { "" };
                items.push(item("Branches", &b.name, keys, go(&b.name, &b.at)));
            }
            for r in repo.remotes.iter().flat_map(|g| g.branches.iter()) {
                items.push(item("Remote branches", &r.name, "", go(&r.name, &r.at)));
            }
        } else {
            let order = std::iter::once(s.head).chain((0..s.lanes.len()).filter(|&i| i != s.head));
            for i in order {
                let Some(l) = s.lanes.get(i).filter(|l| l.kind.is_none()) else {
                    continue;
                };
                let keys = if i == s.head { "HEAD" } else { "" };
                items.push(item(
                    "Branches",
                    &l.name,
                    keys,
                    self.callback(move |store| store.go_to_lane(i)),
                ));
            }
        }
        // Tags: the repository's, or the demo's from its commits.
        let tags: Vec<(String, String)> = match &s.repo {
            Some(repo) => repo
                .tags
                .iter()
                .map(|t| (t.name.clone(), t.at.clone()))
                .collect(),
            None => s
                .commits
                .iter()
                .flat_map(|c| c.tags.iter().map(|t| (t.clone(), c.id.clone())))
                .collect(),
        };
        for (name, at) in tags {
            items.push(item(
                "Tags",
                &name,
                "",
                self.callback(move |store| store.go_to_commit(&at)),
            ));
        }
        for f in &*s.folds {
            let merge = f.merge.clone();
            // An unnamed fold (`merged into main`) by its merge's short SHA, so several can be
            // told apart.
            let label = if f.named {
                f.name.clone()
            } else {
                format!("{} · {}", f.name, crate::demo::short_sha(&f.merge))
            };
            items.push(item(
                "Merged work",
                &label,
                "",
                self.callback(move |store| {
                    store.go_to_commit(&merge);
                    store.open_fold(&merge);
                }),
            ));
        }
        // Each name of a merged row goes to its own chain's newest commit, not the row's.
        for (i, l) in s.lanes.iter().enumerate() {
            if l.kind != Some(LaneKind::Merged) {
                continue;
            }
            if l.names.is_empty() {
                items.push(item(
                    "Merged work",
                    &l.name,
                    "",
                    self.callback(move |store| store.go_to_lane(i)),
                ));
                continue;
            }
            for (k, n) in l.names.iter().enumerate() {
                let run = match l.tips.get(k) {
                    Some(tip) => {
                        let tip = tip.clone();
                        self.callback(move |store| store.go_to_commit(&tip))
                    }
                    None => self.callback(move |store| store.go_to_lane(i)),
                };
                items.push(item("Merged work", n, "", run));
            }
        }
        items
    }

    /// Makes lane `li` visible: Focus HEAD and Solo turned off when they hide it, and the lane
    /// shown again when it is hidden.
    fn reveal_lane(&self, li: usize) {
        if self.state().visible_lanes().contains(&li) {
            return;
        }
        self.set(|s| {
            s.focus_head = false;
            s.solo = None;
            s.hidden.remove(&li);
        });
    }

    /// Goes to lane `li`: shows it again if Hide, Solo or Focus HEAD hides it, then selects
    /// its newest commit (and scrolls to it). A click on a lane row, and Go to branch.
    pub fn go_to_lane(&self, li: usize) {
        self.reveal_lane(li);
        let s = self.state();
        if let Some(c) = head_of(&s.commits, li) {
            let id = c.id.clone();
            self.select(&id);
        }
    }

    /// Selects commit `id` after making its lane visible (a folded commit: its merge's).
    pub fn go_to_commit(&self, id: &str) {
        let Some(li) = self.state().commit(id).map(|c| c.lane) else {
            return;
        };
        self.reveal_lane(li);
        self.select(id);
    }

    // ------------------------------------------------------------------ keyboard navigation

    /// Moves the selection through time along its lane (TS `stepTime`, keys H/L): right past
    /// the newest commit of HEAD's lane selects the working changes.
    pub fn step_time(&self, right: bool) {
        let s = self.state();
        let Some((cur_lane, cur_col)) = self.cursor() else {
            return;
        };
        let list = lane_commits(&s.commits, cur_lane);
        let next = if right {
            list.iter().find(|c| c.col > cur_col)
        } else {
            list.iter().rev().find(|c| c.col < cur_col)
        };
        if let Some(next) = next {
            self.select(&next.id);
        } else if right && cur_lane == self.head_lane() && s.sel != Selection::Wip {
            self.select_wip();
        }
    }

    /// Moves the selection to the nearest commit on the visible lane below or above (TS
    /// `stepLane`, keys J/K).
    pub fn step_lane(&self, down: bool) {
        let s = self.state();
        let Some((cur_lane, cur_col)) = self.cursor() else {
            return;
        };
        // Only the lanes the graph shows (Hide, Solo and Focus HEAD).
        let vis = s.visible_lanes();
        let li = match vis.iter().position(|l| *l == cur_lane) {
            Some(i) if down => vis.get(i + 1),
            Some(i) => i.checked_sub(1).and_then(|j| vis.get(j)),
            // From a lane the graph does not show: the first shown lane (down) or the last.
            None if down => vis.first(),
            None => vis.last(),
        };
        let Some(li) = li else {
            return;
        };
        let list = lane_commits(&s.commits, *li);
        let Some(first) = list.first() else {
            return;
        };
        let distance = |c: u32| (i64::from(c) - i64::from(cur_col)).abs();
        let best = list.iter().fold(*first, |a, b| {
            if distance(b.col) < distance(a.col) {
                b
            } else {
                a
            }
        });
        self.select(&best.id);
    }

    /// Goes to the newest (`End`, Shift+L) or oldest loaded (`Home`, Shift+H) commit of the
    /// selected branch. On the working changes, newest does nothing and oldest goes to the
    /// oldest commit of HEAD's lane.
    pub fn step_branch_end(&self, newest: bool) {
        let s = self.state();
        if s.sel == Selection::Wip && newest {
            return;
        }
        let Some((lane, _)) = self.cursor() else {
            return;
        };
        let list = lane_commits(&s.commits, lane);
        let target = if newest { list.last() } else { list.first() };
        if let Some(c) = target {
            let id = c.id.clone();
            self.select(&id);
        }
    }

    /// Goes to the newest (Ctrl+End) or oldest loaded (Ctrl+Home) commit the graph shows.
    pub fn step_graph_end(&self, newest: bool) {
        let s = self.state();
        let vis = s.visible_lanes();
        let shown = s.commits.iter().filter(|c| vis.contains(&c.lane));
        let target = if newest {
            shown.max_by_key(|c| c.col)
        } else {
            shown.min_by_key(|c| c.col)
        };
        if let Some(c) = target {
            let id = c.id.clone();
            self.select(&id);
        }
    }

    /// The lane and column of the selection (TS `cursor`): the working changes sit after the
    /// last commit on HEAD's lane.
    fn cursor(&self) -> Option<(usize, u32)> {
        let s = self.state();
        match &s.sel {
            Selection::Wip => Some((self.head_lane(), next_col(&s.commits))),
            Selection::Commit(id) => s.commit(id).map(|c| (c.lane, c.col)),
        }
    }
}
