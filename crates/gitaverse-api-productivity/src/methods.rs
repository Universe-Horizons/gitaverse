//! The method markers of the productivity group (rust-coding-standards.md §14.2): one type per
//! TS method name, carrying its parameters and result. A client calls
//! `client.call::<methods::BlameFile>(params, &opts)`.

use gitaverse_api::{EmptyParams, NoParams, api_method};

use crate::schemas::{
    AuthorsListParams, AuthorsListResult, BlameFileParams, BlameResultDto, BulkResultDto,
    FilesChangedSinceParams, FilesChangedSinceResult, FilesReadParams, FilesVersionParams,
    FilesVersionResult, FilesWriteParams, FolderRepoSummariesDto, FolderScanDto,
    FoldersReposParams, FoldersScanParams, InboxItemsParams, InboxResultDto,
    KeybindingResolutionDto, KeybindingsExportResult, KeybindingsImportParams,
    KeybindingsSetUserParams, NotificationsNotifyParams, NotificationsNotifyResult, ProfileDto,
    ProfilesCreateParams, ProfilesGetParams, ProfilesListResult, ProfilesRemoveParams,
    ProfilesSwitchParams, ProfilesUpdateParams, SearchQueryParams, SearchQueryResult,
    SearchRebuildParams, SearchRebuildResult, SettingEntryDto, SettingsDefinitionsResult,
    SettingsGetAllParams, SettingsGetAllResult, SettingsGetParams, SettingsResetParams,
    SettingsSetParams, SyncResultDto, TerminalCloseParams, TerminalListParams, TerminalListResult,
    TerminalOpenParams, TerminalOpenResult, TerminalReplayParams, TerminalReplayResult,
    TerminalResizeParams, TerminalWriteParams, ThemeDto, ThemesActiveParams, ThemesGetParams,
    ThemesListResult, WipReportDto, WipReposParams, WorkingFileDto, WorkspaceDto, WorkspaceRepoDto,
    WorkspacesAddRepoParams, WorkspacesBulkParams, WorkspacesCreateParams, WorkspacesGetParams,
    WorkspacesImportCodeWorkspaceParams, WorkspacesIncludeParams, WorkspacesListParams,
    WorkspacesListResult, WorkspacesMissingResult, WorkspacesRefreshParams,
    WorkspacesRelocateParams, WorkspacesRemoveParams, WorkspacesRemoveRepoParams,
    WorkspacesReorderParams, WorkspacesSetAliasParams, WorkspacesSetFavouriteParams,
    WorkspacesSyncFolderParams, WorkspacesUpdateParams, WrittenFileDto,
};

api_method! {
    // --- blame (F-034) -----------------------------------------------------------------------
    /// `blame.file`: per-line attribution of a file at a revision, cut at `maxLines`.
    pub BlameFile = "blame.file" (BlameFileParams) -> BlameResultDto;

    // --- search (F-134, F-013) ---------------------------------------------------------------
    /// `search.query`: fuzzy search of the command palette.
    pub SearchQuery = "search.query" (SearchQueryParams) -> SearchQueryResult;
    /// `search.rebuild`: refreshes the global (and a repository's) providers.
    pub SearchRebuild = "search.rebuild" (SearchRebuildParams) -> SearchRebuildResult;
    /// `authors.list`: the authors of a repository with every spelling merged.
    pub AuthorsList = "authors.list" (AuthorsListParams) -> AuthorsListResult;

    // --- settings (F-135 to F-140, F-146 policy) ---------------------------------------------
    /// `settings.get`: a setting's effective value and origin.
    pub SettingsGet = "settings.get" (SettingsGetParams) -> SettingEntryDto;
    /// `settings.getAll`: every catalogue key with its effective value.
    pub SettingsGetAll = "settings.getAll" (SettingsGetAllParams) -> SettingsGetAllResult;
    /// `settings.set`: stores a value in the app scope or a repository's overrides.
    pub SettingsSet = "settings.set" (SettingsSetParams) -> EmptyParams;
    /// `settings.reset`: removes the override of the scope.
    pub SettingsReset = "settings.reset" (SettingsResetParams) -> EmptyParams;
    /// `settings.definitions`: defaults and scopes of the catalogue.
    pub SettingsDefinitions = "settings.definitions" (NoParams) -> SettingsDefinitionsResult;
    /// `keybindings.resolve`: defaults plus user entries.
    pub KeybindingsResolve = "keybindings.resolve" (NoParams) -> KeybindingResolutionDto;
    /// `keybindings.setUser`: replaces the user entries.
    pub KeybindingsSetUser = "keybindings.setUser" (KeybindingsSetUserParams) -> KeybindingResolutionDto;
    /// `keybindings.import`: imports a `keybindings.json` (JSONC) text.
    pub KeybindingsImport = "keybindings.import" (KeybindingsImportParams) -> KeybindingResolutionDto;
    /// `keybindings.export`: the user entries as JSONC.
    pub KeybindingsExport = "keybindings.export" (NoParams) -> KeybindingsExportResult;
    /// `themes.list`: every selectable theme.
    pub ThemesList = "themes.list" (NoParams) -> ThemesListResult;
    /// `themes.get`: one theme resolved.
    pub ThemesGet = "themes.get" (ThemesGetParams) -> ThemeDto;
    /// `themes.active`: the theme to show for the OS colour scheme.
    pub ThemesActive = "themes.active" (ThemesActiveParams) -> ThemeDto;

    // --- profiles (F-141) --------------------------------------------------------------------
    /// `profiles.list`: every profile and the active one.
    pub ProfilesList = "profiles.list" (NoParams) -> ProfilesListResult;
    /// `profiles.get`: one profile.
    pub ProfilesGet = "profiles.get" (ProfilesGetParams) -> ProfileDto;
    /// `profiles.create`: a new profile.
    pub ProfilesCreate = "profiles.create" (ProfilesCreateParams) -> ProfileDto;
    /// `profiles.update`: changes a profile.
    pub ProfilesUpdate = "profiles.update" (ProfilesUpdateParams) -> ProfileDto;
    /// `profiles.switch`: activates a profile.
    pub ProfilesSwitch = "profiles.switch" (ProfilesSwitchParams) -> ProfileDto;
    /// `profiles.remove`: removes a profile that is not active.
    pub ProfilesRemove = "profiles.remove" (ProfilesRemoveParams) -> EmptyParams;

    // --- workspaces (F-029, F-030, F-126, F-127) ---------------------------------------------
    /// `workspaces.list`.
    pub WorkspacesList = "workspaces.list" (WorkspacesListParams) -> WorkspacesListResult;
    /// `workspaces.get`.
    pub WorkspacesGet = "workspaces.get" (WorkspacesGetParams) -> WorkspaceDto;
    /// `workspaces.create`.
    pub WorkspacesCreate = "workspaces.create" (WorkspacesCreateParams) -> WorkspaceDto;
    /// `workspaces.update`.
    pub WorkspacesUpdate = "workspaces.update" (WorkspacesUpdateParams) -> WorkspaceDto;
    /// `workspaces.remove`.
    pub WorkspacesRemove = "workspaces.remove" (WorkspacesRemoveParams) -> EmptyParams;
    /// `workspaces.reorder`.
    pub WorkspacesReorder = "workspaces.reorder" (WorkspacesReorderParams) -> EmptyParams;
    /// `workspaces.addRepo`.
    pub WorkspacesAddRepo = "workspaces.addRepo" (WorkspacesAddRepoParams) -> WorkspaceRepoDto;
    /// `workspaces.removeRepo`.
    pub WorkspacesRemoveRepo = "workspaces.removeRepo" (WorkspacesRemoveRepoParams) -> EmptyParams;
    /// `workspaces.include`: takes an excluded member of a synced workspace back.
    pub WorkspacesInclude = "workspaces.include" (WorkspacesIncludeParams) -> SyncResultDto;
    /// `workspaces.setFavourite`.
    pub WorkspacesSetFavourite = "workspaces.setFavourite" (WorkspacesSetFavouriteParams) -> WorkspaceRepoDto;
    /// `workspaces.setAlias`.
    pub WorkspacesSetAlias = "workspaces.setAlias" (WorkspacesSetAliasParams) -> WorkspaceRepoDto;
    /// `workspaces.importCodeWorkspace`.
    pub WorkspacesImportCodeWorkspace = "workspaces.importCodeWorkspace" (WorkspacesImportCodeWorkspaceParams) -> SyncResultDto;
    /// `workspaces.syncFolder`.
    pub WorkspacesSyncFolder = "workspaces.syncFolder" (WorkspacesSyncFolderParams) -> SyncResultDto;
    /// `workspaces.refresh`: re-reads the source of a synced workspace.
    pub WorkspacesRefresh = "workspaces.refresh" (WorkspacesRefreshParams) -> SyncResultDto;
    /// `workspaces.relocate`: points a repository at its new folder.
    pub WorkspacesRelocate = "workspaces.relocate" (WorkspacesRelocateParams) -> WorkspaceRepoDto;
    /// `workspaces.missing`: repositories whose folder is gone.
    pub WorkspacesMissing = "workspaces.missing" (NoParams) -> WorkspacesMissingResult;
    /// `workspaces.bulk`: fetch, pull or open every repository of a workspace.
    pub WorkspacesBulk = "workspaces.bulk" (WorkspacesBulkParams) -> BulkResultDto;
    /// `inbox.items`: pull requests, issues and WIP of a workspace.
    pub InboxItems = "inbox.items" (InboxItemsParams) -> InboxResultDto;
    /// `wip.repos`: the WIP view of a workspace.
    pub WipRepos = "wip.repos" (WipReposParams) -> WipReportDto;

    // --- working files (F-144) ---------------------------------------------------------------
    /// `files.read`: a worktree file for editing.
    pub FilesRead = "files.read" (FilesReadParams) -> WorkingFileDto;
    /// `files.write`: saves a file as one undoable command (`file.write`).
    pub FilesWrite = "files.write" (FilesWriteParams) -> WrittenFileDto;
    /// `files.version`: the current version of a file.
    pub FilesVersion = "files.version" (FilesVersionParams) -> FilesVersionResult;
    /// `files.changedSince`: how a file differs from a version seen earlier.
    pub FilesChangedSince = "files.changedSince" (FilesChangedSinceParams) -> FilesChangedSinceResult;

    // --- terminal (F-145) --------------------------------------------------------------------
    /// `terminal.open`: starts a shell in a worktree.
    pub TerminalOpen = "terminal.open" (TerminalOpenParams) -> TerminalOpenResult;
    /// `terminal.write`: keyboard input (text or bytes).
    pub TerminalWrite = "terminal.write" (TerminalWriteParams) -> EmptyParams;
    /// `terminal.resize`.
    pub TerminalResize = "terminal.resize" (TerminalResizeParams) -> EmptyParams;
    /// `terminal.close`.
    pub TerminalClose = "terminal.close" (TerminalCloseParams) -> EmptyParams;
    /// `terminal.list`.
    pub TerminalList = "terminal.list" (TerminalListParams) -> TerminalListResult;
    /// `terminal.replay`: output so far as bytes and the offset to continue at.
    pub TerminalReplay = "terminal.replay" (TerminalReplayParams) -> TerminalReplayResult;

    // --- notifications (F-146) ---------------------------------------------------------------
    /// `notifications.notify`: raises a notification through the policy.
    pub NotificationsNotify = "notifications.notify" (NotificationsNotifyParams) -> NotificationsNotifyResult;
    /// `notifications.reset`: forgets duplicates.
    pub NotificationsReset = "notifications.reset" (NoParams) -> EmptyParams;

    // --- repositories in a folder (F-195, Rust addition) -------------------------------------
    /// `folders.scan`: the repositories below a folder (progress as `folders.scanProgress`
    /// when the request carries a `scanId`).
    pub FoldersScan = "folders.scan" (FoldersScanParams) -> FolderScanDto;
    /// `folders.repos`: branch, changes and last commit of up to 64 repositories.
    pub FoldersRepos = "folders.repos" (FoldersReposParams) -> FolderRepoSummariesDto;
}
