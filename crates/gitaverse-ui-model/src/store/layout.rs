//! Dialogs, menus, panels, the command palette and keyboard navigation (TS store sections
//! "layout and misc", "command palette" and "keyboard navigation").

use super::AppStore;
use crate::bridge::CheckoutPolicy;
use crate::demo::lane;
use crate::graph::{LaneVisibility, lane_commits, next_col, visible_lanes};
use crate::state::{BottomPane, Callback, Confirm, Modal, PullMode, Selection, TabKind, ThemeKind};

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

impl AppStore {
    /// Opens a confirmation dialog (TS `confirm`).
    pub fn confirm(&self, c: Confirm) {
        self.set(|s| s.confirm = Some(c));
    }

    /// Runs the open confirmation and closes it (TS `runConfirm`).
    pub fn run_confirm(&self) {
        let mut taken = None;
        self.update(|s| {
            taken = s.confirm.take();
            taken.is_some()
        });
        if let Some(c) = taken {
            c.run.run();
        }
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
        self.set(|s| {
            if s.modal == Some(Modal::Profile) {
                s.profile.error = None;
            }
            if s.modal == Some(Modal::Init) {
                s.init.error = None;
            }
            // The init dialog stays while its repository is being created.
            if !(s.modal == Some(Modal::Init) && s.init.running) {
                s.modal = None;
            }
            s.confirm = None;
        });
    }

    /// Closes the context, pull and drop menus (TS `closeMenus`).
    pub fn close_menus(&self) {
        self.update(|s| {
            if s.ctx.is_none() && !s.pull_menu && s.drop.is_none() {
                return false;
            }
            s.ctx = None;
            s.pull_menu = false;
            s.drop = None;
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
            || s.drop.is_some()
            || s.pull_menu;
        if !open {
            return false;
        }
        if s.modal == Some(Modal::Credential) {
            self.spawn(self.respond_credential(crate::bridge::CredentialAnswer::Decline));
        }
        if s.modal == Some(Modal::AnalysisConsent) {
            self.cancel_consent();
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
            // The init dialog stays while its repository is being created.
            if !(s.modal == Some(Modal::Init) && s.init.running) {
                s.modal = None;
            }
            s.confirm = None;
            s.ctx = None;
            s.drop = None;
            s.pull_menu = false;
        });
        true
    }

    /// Opens the keyboard shortcut sheet (TS `openShortcuts`).
    pub fn open_shortcuts(&self) {
        self.open_modal(Modal::Keys);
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
            s.smart = false;
        });
    }

    /// Shows only lane `li`, or every lane again (TS `toggleSolo`).
    pub fn toggle_solo(&self, li: usize) {
        self.set(|s| {
            s.solo = if s.solo == Some(li) { None } else { Some(li) };
            s.smart = false;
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
                self.callback(|store| store.set(|s| s.left_open = !s.left_open)),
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
        if !real {
            items.extend([
                item(
                    "Worktrees",
                    "../gitaverse-demo-oauth · feature/oauth-login",
                    "",
                    self.callback(|store| store.info("Opened worktree in a new tab")),
                ),
                item(
                    "Profiles",
                    "Switch profile: Work",
                    "",
                    self.callback(|store| store.info("Switched to profile Work")),
                ),
            ]);
        }
        items
    }

    /// Opens the command palette with an empty query (TS `openPalette`).
    pub fn open_palette(&self) {
        self.set(|s| {
            s.palette = true;
            s.pq.clear();
            s.p_idx = 0;
        });
    }

    /// Closes the palette and runs an entry (TS `runPaletteItem`).
    pub fn run_palette_item(&self, it: &PaletteItem) {
        self.set(|s| {
            s.palette = false;
            s.pq.clear();
            s.p_idx = 0;
        });
        it.run.run();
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
        let vis = visible_lanes(
            s.lanes.len(),
            LaneVisibility {
                hidden: &s.hidden,
                solo: s.solo,
                smart: false,
                head: s.head,
            },
        );
        let index = vis
            .iter()
            .position(|l| *l == cur_lane)
            .map_or(-1, |i| i64::try_from(i).unwrap_or(i64::MAX));
        let target = index + if down { 1 } else { -1 };
        let Some(li) = usize::try_from(target).ok().and_then(|t| vis.get(t)) else {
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
