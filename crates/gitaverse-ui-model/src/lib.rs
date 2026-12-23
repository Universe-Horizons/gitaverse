//! Gitaverse UI: the toolkit-agnostic view model of the desktop app.
//!
//! Port of `apps/desktop/src/{model,state,data}` and the contract `apps/desktop/shared/bridge.ts`
//! (rust-port-plan.md §2, wave 6; ADR-0004 decision 6). Everything the window shows and every
//! user action lives here, testable without a window; the GPUI view crates
//! (`gitaverse-ui-theme`, `-graph`, `-panels`, `-diff`, `-overlays`) render it and
//! `gitaverse-desktop` wires it to the core. No GPUI dependency, no I/O (a pure crate,
//! rust-coding-standards.md §3 and §15).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/model/types.ts` | [`types`] |
//! | `shared/bridge.ts` | [`bridge`]: the records and the [`GitBridge`] trait |
//! | `src/state/types.ts` | [`state`] |
//! | `src/state/store.ts` | [`store`]: [`AppStore`] and its actions, [`initial_state`], [`snapshot_of`], [`PaletteItem`], [`ViewHooks`] |
//! | `src/state/keyboard.ts` | [`keyboard`]: [`handle_key`] over a toolkit-neutral [`KeyInput`] |
//! | `src/state/clock.ts` | the kernel [`TimerSource`](gitaverse_kernel::TimerSource) in [`StoreDeps`] |
//! | `src/state/bridge.ts` (`detectBridge`) | [`StoreDeps::bridge`] |
//! | `src/state/context.tsx` | `gitaverse_ui_theme::StoreHandle` (the GPUI side) |
//! | `src/model/graph.ts` | [`graph`] |
//! | `src/model/diff.ts` | [`diff`] |
//! | `src/model/merge.ts` | [`merge`] |
//! | `src/model/rebase.ts` | [`rebase`] |
//! | `src/model/fuzzy.ts` | [`fuzzy`] |
//! | `src/data/demo.ts` | [`demo`] |
//! | `src/test/fakeBridge.ts` | `test_support::FakeBridge` (feature `test-support`) |
//! | `src/test/manualClock.ts` | `gitaverse_testing::FakeClock` |
//! | (new) merged work folded into its merge commit | [`fold`] |
//! | (new) the vertical history: its rows, the place of each lane, its lines, days and pixels | [`history`], [`AppStore::history`] |
//! | (new) the copy-on-write list of the state's commits and lanes | [`Shared`] |
//! | (new) the changed-files tree and the composition bar (change map, board A) | [`file_tree`], [`composition`] |
//! | (new) "Analyse with Claude": boards B, C and D, consent and settings (ADR-0007) | [`analysis`], the store's analysis actions |
//! | (new) the active profile and its git identity (F-141): the title bar's profile button and the profile editor | [`profile`], [`ProfileState`], [`AppStore::open_profile_editor`] |
//! | (new) folders without git: the folder tab, its home and "Initialize git repository" (F-028) | [`init`], [`AppStore::open_init`] |
//! | (new) the repositories below a folder tab's folder: the scan, each one's branch, changes and last commit, opening one or many (F-195) | [`folder_repos`], [`AppStore::scan_folder_repos`], [`AppStore::open_folder_repos`] |
//! | (new) Architecture, a second view of a repository or folder tab: the model, the diagrams, the evidence, the saved model and the export (F-197, F-198; ADR-0009) | [`architecture`], [`ArchView`], [`AppState::architecture`] |
//! | (new) Flows with Claude on the Architecture view's Flows tab: the run, the sequence diagrams, and one consent dialog for two purposes (F-200; ADR-0009) | [`architecture::FlowsState`], [`architecture::flow_layout`], [`consent`], [`AppStore::find_flows`] |
//! | (new) the worktrees of a repository: the list, what removing one loses, making one, the folder it suggests (F-066) | [`worktrees`], [`AppState::worktrees`], [`AppStore::open_new_worktree`], [`AppStore::ask_remove_worktree`] |
//! | (new) Imagination, a sketchbook per repository: its tab, its keyboard map and its file access | [`imagination`], [`keyboard::imagination`], [`AppStore::open_imagination`] |
//! | (new) reopening where you left off (F-020): the saved tabs, views, layout and window | [`session`], [`AppStore::start`], [`AppStore::flush_session`] |
//! | (new) the three panels around the graph: hiding, showing and resizing them | [`panels`], [`AppStore::toggle_panel`], [`AppStore::set_panel_size`] |
//! | (new) "What's new in Gitaverse" after an update (F-148): the release notes built in, in plain language, read and compared with what was seen, with "Show me" | [`whats_new`], [`AppStore::set_release_notes`], [`AppStore::open_whats_new`], [`AppStore::whats_new_show_me`] |

pub mod analysis;
pub mod architecture;
pub mod bridge;
pub mod composition;
pub mod consent;
pub mod demo;
pub mod diff;
pub mod file_tree;
pub mod fold;
pub mod folder_repos;
pub mod fuzzy;
pub mod graph;
pub mod history;
pub mod imagination;
pub mod init;
pub mod keyboard;
pub mod merge;
pub mod panels;
pub mod profile;
pub mod rebase;
pub mod session;
pub mod shared;
pub mod state;
pub mod store;
pub mod types;
pub mod whats_new;
pub mod worktrees;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use crate::architecture::{
    ArchCachedFlows, ArchDiscovery, ArchEdge, ArchExportPlan, ArchExportRequest, ArchFlows,
    ArchFlowsPlan, ArchLayout, ArchLegend, ArchMenu, ArchNode, ArchPhase, ArchStatus, ArchView,
    ArchitectureState, Diagram, ExcerptState, ExportDialog, FlowLayout, FlowsState, FlowsStatus,
    LayoutOptions, LegendKey, SavedState,
};
pub use crate::bridge::{
    BridgeError, BridgeEvent, BridgeListener, BridgeResult, ChangedAreas, CheckoutPolicy,
    CommitDetail, CredentialAnswer, CredentialKind, CredentialPrompt, DiffTarget, FileDiff,
    FilePickFilter, FilePickRequest, FileVersions, GitBridge, HeadState, HunkSelection,
    JournalEntry, LayerSpec, LocalBranch, OpOutcome, OperationKind, PathCommit, PathSet,
    PullStrategy, RecentRepository, Remember, RemoteBranches, RepoGenerations, RepoOp,
    RepoOperation, RepoSnapshot, ResetMode, SetUpstream, StatusSnapshot,
};
pub use crate::consent::{ConsentPurpose, ConsentRequest, consent_request};
pub use crate::fold::Fold;
pub use crate::folder_repos::{
    FolderRepo, FolderRepoKind, FolderRepoRow, FolderRepoSummaries, FolderRepoSummary, FolderRepos,
    FolderScan, HeaderText, LastCommit, LineGroup, ListMove, RepoHead, RowChip, RowText, ScanCut,
    ScanStatus, ServicesLine, ServicesState, SummaryState, header_text, kind_chips, list_name,
    moved_cursor, open_button, row_aria, row_text, scan_depth, scan_directories, selectable,
    selected_paths, services_line, sort_rows, status_bar_suffix, visible_rows,
};
pub use crate::imagination::ImaginationGitState;
pub use crate::init::{
    FolderHome, FolderSummary, InitDone, InitError, InitField, InitForm, InitRequest,
    InitTemplates, folder_tab_id,
};
pub use crate::keyboard::{KeyInput, KeyOutcome, handle_key, palette_results};
pub use crate::profile::{
    GitIdentity, ProfileEdit, ProfileField, ProfileSaveError, ProfileSshState, ProfileView,
    RepoIdentityOverride, SigningChoice, SshFieldNote, SshKeyChoice, SshKeyDraft, SshKeyFileCheck,
    SshKeyFileKind, SshKeyFiles, SshKeyRole, check_profile_edit,
};
pub use crate::session::{
    ImaginationTabState, RepoTabState, SESSION_SAVE_DELAY_MS, SESSION_TABS_MAX, SessionLayout,
    SessionOptions, SessionState, SessionTab, SessionTabKind, WindowGeometry, WindowMode,
};
pub use crate::shared::{Extras, Shared};
pub use crate::state::{
    Alternative, AnalysisState, AnalysisStatus, AppState, Board, BottomPane, BranchMenu, Callback,
    CloneForm, Confirm, ConflictChoice, ContextMenu, DiffMode, DiffState, DropMenu, FileArea,
    FileSource, HistoryEntry, HookState, IMAGINATION_TITLE_SUFFIX, MergeChoices, Modal, Operation,
    PaletteMode, PrForm, ProfileState, PullMode, RebaseAction, RebaseState, RepoMeta, Reveal,
    RightPanelMode, SelectedFile, Selection, SizeBy, Snapshot, Tab, TabKind, ThemeKind, Toast,
    ToastAction, ToastKind, ToastOptions, TodoItem, TreeUiState, WhatsNewState, WipScope, WipStats,
    folder_name, imagination_tab_id,
};
pub use crate::store::{
    ARCH_REFRESH_MS, ARCH_ZOOM_MAX, ARCH_ZOOM_MIN, ARCH_ZOOM_STEP, AppStore, CheckoutMode,
    LIVE_POLL_DEGRADED_MS, LIVE_POLL_MS, PaletteItem, RealRepo, SequencerStep, Spawner,
    StoreChanged, StoreDeps, ViewHooks, WIP_LOOKUP_MS, analysis_target, initial_state,
    restore_snapshot, snapshot_of, wip_probe,
};
pub use crate::types::{
    Author, Authors, BranchRef, Check, Churn, Commit, CommitExtra, ConflictId, DiffLine,
    FileChange, FileStat, FileStatus, Hunk, Lane, LaneKind, LineKind, MergeBlock, PrComment,
    PullRequest, Reviewer, Segment, StageState, Stash, WipFile,
};
pub use crate::whats_new::{
    BuildInfo, EntryId, InlineStyle, LATEST_PER_GROUP, NoteKind, NotePlatform, NotesProblem,
    NotesUpdate, ReleaseNote, ReleaseNotes, SeenNotes, ShowMe, ShownEntry, ShownGroup,
    WHATS_NEW_TITLE, WhatsNewMode, WhatsNewView, inline_runs, lint_release_notes, note_content,
    note_id, parse_release_notes,
};
pub use crate::worktrees::{
    BranchChoice, LostFile, Missing, NewWorktree, RemoveStage, RemoveWorktree, SetAside,
    StartChoice, Worktree, WorktreeAction, WorktreeEntry, WorktreeField, WorktreeLoss,
    WorktreeMenu, WorktreeSource, Worktrees,
};
/// The layers of the composition bar (`gitaverse-change-map`), re-exported so the view crates
/// name it without depending on the change map.
pub use gitaverse_change_map::LayerMap;
