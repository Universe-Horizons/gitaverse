//! `--dump-a11y <file>`: the screens whose accessibility trees the dump records, and the file
//! it writes (`cargo xtask check-a11y` reads it; docs/documentation/accessibility.md).
//!
//! The dump starts on the start screen (as it is, then while a folder opens) and then drives
//! the store through the demo repository, a merge's folded commits, the same work shown on a
//! row of the branch bar ("Show merged work"), the command palette, Go to branch, every dialog
//! the demo can open,
//! the menu of a worktree, "New worktree" and the question before one is removed,
//! the profile editor (with a fictional profile and SSH key, then with an error on its email,
//! an error on its SSH public key, and signing with a GPG key),
//! a confirmation and the toast that confirming leaves, then the changed-files trees of a
//! commit (one folder closed), of the working copy, and of the commit in the high-contrast
//! theme, the analysis boards and dialogs, the demo's Architecture (its Overview, its
//! Containers diagram with a part selected and the legend open, its Export dialog, its
//! Containers diagram against the baseline of 30 days ago, its Flows tab with the demo's flows
//! and the dialog that asks before lines of code go to Claude), and
//! Imagination's gallery, new-drawing dialog,
//! editor, history, compare, fill, export, navigation tools, pen pressure settings, page
//! overview and layer groups, then a folder without git in its folder tab (its repositories,
//! the first with a services line) and its "Initialize git repository" dialog, and the release
//! notes dialog ("What's new in Gitaverse") over a fixed, fictional release notes, recording
//! GPUI's tree
//! (`Window::debug_a11y_tree_json`) after each step.
//! The steps are the store actions the window's own controls run, so the trees are the ones a
//! screen reader meets.

use std::sync::Arc;

use gitaverse_ui_imagination::ImaginationView;
use gitaverse_ui_imagination::editor::{SelectMode, Tool};
use gitaverse_ui_imagination::model::{BrushKind, Rgb8};
use gitaverse_ui_imagination::stack::StackItem;
use gitaverse_ui_imagination::view::Popover;
use gitaverse_ui_model::analysis::{
    AnalysisSettingChange, AnalysisTarget, Backend, CliLogin, CliStatus, ConsentAsk, ConsentReason,
    Effort, Enabled, ExcludeReason, ExcludedFile, Phase, PlannedFile,
};
use gitaverse_ui_model::architecture::{
    ArchDrift, ArchExportPlan, ArchExportRequest, ArchFlowsPlan, ArchRootSummary, ArchSource,
    ArchSummary, Diagram, ExportChange, ExportChoice, ExportDialog, ExportFile, FlowWindow,
    FlowsStatus, Since,
};
use gitaverse_ui_model::demo::plan_for;
use gitaverse_ui_model::file_tree::{BuildOptions, FileTree, RowKind, TreeSide, TreeUi};
use gitaverse_ui_model::graph::lane_commits;
use gitaverse_ui_model::types::FileChange;
use gitaverse_ui_model::whats_new::{new_since, note_content, note_id, record};
use gitaverse_ui_model::{
    AnalysisStatus, AppStore, Board, BuildInfo, FileArea, FolderHome, FolderRepo, FolderRepoKind,
    FolderRepoRow, FolderRepoSummary, FolderRepos, FolderSummary, GitIdentity, InitForm,
    InitTemplates, LastCommit, Modal, ProfileField, ProfileSaveError, ProfileSshState, ProfileView,
    RemoveStage, RemoveWorktree, ScanStatus, ServicesState, SigningChoice, SshKeyChoice,
    SshKeyDraft, SummaryState, Tab, TabKind, ThemeKind, WorktreeLoss, folder_tab_id,
    parse_release_notes, services_line,
};
use gpui::{Context, Window};

use crate::window::DesktopWindow;

/// The format of the dump file, so the checker can refuse a file it does not understand.
pub(crate) const FORMAT: &str = "gitaverse-a11y-dump/1";

/// One screen of the dump: its name and the store action that leads to it from the screen
/// before.
pub(crate) struct Screen {
    /// The name the checker's rules refer to (`start`, `repository`, `dialog-branch`, ...).
    pub(crate) name: &'static str,
    /// Leads there from the previous screen.
    pub(crate) show: fn(&AppStore),
}

/// The screens, in order. The credential dialog is left out: it only opens for a prompt from
/// git, and closing it answers that prompt.
pub(crate) const SCREENS: [Screen; 57] = [
    Screen {
        name: "start",
        show: |_| {},
    },
    // The start screen while a folder opens (what `open_repository` shows until the core
    // answers; the dump has no core, so the state is set directly).
    Screen {
        name: "opening",
        show: |store| {
            store.update(|s| {
                s.opening = Some("~/code/gitaverse-demo".to_owned());
                true
            });
        },
    },
    Screen {
        name: "repository",
        show: |store| {
            store.update(|s| s.opening.take().is_some());
            store.open_demo();
        },
    },
    // The demo's merge c11 with its folded commits listed in the details panel (its chip's
    // action).
    Screen {
        name: "merged-work",
        show: |store| store.open_fold("c11"),
    },
    // "Show merged work": the fold comes back on a row of the branch bar named after its
    // branch (folded again at the next step).
    Screen {
        name: "merged-lanes",
        show: AppStore::toggle_merged_work,
    },
    Screen {
        name: "palette",
        show: |store| {
            if store.state().show_merged {
                store.toggle_merged_work();
            }
            store.open_palette();
        },
    },
    // Go to branch (Ctrl+G): the palette listing branches, tags and merged work.
    Screen {
        name: "palette-branches",
        show: AppStore::open_go_to_branch,
    },
    Screen {
        name: "dialog-keys",
        show: |store| modal(store, Modal::Keys),
    },
    Screen {
        name: "dialog-branch",
        show: |store| modal(store, Modal::Branch),
    },
    Screen {
        name: "dialog-clone",
        show: |store| modal(store, Modal::Clone),
    },
    Screen {
        name: "dialog-push-upstream",
        show: |store| modal(store, Modal::PushUpstream),
    },
    Screen {
        name: "dialog-force-push",
        show: |store| modal(store, Modal::ForcePush),
    },
    Screen {
        name: "dialog-pr",
        show: |store| modal(store, Modal::PullRequest),
    },
    Screen {
        name: "dialog-reset",
        show: |store| {
            store.close_all_overlays();
            let s = store.state();
            if let Some(head) = lane_commits(&s.commits, s.head).last() {
                store.open_reset(&head.id);
            }
        },
    },
    Screen {
        name: "dialog-checkout",
        show: |store| {
            store.close_all_overlays();
            // Another lane, with the demo's local changes: the checkout dialog asks what to do.
            if let Some(lane) = other_lane(store) {
                store.checkout(lane);
            }
        },
    },
    Screen {
        name: "dialog-ir",
        show: |store| {
            store.close_all_overlays();
            if let Some(lane) = other_lane(store) {
                store.open_interactive_rebase(lane, store.state().head);
            }
        },
    },
    // The worktrees of the demo (F-066): the menu of one, "New worktree" with a new and with an
    // existing branch, and the question before one is removed.
    Screen {
        name: "worktree-menu",
        show: |store| {
            store.close_all_overlays();
            store.open_worktree_menu(DUMP_WORKTREE, 260.0, 200.0);
        },
    },
    Screen {
        name: "dialog-new-worktree",
        show: |store| {
            store.close_all_overlays();
            store.open_new_worktree();
            // Nothing is typed yet, so it says what is missing.
            store.submit_new_worktree();
        },
    },
    Screen {
        name: "dialog-new-worktree-existing",
        show: |store| {
            store.set_worktree_new_branch(false);
            store.step_worktree_branch(true);
        },
    },
    Screen {
        name: "dialog-remove-worktree",
        show: show_dump_remove_worktree,
    },
    // The profile editor (the title bar's profile button) over a fictional profile: the demo
    // has no profiles, so the state is set as the bridge would fill it.
    Screen {
        name: "dialog-profile",
        show: |store| {
            store.close_all_overlays();
            store.update(|s| {
                let view = dump_profile();
                s.profile.ssh = ProfileSshState {
                    draft: SshKeyDraft::from_view(&view),
                    keys: Some(dump_ssh_keys()),
                    ..ProfileSshState::default()
                };
                s.profile.view = Some(view);
                s.profile.error = None;
                s.modal = Some(Modal::Profile);
                true
            });
        },
    },
    // The same dialog after a save the core refused for its email.
    Screen {
        name: "dialog-profile-error",
        show: |store| {
            store.update(|s| {
                s.profile.error = Some(ProfileSaveError {
                    field: Some(ProfileField::GitEmail),
                    message: PROFILE_EMAIL_ERROR.to_owned(),
                });
                true
            });
        },
    },
    // The same dialog after Save found two halves of different SSH keys.
    Screen {
        name: "dialog-profile-ssh-error",
        show: |store| {
            store.update(|s| {
                s.profile.error = Some(ProfileSaveError::at(
                    ProfileField::SshPublicKey,
                    PROFILE_SSH_ERROR,
                ));
                true
            });
        },
    },
    // The same dialog signing with a GPG key: the GPG key id field shows.
    Screen {
        name: "dialog-profile-gpg",
        show: |store| {
            store.update(|s| {
                s.profile.error = None;
                s.profile.ssh.draft.signing = SigningChoice::GpgKey;
                true
            });
        },
    },
    Screen {
        name: "confirm",
        show: |store| {
            store.close_all_overlays();
            store.update(|s| s.profile.error.take().is_some());
            if let Some(file) = store.state().wip.first() {
                store.discard(&file.p);
            }
        },
    },
    // Confirming the discard leaves its toast (`Discarded changes to ...`).
    Screen {
        name: "toast",
        show: AppStore::run_confirm,
    },
    // A demo commit with UI files: its changed-files tree with one folder closed and the
    // composition bar above it.
    Screen {
        name: "changed-files-commit",
        show: show_commit_files,
    },
    Screen {
        name: "changed-files-wip",
        show: |store| {
            store.close_all_overlays();
            store.select_wip();
        },
    },
    // The commit again in the high-contrast theme (its chart colours).
    Screen {
        name: "changed-files-commit-hc",
        show: |store| {
            store.update(|s| {
                s.theme = ThemeKind::HighContrast;
                true
            });
            show_commit_files(store);
        },
    },
    // "Analyse with Claude" on the demo's working copy (offline): the three boards, then the
    // consent dialog, the settings dialog and a run in progress, set up as the real flow
    // shows them.
    Screen {
        name: "analysis-impact",
        show: |store| {
            store.update(|s| {
                s.theme = ThemeKind::Dark;
                true
            });
            store.close_all_overlays();
            store.select_wip();
            store.analyse();
            store.set_board(Board::Impact);
            store.reveal_claim("D1");
        },
    },
    Screen {
        name: "analysis-ledger",
        show: |store| store.set_board(Board::Ledger),
    },
    Screen {
        name: "analysis-tour",
        show: |store| store.set_board(Board::Tour),
    },
    Screen {
        name: "analysis-consent",
        show: |store| {
            let plan = Arc::new(plan_for(
                &wip_files(store),
                AnalysisTarget::Wip(FileArea::Unstaged),
            ));
            store.update(|s| {
                s.analysis.status = AnalysisStatus::Consent(plan);
                s.modal = Some(Modal::AnalysisConsent);
                true
            });
        },
    },
    Screen {
        name: "analysis-settings",
        show: |store| {
            store.close_all_overlays();
            // The dialog as "Claude analysis settings" opens it, with a fixed CLI status: the
            // dump never runs the user's `claude`.
            store.show_analysis_settings();
            store.update(|s| {
                s.analysis.cli_status = CliStatus::Found {
                    version: Some("2.1.316 (Claude Code)".into()),
                    login: CliLogin::LoggedIn,
                    auth_method: Some("claude.ai".into()),
                };
                true
            });
        },
    },
    Screen {
        name: "analysis-settings-key",
        // The open dialog of the previous screen, switched to the API key backend (no reload,
        // so the switch is not overwritten by the settings read).
        show: |store| store.set_analysis_setting(AnalysisSettingChange::Backend(Backend::ApiKey)),
    },
    Screen {
        name: "analysis-running",
        show: |store| {
            store.close_all_overlays();
            let plan = Arc::new(plan_for(
                &wip_files(store),
                AnalysisTarget::Wip(FileArea::Unstaged),
            ));
            store.update(|s| {
                s.analysis.status = AnalysisStatus::Running {
                    plan,
                    phase: Some(Phase::Waiting),
                };
                s.analysis.board = Board::Impact;
                true
            });
        },
    },
    // Architecture (Rust addition, F-197, F-198): the demo repository's, shown from its
    // toolbar's action (the demo's model needs no core), on its Overview; then the Containers
    // diagram with the API selected (its details and evidence rows) and the legend open; then
    // the Export dialog in its Ready state over a fictional plan (the demo writes no files, so
    // the state is set directly).
    Screen {
        name: "architecture",
        show: show_dump_architecture,
    },
    Screen {
        name: "architecture-containers",
        show: show_dump_containers,
    },
    Screen {
        name: "dialog-arch-export",
        show: show_dump_arch_export,
    },
    // Change over time (Rust addition, F-199): the Containers diagram against the demo's
    // baseline of 30 days ago, with nothing selected and the legend open: the worker and the
    // queue are new, the cache changed and Mailgun removed, and the Since button, the legend's
    // status entries and the "Fairly new" labels say so.
    Screen {
        name: "architecture-changes",
        show: show_dump_changes,
    },
    // Flows with Claude (Rust addition, F-200): the demo's Flows tab with its two flows (the
    // demo "finds" them at once, nothing is sent), the first drawn as a sequence with its steps
    // as a numbered list; then the dialog that asks before numbered lines of code go to Claude,
    // in its review state, set directly as the `analysis-consent` screen's is.
    Screen {
        name: "architecture-flows",
        show: show_dump_flows,
    },
    Screen {
        name: "architecture-flows-consent",
        show: show_dump_flows_consent,
    },
    // A commit's changed drawing in the diff pane, as pictures (Rust addition): the demo's
    // newest version of "Lanes and stars" against the one before.
    Screen {
        name: "diff-drawing",
        show: show_drawing_diff,
    },
    // Imagination (Rust addition): the demo's sketchbook tab (its drawings and their history
    // are seeded in memory), then "Lanes and stars" in the editor, its History panel, a
    // compare of its newest commit, a paint-bucket fill and the export popover (steps of the
    // window, `window_step`).
    Screen {
        name: "imagination-gallery",
        show: |store| {
            store.close_all_overlays();
            store.open_demo();
            store.open_imagination();
        },
    },
    // The new-drawing dialog over the gallery (opening the drawing next closes it).
    Screen {
        name: "imagination-new",
        show: |_| {},
    },
    Screen {
        name: "imagination-editor",
        show: |_| {},
    },
    Screen {
        name: "imagination-history",
        show: |_| {},
    },
    Screen {
        name: "imagination-compare",
        show: |_| {},
    },
    Screen {
        name: "imagination-fill",
        show: |_| {},
    },
    Screen {
        name: "imagination-export",
        show: |_| {},
    },
    Screen {
        name: "imagination-navigation",
        show: |_| {},
    },
    Screen {
        name: "imagination-pen",
        show: |_| {},
    },
    // A second page added and the page overview open: it lists both, the page bar says
    // "Page 2 of 2".
    Screen {
        name: "imagination-pages",
        show: |_| {},
    },
    // Back on the first page, its two layers grouped.
    Screen {
        name: "imagination-groups",
        show: |_| {},
    },
    // A folder without git in its folder tab (Rust addition, F-028): the folder home. The dump
    // has no core, so the tab and its home are set as opening the folder would set them.
    Screen {
        name: "folder-home",
        show: show_dump_folder,
    },
    // Its "Initialize git repository" dialog, with the template catalogue loaded.
    Screen {
        name: "dialog-init",
        show: |store| {
            store.update(|s| {
                let mut form = InitForm::for_folder(DUMP_FOLDER);
                form.templates = Some(InitTemplates {
                    gitignore: ["Node", "Python", "Rust", "macOS"]
                        .map(str::to_owned)
                        .to_vec(),
                    licences: ["Apache-2.0", "MIT", "Unlicense"]
                        .map(str::to_owned)
                        .to_vec(),
                });
                s.init = form;
                s.profile.view = Some(dump_profile());
                s.modal = Some(Modal::Init);
                true
            });
        },
    },
    // "What's new in Gitaverse" over fixed, fictional release notes: a new note under "New",
    // an updated one under "Improved" and a fix with its "See all shortcuts" under "Fixed".
    Screen {
        name: "dialog-whats-new",
        show: show_dump_whats_new,
    },
];

/// The demo's worktree of the menu and the question.
const DUMP_WORKTREE: &str = "/home/ana/code/gitaverse-demo-oauth";

/// The question before [`DUMP_WORKTREE`] is removed, with changes and local settings that are
/// lost: the demo has no folders to remove, so the state is set as the bridge would fill it.
fn show_dump_remove_worktree(store: &AppStore) {
    store.close_all_overlays();
    store.update(|s| {
        let rows = s.worktree_rows().unwrap_or_default();
        let Some(worktree) = rows.at(DUMP_WORKTREE).cloned() else {
            return false;
        };
        let mut question = RemoveWorktree::of("demo", worktree);
        question.loss = WorktreeLoss {
            branch: question.worktree.branch.clone(),
            unstaged: vec!["src/auth/oauth.ts".to_owned()],
            settings: vec![".env".to_owned()],
            build: vec!["dist/".to_owned()],
            branch_commits: 1,
            ..WorktreeLoss::default()
        };
        question.stage = RemoveStage::Asking;
        s.remove_worktree = Some(question);
        s.modal = Some(Modal::RemoveWorktree);
        true
    });
}

/// The demo's Architecture on its Overview (the analysis run of the screen before is gone).
fn show_dump_architecture(store: &AppStore) {
    store.close_all_overlays();
    store.update(|s| {
        s.analysis.status = AnalysisStatus::Idle;
        s.analysis.board = Board::Diff;
        true
    });
    store.show_architecture();
    // Architecture opens with its outline closed (the owner's decision D3 of 2026-12-17): the
    // dump opens it, so that the outline's tree and rows are checked.
    let outline_open = store
        .state()
        .active_architecture()
        .is_some_and(|v| v.outline_open);
    if !outline_open {
        store.toggle_arch_outline();
    }
    store.set_arch_diagram(Diagram::Overview);
}

/// The name of the part the Containers screen selects (the demo's API).
const DUMP_PART: &str = "api";

/// The Containers diagram with [`DUMP_PART`] selected and the legend open.
fn show_dump_containers(store: &AppStore) {
    store.set_arch_diagram(Diagram::Containers);
    let s = store.state();
    let view = s.active_architecture();
    let part = view
        .and_then(|v| v.model.as_ref())
        .and_then(|m| m.containers.iter().find(|c| &*c.name == DUMP_PART))
        .map(|c| c.id.clone());
    let legend_open = view.is_some_and(|v| v.legend_open);
    drop(s);
    store.select_arch_element(part);
    if !legend_open {
        store.toggle_arch_legend();
    }
}

/// The Export dialog's plan on the dump (fictional): `docs/architecture.md` as a new file, a
/// link line added to the README, and the start of the generated text.
fn dump_export_plan() -> ArchExportPlan {
    ArchExportPlan {
        files: vec![
            ExportFile {
                path: "docs/architecture.md".to_owned(),
                exists: false,
                change: ExportChange::NewFile,
                lines: 214,
                region_lines: 214,
            },
            ExportFile {
                path: "README.md".to_owned(),
                exists: true,
                change: ExportChange::LinkAdded,
                lines: 341,
                region_lines: 1,
            },
        ],
        preview: Arc::from(
            "## Architecture\n\n```mermaid\nflowchart LR\n  web[\"web\"] --> api[\"api\"]\n  \
             api --> db[(\"db\")]\n```\n",
        ),
        recommended: ExportChoice::Docs,
        readme_lines: Some(340),
    }
}

/// The Export dialog of the demo's Architecture, Ready with [`dump_export_plan`].
fn show_dump_arch_export(store: &AppStore) {
    store.close_all_overlays();
    store.update(|s| {
        let Some(key) = s.architecture_key() else {
            return false;
        };
        let Some(v) = s.architecture.views.get_mut(&key) else {
            return false;
        };
        v.export = Some((
            ArchExportRequest::default(),
            ExportDialog::Ready(Arc::new(dump_export_plan())),
        ));
        s.modal = Some(Modal::ArchExport);
        true
    });
}

/// The Containers diagram of the demo's Architecture against its baseline of 30 days ago, with
/// nothing selected and the legend open (the dialog of the screen before is closed).
fn show_dump_changes(store: &AppStore) {
    store.close_all_overlays();
    store.set_arch_diagram(Diagram::Containers);
    store.select_arch_element(None);
    store.set_arch_since(Since::DaysAgo(30));
    let legend_open = store
        .state()
        .active_architecture()
        .is_some_and(|v| v.legend_open);
    if !legend_open {
        store.toggle_arch_legend();
    }
}

/// The demo's Flows tab with its flows: the Containers screen's baseline is dropped, and the
/// button "Find flows with Claude" shows the demo's two hand-written flows at once.
fn show_dump_flows(store: &AppStore) {
    store.close_all_overlays();
    store.set_arch_since(Since::Nothing);
    store.select_arch_element(None);
    store.set_arch_diagram(Diagram::Flows);
    store.find_flows();
}

/// What the flows consent dialog lists on the dump (fictional): two source files with the lines
/// of their windows (the worker's six lines go whole), and the `.env.example` file, which is
/// never sent.
fn dump_flows_plan() -> ArchFlowsPlan {
    let window = |id: &str, path: &str, start: u32, lines: u32| FlowWindow {
        id: id.into(),
        path: path.into(),
        start,
        lines,
        whole_file: path == "services/worker/src/index.ts",
    };
    let file = |path: &str, bytes: u64, est_tokens: u64| PlannedFile {
        path: path.into(),
        bytes,
        est_tokens,
        layer: "Other".into(),
    };
    ArchFlowsPlan {
        plan_id: "d3m0f".into(),
        included: vec![
            file("services/api/src/routes/orders.ts", 900, 260),
            file("services/worker/src/index.ts", 300, 90),
        ],
        excluded: vec![ExcludedFile {
            path: ".env.example".into(),
            reason: ExcludeReason::SecretPath,
            rule: Some("secret-path".into()),
            line: None,
            overridable: false,
        }],
        windows: vec![
            window("W1", "services/api/src/routes/orders.ts", 5, 4),
            window("W2", "services/api/src/routes/orders.ts", 10, 8),
            window("W3", "services/worker/src/index.ts", 1, 6),
        ],
        bytes: 6_400,
        est_input_tokens: 1_900,
        est_output_tokens: (2_000, 12_000),
        est_cost_usd: Some((0.052, 0.27)),
        model: gitaverse_ui_model::analysis::DEFAULT_MODEL.into(),
        effort: Effort::Medium,
        max_tokens: 12_000,
        backend: Backend::ApiKey,
        budget_usd: None,
        consent: ConsentAsk {
            reasons: vec![ConsentReason::First],
            new_paths: 0,
        },
        enabled: Enabled::On,
    }
}

/// The exact prompt the flows dialog shows on the dump (fictional, six lines, one wider than
/// the dialog).
const DUMP_FLOWS_PROMPT: &str = "You find the key runtime flows of a repository.
<gitaverse-data id=\"gv-d3m0f\">
# windows
{\"window\":\"W1\",\"path\":\"services/api/src/routes/orders.ts\",\"start\":5,\"lines\":4,\"container\":\"ctr:services/api#api\"}
5 ordersRouter.post('/', async (req, res) => {
</gitaverse-data>";

/// The dialog "Send these lines to Claude?" over the demo's Flows tab, in its review state: the
/// view waits in [`FlowsStatus::Review`] with [`dump_flows_plan`] and shows its exact prompt
/// ([`DUMP_FLOWS_PROMPT`]), as the dialog opens; nothing is sent.
fn show_dump_flows_consent(store: &AppStore) {
    store.close_all_overlays();
    store.update(|s| {
        let Some(key) = s.architecture_key() else {
            return false;
        };
        let Some(v) = s.architecture.views.get_mut(&key) else {
            return false;
        };
        v.flows.status = FlowsStatus::Review(Arc::new(dump_flows_plan()));
        v.flows.preview = Some(Arc::from(DUMP_FLOWS_PROMPT));
        s.modal = Some(Modal::FlowsConsent);
        true
    });
}

/// The dump's release notes (fictional).
const DUMP_NOTES: &str = "# What's new in Gitaverse

## November 2026

### New: Open any folder, even without git
<!-- id: folders-without-git; icon: folder_open -->
A folder that is not a git repository opens in its own tab.

### Improved: Pages turn with the arrow keys
<!-- id: page-keys; rev: 2 -->
In Imagination, the arrow keys turn the pages.

### Fixed: The shortcuts sheet is readable
<!-- id: shortcuts-sheet-columns; show: shortcuts -->
Long descriptions wrap instead of running into the next column.
";

/// Opens "What's new" with the notes of [`DUMP_NOTES`] that a record of an older build has not
/// seen: the first and the fix are new, the second was seen at revision 1 (updated).
fn show_dump_whats_new(store: &AppStore) {
    store.close_modal();
    let notes = Arc::new(parse_release_notes(DUMP_NOTES));
    let build = BuildInfo::new("0.0.0", Some("0123456789ab"), DUMP_NOTES);
    let mut seen = record(&notes, &build, &[], 0);
    "0.0.0+111111111111".clone_into(&mut seen.build);
    seen.entries.remove(&note_id("folders-without-git"));
    seen.entries
        .insert(note_id("page-keys"), note_content("page-keys", 1));
    seen.entries.remove(&note_id("shortcuts-sheet-columns"));
    let view = Arc::new(new_since(&notes, &seen));
    store.set_release_notes(notes, build);
    store.update(|s| {
        s.whats_new.view = Some(view);
        s.whats_new.empty_notes = false;
        s.modal = Some(Modal::WhatsNew);
        true
    });
}

/// The dump's folder without git (fictional).
const DUMP_FOLDER: &str = "/home/alex/art/sketches";

/// One day, in milliseconds.
const DUMP_DAY_MS: i64 = 86_400_000;

/// The services line of the dump's first repository (fictional): two services, two data stores
/// and two external systems from its saved model, and a manifest that now declares one service
/// more and one fewer than the saved model holds.
fn dump_services() -> ServicesState {
    let summary = ArchRootSummary {
        root: format!("{DUMP_FOLDER}/shop/api"),
        source: ArchSource::Saved,
        services: vec!["api".to_owned(), "web".to_owned()],
        data_stores: vec!["PostgreSQL".to_owned(), "Redis".to_owned()],
        externals: vec!["Stripe".to_owned(), "SendGrid".to_owned()],
        caches_only: false,
        counts: ArchSummary {
            services: 2,
            data_stores: 2,
            external_systems: 2,
            ..ArchSummary::default()
        },
        drift: Some(ArchDrift {
            added: 1,
            removed: 1,
        }),
    };
    services_line(&summary).map_or(ServicesState::Nothing, ServicesState::Ready)
}

/// The repositories the dump's folder home lists after a finished scan (F-195): a repository
/// whose summary is read (branch `main`, 3 changed files, a last commit two days before `now`:
/// `relative_date` rounds to whole days, so its name ends in "2 days ago" whenever the dump
/// runs), a linked worktree and a bare repository. None is selected.
fn dump_folder_repos(now: i64) -> FolderRepos {
    let repo = |rel: &str, kind: FolderRepoKind| FolderRepo {
        path: format!("{DUMP_FOLDER}/{rel}"),
        rel: rel.to_owned(),
        kind,
        via_symlink: false,
        depth: 2,
    };
    let ready = FolderRepoRow {
        repo: repo("shop/api", FolderRepoKind::Repository),
        summary: SummaryState::Ready(FolderRepoSummary {
            path: format!("{DUMP_FOLDER}/shop/api"),
            branch: Some("main".to_owned()),
            changed: 3,
            dirty: true,
            last_commit: Some(LastCommit {
                oid: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned(),
                summary: "fix login".to_owned(),
                author: "Alex Example".to_owned(),
                time_ms: now - 2 * DUMP_DAY_MS,
            }),
            ..FolderRepoSummary::default()
        }),
        services: dump_services(),
    };
    let worktree = FolderRepoRow {
        repo: repo(
            "shop/api-hotfix",
            FolderRepoKind::LinkedWorktree {
                main: Some("shop/api".to_owned()),
            },
        ),
        summary: SummaryState::Ready(FolderRepoSummary {
            path: format!("{DUMP_FOLDER}/shop/api-hotfix"),
            branch: Some("hotfix/1.2".to_owned()),
            ..FolderRepoSummary::default()
        }),
        services: ServicesState::Nothing,
    };
    let bare = FolderRepoRow::new(repo("shop/site.git", FolderRepoKind::Bare));
    FolderRepos {
        status: ScanStatus::Done,
        rows: vec![ready, worktree, bare],
        ..FolderRepos::default()
    }
}

/// Shows [`DUMP_FOLDER`] in a folder tab with its home: three drawings, twelve files, and three
/// repositories below it.
fn show_dump_folder(store: &AppStore) {
    store.close_all_overlays();
    let now = store.now_ms();
    store.update(|s| {
        s.tabs.push(Tab {
            id: folder_tab_id(DUMP_FOLDER),
            name: "sketches".to_owned(),
            kind: TabKind::Folder,
            path: Some(DUMP_FOLDER.to_owned()),
            repo_id: None,
        });
        s.active = s.tabs.len() - 1;
        s.no_git.insert(DUMP_FOLDER.to_owned());
        s.folder_homes.insert(
            DUMP_FOLDER.to_owned(),
            FolderHome {
                summary: Some(FolderSummary {
                    files: 12,
                    folders: 2,
                    drawings: 3,
                    last_edited_ms: Some(now),
                    ..FolderSummary::default()
                }),
                error: None,
            },
        );
        s.folder_repos
            .insert(DUMP_FOLDER.to_owned(), dump_folder_repos(now));
        true
    });
}

/// The error the dump's profile editor shows under its email.
const PROFILE_EMAIL_ERROR: &str = "Enter an email address like name@example.com.";

/// The error the dump's profile editor shows under its SSH public key.
const PROFILE_SSH_ERROR: &str = "This public key does not belong to the private key above.";

/// The keys the dump's profile editor lists (fictional paths and comments).
fn dump_ssh_keys() -> Vec<SshKeyChoice> {
    vec![
        SshKeyChoice {
            name: "id_ed25519".to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            comment: "alex@example.com".to_owned(),
            public_key: "/home/alex/.ssh/id_ed25519.pub".to_owned(),
            private_key: Some("/home/alex/.ssh/id_ed25519".to_owned()),
        },
        SshKeyChoice {
            name: "work".to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            comment: "work laptop".to_owned(),
            public_key: "/home/alex/.ssh/work.pub".to_owned(),
            private_key: None,
        },
    ]
}

/// The dump's fictional profile (never a real identity).
fn dump_profile() -> ProfileView {
    let identity = GitIdentity {
        name: Some("Alex Example".to_owned()),
        email: Some("alex@example.com".to_owned()),
        signing_key: None,
    };
    ProfileView {
        id: "default".to_owned(),
        display_name: "Alex Example".to_owned(),
        initials: "AE".to_owned(),
        color: "#56B4E9".to_owned(),
        identity: identity.clone(),
        gitconfig_sync: true,
        global: identity,
        ssh_private_key: Some("/home/alex/.ssh/id_ed25519".to_owned()),
        ssh_public_key: Some("/home/alex/.ssh/id_ed25519.pub".to_owned()),
        signing: SigningChoice::SshKey,
    }
}

/// Selects the demo's newest commit with "Lanes and stars" as its changed file, and its two
/// versions (the diff pane draws them).
fn show_drawing_diff(store: &AppStore) {
    store.close_all_overlays();
    // Back to the history from the Architecture screens.
    store.hide_architecture();
    store.update(|s| {
        s.analysis.status = AnalysisStatus::Idle;
        s.analysis.board = Board::Diff;
        true
    });
    let newest = store.state().commits.last().map(|c| c.id.clone());
    if let Some(id) = newest {
        store.select(&id);
    }
    store.select_file(
        &FileChange {
            p: gitaverse_ui_imagination::demo::LANES_PATH.to_owned(),
            s: gitaverse_ui_model::types::FileStatus::Modified,
        },
        gitaverse_ui_model::FileSource::Commit,
        None,
    );
    let (before, after) = gitaverse_ui_imagination::demo::lanes_diff_versions();
    store.update(|s| {
        s.diff = Some(gitaverse_ui_model::DiffState {
            key: "demo-drawing".to_owned(),
            loading: false,
            full: false,
            data: None,
            error: None,
            versions: Some(Arc::new(gitaverse_ui_model::FileVersions {
                before: Some(Arc::from(before)),
                after: Some(Arc::from(after)),
            })),
        });
        true
    });
}

/// A step of the dump that acts on the window's views rather than on the store.
pub(crate) type WindowStep = fn(&mut DesktopWindow, &mut Window, &mut Context<'_, DesktopWindow>);

/// The window step of the screen `name`, run after its store action.
pub(crate) fn window_step(name: &str) -> Option<WindowStep> {
    match name {
        "imagination-new" => {
            Some(|w, _, cx| w.with_imagination(cx, |v, cx| v.open_new_dialog(None, cx)))
        }
        "imagination-editor" => Some(|w, window, cx| {
            w.open_drawing_at(gitaverse_ui_imagination::demo::LANES_PATH, window, cx);
        }),
        "imagination-history" => {
            Some(|w, _, cx| w.with_imagination(cx, ImaginationView::toggle_history))
        }
        "imagination-compare" => {
            Some(|w, _, cx| w.with_imagination(cx, |v, cx| v.select_version(0, cx)))
        }
        "imagination-fill" => Some(|w, _, cx| {
            w.with_imagination(cx, |v, cx| {
                // Back to the drawing, then the paint bucket on the sky between two lanes,
                // sampling every layer.
                v.toggle_history(cx);
                v.fill_with((480.0, 120.0), Rgb8::new(0x1f, 0x3b, 0x5c), true, cx);
            });
        }),
        "imagination-export" => {
            Some(|w, _, cx| w.with_imagination(cx, ImaginationView::toggle_export))
        }
        "imagination-navigation" => Some(|w, _, cx| {
            w.with_imagination(cx, |v, cx| {
                // The export popover closes; the zoom tool shows its section and the puck.
                v.toggle_export(cx);
                v.choose_tool(Tool::Zoom, cx);
            });
        }),
        "imagination-pen" => Some(|w, _, cx| {
            w.with_imagination(cx, |v, cx| {
                // Back to the ink pen, then the pen pressure popover.
                v.choose_tool(Tool::Brush(BrushKind::Ink), cx);
                v.toggle_popover(Popover::Pen, cx);
            });
        }),
        "imagination-pages" => Some(|w, _, cx| {
            w.with_imagination(cx, |v, cx| {
                v.toggle_popover(Popover::Pen, cx);
                v.add_page(cx);
                v.toggle_page_overview(cx);
            });
        }),
        "imagination-groups" => Some(|w, _, cx| {
            w.with_imagination(cx, |v, cx| {
                v.toggle_page_overview(cx);
                v.set_page(0, cx);
                v.select_layer(StackItem::Layer(0), SelectMode::Replace, cx);
                v.select_layer(StackItem::Layer(1), SelectMode::Toggle, cx);
                v.group_selection(cx).ok();
            });
        }),
        _ => None,
    }
}

/// The demo working copy's files.
fn wip_files(store: &AppStore) -> Vec<FileChange> {
    store
        .state()
        .wip
        .iter()
        .map(|f| FileChange {
            p: f.p.clone(),
            s: f.s,
        })
        .collect()
}

/// Selects the first demo commit with files in the UI layer and in more than one folder, and
/// closes one of its folders.
fn show_commit_files(store: &AppStore) {
    store.close_all_overlays();
    let s = store.state();
    let pick = s.commits.iter().find_map(|c| {
        let stats = s.commit_stats(&c.id)?;
        let ui = stats.iter().any(|f| s.layer_map.layer_of(&f.path) == "UI");
        let tree = FileTree::build(
            stats,
            TreeSide::Commit,
            BuildOptions::default(),
            &s.layer_map,
        );
        let rows = tree.flatten(&TreeUi::default()).rows;
        let folders: Vec<_> = rows
            .iter()
            .filter(|r| r.kind == RowKind::Folder)
            .map(|r| r.key.clone())
            .collect();
        (ui && folders.len() > 1).then(|| (c.id.clone(), folders))
    });
    let Some((id, folders)) = pick else {
        return;
    };
    store.select(&id);
    if let Some(last) = folders.last() {
        store.set_tree_nodes(TreeSide::Commit, std::slice::from_ref(last), false);
    }
}

/// Closes whatever is open and opens `which`.
fn modal(store: &AppStore, which: Modal) {
    store.close_all_overlays();
    store.open_modal(which);
}

/// The first lane that is not the head's.
fn other_lane(store: &AppStore) -> Option<usize> {
    let s = store.state();
    (0..s.lanes.len()).find(|&lane| lane != s.head)
}

/// The dump file: `{"format": ..., "screens": [{"name": ..., "tree": <GPUI's tree>}, ...]}`.
/// The trees are GPUI's JSON as it is; screen names are plain identifiers.
pub(crate) fn document(trees: &[(&str, String)]) -> String {
    let mut out = format!("{{\n\"format\": \"{FORMAT}\",\n\"screens\": [\n");
    for (i, (name, tree)) in trees.iter().enumerate() {
        if i > 0 {
            out.push_str(",\n");
        }
        out.push_str("{\"name\": \"");
        out.push_str(name);
        out.push_str("\", \"tree\": ");
        out.push_str(tree);
        out.push('}');
    }
    out.push_str("\n]\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use gitaverse_ui_model::{AppStore, Modal, StoreDeps, initial_state};

    use super::*;

    fn demo_store() -> Arc<AppStore> {
        AppStore::with_state(
            initial_state(false),
            StoreDeps {
                clock: Arc::new(gitaverse_testing::FakeClock::default()),
                bridge: None,
                spawn: Arc::new(|_| {}),
            },
        )
    }

    #[test]
    fn the_document_wraps_each_tree_under_its_screen_name() {
        let doc = document(&[
            ("start", "{\"a\": 1}".to_owned()),
            ("toast", "{}".to_owned()),
        ]);
        assert_eq!(
            doc,
            "{\n\"format\": \"gitaverse-a11y-dump/1\",\n\"screens\": [\n\
             {\"name\": \"start\", \"tree\": {\"a\": 1}},\n\
             {\"name\": \"toast\", \"tree\": {}}\n]\n}\n"
        );
    }

    #[test]
    fn the_dump_folder_lists_three_repositories_whose_first_has_a_services_line() {
        let rows = dump_folder_repos(1_700_000_000_000);
        let kinds: Vec<_> = rows.rows.iter().map(|r| r.repo.kind.clone()).collect();
        assert_eq!(kinds.len(), 3);
        assert!(matches!(kinds[1], FolderRepoKind::LinkedWorktree { .. }));
        assert_eq!(kinds[2], FolderRepoKind::Bare);
        // Any `now` within half a day of the one the commit was dated from still says 2 days.
        for skew in [0, 3_600_000, 43_000_000] {
            let name =
                gitaverse_ui_model::row_aria(&rows.rows[0], false, false, 1_700_000_000_000 + skew);
            assert_eq!(
                name,
                "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago, \
                 2 services, data stores PostgreSQL and Redis, external systems Stripe and \
                 SendGrid, from the saved model, 1 new and 1 gone since it was saved"
            );
        }
    }

    #[test]
    fn screen_names_are_unique_identifiers() {
        let mut seen = HashSet::new();
        for screen in &SCREENS {
            assert!(seen.insert(screen.name), "{}", screen.name);
            assert!(
                screen
                    .name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-'),
                "{}",
                screen.name
            );
        }
    }

    /// Every step reaches the state its name promises, from the one before (the demo).
    #[test]
    fn the_steps_open_the_palette_every_dialog_a_confirmation_and_a_toast() {
        let store = demo_store();
        let expected: [(&str, Option<Modal>); 15] = [
            ("dialog-keys", Some(Modal::Keys)),
            ("dialog-branch", Some(Modal::Branch)),
            ("dialog-clone", Some(Modal::Clone)),
            ("dialog-push-upstream", Some(Modal::PushUpstream)),
            ("dialog-force-push", Some(Modal::ForcePush)),
            ("dialog-pr", Some(Modal::PullRequest)),
            ("dialog-reset", Some(Modal::Reset)),
            ("dialog-checkout", Some(Modal::Checkout)),
            ("dialog-ir", Some(Modal::InteractiveRebase)),
            ("dialog-remove-worktree", Some(Modal::RemoveWorktree)),
            ("dialog-profile", Some(Modal::Profile)),
            ("dialog-profile-ssh-error", Some(Modal::Profile)),
            ("dialog-profile-gpg", Some(Modal::Profile)),
            ("dialog-init", Some(Modal::Init)),
            ("dialog-whats-new", Some(Modal::WhatsNew)),
        ];
        for screen in &SCREENS {
            (screen.show)(&store);
            let s = store.state();
            match screen.name {
                "start" | "repository" => {
                    assert!(s.modal.is_none() && !s.palette && s.opening.is_none());
                }
                "merged-work" => {
                    assert!(s.sel.is_commit("c11") && s.right_open);
                    assert!(s.fold_at("c11").is_some());
                }
                "opening" => assert!(s.opening.is_some()),
                "worktree-menu" => {
                    assert_eq!(s.worktree_menu.as_ref().unwrap().path, DUMP_WORKTREE);
                }
                "dialog-new-worktree" => {
                    assert_eq!(s.modal, Some(Modal::NewWorktree));
                    assert!(!s.new_worktree.as_ref().unwrap().errors.is_empty());
                }
                "dialog-new-worktree-existing" => {
                    let form = s.new_worktree.as_ref().unwrap();
                    assert!(!form.new_branch && !form.branch.is_empty());
                }
                "dialog-profile-error" => {
                    assert_eq!(s.modal, Some(Modal::Profile));
                    let e = s.profile.error.as_ref().unwrap();
                    assert_eq!(e.field, Some(ProfileField::GitEmail));
                    let view = s.profile.view.as_ref().unwrap();
                    assert_eq!(view.display_name, "Alex Example");
                }
                "changed-files-commit" | "changed-files-commit-hc" => {
                    assert!(matches!(s.sel, gitaverse_ui_model::Selection::Commit(_)));
                    assert_eq!(
                        s.tree_ui.commit.overrides.values().filter(|o| !**o).count(),
                        1
                    );
                    assert_eq!(
                        s.theme == ThemeKind::HighContrast,
                        screen.name.ends_with("-hc")
                    );
                }
                "changed-files-wip" => assert_eq!(s.sel, gitaverse_ui_model::Selection::Wip),
                "analysis-impact" | "analysis-ledger" | "analysis-tour" => {
                    assert!(matches!(s.analysis.status, AnalysisStatus::Ready(_)));
                    let want = match screen.name {
                        "analysis-impact" => Board::Impact,
                        "analysis-ledger" => Board::Ledger,
                        _ => Board::Tour,
                    };
                    assert_eq!(s.analysis.board, want);
                    if want == Board::Impact {
                        assert_eq!(s.analysis.candidate.as_deref(), Some("D1"));
                    }
                }
                "analysis-consent" => {
                    assert_eq!(s.modal, Some(Modal::AnalysisConsent));
                    assert!(matches!(s.analysis.status, AnalysisStatus::Consent(_)));
                }
                "analysis-settings" => {
                    assert_eq!(s.modal, Some(Modal::AnalysisSettings));
                    assert!(s.analysis.cli_status.ready(), "the demo's CLI status");
                }
                "analysis-settings-key" => {
                    assert_eq!(s.modal, Some(Modal::AnalysisSettings));
                    let backend = s.analysis.settings.as_ref().map(|x| x.backend);
                    assert_eq!(backend, Some(Backend::ApiKey));
                }
                name if name.starts_with("imagination-") => {
                    let tab = s.active_tab().unwrap();
                    assert_eq!(tab.kind, TabKind::Imagination);
                    assert_eq!(tab.name, "gitaverse-demo · Imagination");
                    assert!(s.modal.is_none() && !s.palette);
                    assert_eq!(
                        window_step(screen.name).is_some(),
                        screen.name != "imagination-gallery"
                    );
                }
                "architecture" => {
                    assert!(s.modal.is_none() && !s.palette);
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown && v.model.is_some());
                    assert!(v.outline_open, "the rules on the outline's tree hold");
                    assert_eq!(v.diagram, Diagram::Overview);
                    assert!(matches!(s.analysis.status, AnalysisStatus::Idle));
                }
                "architecture-containers" => {
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown && v.legend_open && v.outline_open);
                    // The button at the end of the api's Details, with the demo's baseline.
                    assert_eq!(
                        gitaverse_ui_model::architecture::details_back_label(v),
                        "Back to the changes"
                    );
                    assert_eq!(v.diagram, Diagram::Containers);
                    let model = v.model.as_deref().unwrap();
                    let selected = v.selection.as_ref().unwrap();
                    assert_eq!(
                        gitaverse_ui_model::architecture::part_name(model, selected).text(),
                        "api, service"
                    );
                    // The names the accessibility rules expect on this screen.
                    let layout = v.layout.as_deref().unwrap();
                    let legend = gitaverse_ui_model::architecture::legend(model, layout, true);
                    assert!(
                        legend
                            .groups
                            .iter()
                            .flat_map(|g| &g.entries)
                            .any(|e| e.name == "Service or API, 1 part, highlight"),
                        "{legend:?}"
                    );
                    assert!(layout.nodes.iter().any(|n| n.name == "api, service"));
                    assert!(
                        layout
                            .nodes
                            .iter()
                            .any(|n| n.name.ends_with(", approximate")),
                        "an approximate part is drawn"
                    );
                }
                "dialog-arch-export" => {
                    assert_eq!(s.modal, Some(Modal::ArchExport));
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown);
                    assert!(matches!(v.export, Some((_, ExportDialog::Ready(_)))));
                }
                "architecture-changes" => {
                    assert!(s.modal.is_none() && !s.palette);
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown && v.legend_open && v.outline_open);
                    assert_eq!(v.diagram, Diagram::Containers);
                    assert!(v.selection.is_none());
                    assert_eq!(v.since, Since::DaysAgo(30));
                    // The names the accessibility rules expect on this screen.
                    assert_eq!(
                        gitaverse_ui_model::architecture::since_label(v),
                        "Since: 30 days ago \u{b7} 4 changes"
                    );
                    let model = v.model.as_deref().unwrap();
                    let layout = v.layout.as_deref().unwrap();
                    assert!(
                        layout
                            .nodes
                            .iter()
                            .any(|n| { n.name.contains(", new since 30 days ago, added ") })
                    );
                    assert!(
                        layout
                            .nodes
                            .iter()
                            .any(|n| n.name.contains(", removed since 30 days ago"))
                    );
                    assert!(
                        layout
                            .nodes
                            .iter()
                            .any(|n| n.name.contains(", changed since 30 days ago"))
                    );
                    let legend = gitaverse_ui_model::architecture::legend(model, layout, true);
                    let entries: Vec<_> = legend.groups.iter().flat_map(|g| &g.entries).collect();
                    assert!(
                        entries
                            .iter()
                            .any(|e| e.name == "New, 2 parts, show only these")
                    );
                    assert!(entries.iter().any(|e| e.name == "\u{2264} 90 d"));
                    assert!(legend.groups.iter().any(|g| g.title == "Fairly new"));
                }
                "architecture-flows" => {
                    assert!(s.modal.is_none() && !s.palette);
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown && v.outline_open);
                    assert_eq!(v.diagram, Diagram::Flows);
                    assert!(matches!(v.flows.status, FlowsStatus::Ready(_)));
                    assert_eq!(v.since, Since::Nothing);
                    // The names the accessibility rules expect on this screen: the steps as a
                    // numbered list under the flow's title, and the participants in words.
                    let layout = v.flows.layout.as_deref().unwrap();
                    assert_eq!(layout.title, "Checkout");
                    // The flow picker shows, as the demo holds more than one flow.
                    let model = v.model.as_deref().unwrap();
                    assert!(gitaverse_ui_model::architecture::tab_flows(model).len() >= 2);
                    // The second message, as the numbered list names it ("2. web to api: ...").
                    let second = layout
                        .rows
                        .iter()
                        .filter(|r| r.is_message())
                        .nth(1)
                        .unwrap();
                    let (from, to) = second.ends().unwrap();
                    assert_eq!(
                        format!(
                            "2. {} to {}: {}",
                            layout.participants[from].title,
                            layout.participants[to].title,
                            second.text
                        ),
                        "2. web to api: POST /checkout"
                    );
                    let names: Vec<_> = layout.participants.iter().map(|p| &*p.name).collect();
                    assert!(names.contains(&"api, service"), "{names:?}");
                    assert!(
                        names
                            .iter()
                            .any(|n| n.starts_with("Stripe, external system")),
                        "{names:?}"
                    );
                }
                "architecture-flows-consent" => {
                    assert_eq!(s.modal, Some(Modal::FlowsConsent));
                    let v = s.active_architecture().unwrap();
                    assert!(v.shown && v.outline_open);
                    assert_eq!(v.diagram, Diagram::Flows);
                    let FlowsStatus::Review(plan) = &v.flows.status else {
                        panic!("the dialog is in its review state");
                    };
                    assert_eq!(plan.included.len(), 2);
                    // The dialog's title, and the sending button, as the rules name them.
                    let request = gitaverse_ui_model::consent::consent_request(&s).unwrap();
                    assert_eq!(request.title, "Send these lines to Claude?");
                    assert_eq!(request.files.len(), 2);
                    assert!(
                        request.files[0]
                            .label()
                            .starts_with("services/api/src/routes/orders.ts \u{b7} lines 5-"),
                        "{}",
                        request.files[0].label()
                    );
                    assert!(request.can_send());
                    // A short file that goes whole says so, and the dialog opens with the
                    // exact prompt; the facts never say that whole files are never sent.
                    assert_eq!(
                        request.files[1].label(),
                        "services/worker/src/index.ts \u{b7} lines 1-6, the whole file \u{b7} about 90 tokens"
                    );
                    assert_eq!(request.preview.as_deref(), Some(DUMP_FLOWS_PROMPT));
                    assert!(
                        request
                            .facts
                            .iter()
                            .all(|(_, v)| !v.contains("never whole files")),
                        "{:?}",
                        request.facts
                    );
                }
                "diff-drawing" => {
                    assert!(!s.architecture_shown());
                    let f = s.sel_file.as_ref().unwrap();
                    assert_eq!(f.p, gitaverse_ui_imagination::demo::LANES_PATH);
                    assert!(s.diff.as_ref().is_some_and(|d| d.versions.is_some()));
                    assert_eq!(s.analysis.board, Board::Diff);
                }
                "analysis-running" => {
                    assert!(s.modal.is_none());
                    assert!(matches!(s.analysis.status, AnalysisStatus::Running { .. }));
                }
                "merged-lanes" => {
                    assert!(s.show_merged);
                    let merged = s
                        .lanes
                        .iter()
                        .find(|l| l.kind == Some(gitaverse_ui_model::LaneKind::Merged));
                    assert_eq!(merged.map(|l| l.name.as_str()), Some("feature/word-diff"));
                }
                "palette" => {
                    assert!(s.palette && !s.show_merged);
                    assert_eq!(s.palette_mode, gitaverse_ui_model::PaletteMode::Commands);
                }
                "palette-branches" => {
                    assert!(s.palette);
                    assert_eq!(s.palette_mode, gitaverse_ui_model::PaletteMode::Branches);
                }
                "folder-home" => {
                    assert!(s.modal.is_none() && !s.palette);
                    assert_eq!(s.active_folder(), Some(DUMP_FOLDER));
                    assert!(s.folder_homes.contains_key(DUMP_FOLDER));
                    let r = s.folder_repos.get(DUMP_FOLDER).unwrap();
                    assert_eq!(r.status, ScanStatus::Done);
                    assert_eq!(r.rows.len(), 3);
                    // The first row has its services line, with the indicator of drift.
                    let ServicesState::Ready(line) = &r.rows[0].services else {
                        panic!("the first row has a services line");
                    };
                    assert_eq!(line.groups.len(), 3);
                    assert_eq!(line.drift.as_deref(), Some("1 new, 1 gone since saved"));
                    assert!(r.selected.is_empty());
                }
                "confirm" => {
                    assert!(s.modal.is_none() && !s.palette);
                    assert!(s.profile.error.is_none());
                    assert!(s.confirm.is_some());
                }
                "toast" => {
                    assert!(s.confirm.is_none());
                    assert!(
                        s.toasts
                            .iter()
                            .any(|t| t.msg.starts_with("Discarded changes to ")),
                        "{:?}",
                        s.toasts
                    );
                }
                name => {
                    let want = expected.iter().find(|(n, _)| *n == name).unwrap().1;
                    assert_eq!(s.modal, want, "{name}");
                    assert!(!s.palette && s.confirm.is_none(), "{name}");
                }
            }
        }
    }
}
