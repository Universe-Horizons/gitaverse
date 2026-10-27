//! The package-barrel halves of `integrations/index.test.ts`, `settings/index.test.ts` and
//! `workspaces/index.test.ts` (the module crates cannot depend on this facade), and the
//! facade's own re-export shape (`index.ts` re-exports every module barrel).
//!
//! "Without name clashes" (TS `export *` refuses ambiguous names) is also enforced for every
//! module by `#![deny(ambiguous_glob_reexports)]` in the facade.

#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

use std::any::{TypeId, type_name_of_val};

use gitaverse_app_integrations as integrations_crate;

/// Checks that each name resolves, through the module's globs, to one item, and that the
/// facade root has it.
macro_rules! same_items {
    ($($name:ident),* $(,)?) => {
        $(
            #[allow(unused_imports, reason = "a compile-time check")]
            use self::$name as _;
            #[allow(unused_imports, reason = "a compile-time check")]
            use gitaverse_application::$name as _;
        )*
    };
}

/// Every root item of `gitaverse-app-integrations` (TS `Object.keys(integrations)`) is reachable at the facade
/// root as the same item: the module glob-imports both crates, so a name the two resolve to
/// different items is ambiguous and fails to compile, and the explicit facade paths fail when
/// the facade lacks a name.
mod integrations_barrel {
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_app_integrations::*;
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_application::*;

    same_items!(
        ACCOUNTS_DOCUMENT_NAME,
        ACCOUNTS_DOCUMENT_VERSION,
        AccountConnector,
        AccountEvent,
        AccountLister,
        AccountPatch,
        AccountService,
        AccountServiceDeps,
        ConnectAccountRequest,
        OAuthTokenSet,
        TokenRefresher,
        account_id,
        token_url,
        BranchFromIssue,
        BranchFromIssueCreated,
        BranchFromIssueDeps,
        BranchFromIssueRequest,
        BranchFromIssueResult,
        BranchNameContext,
        BranchNameOptions,
        BranchSeparator,
        DEFAULT_BRANCH_TEMPLATE,
        issue_branch_type,
        render_branch_name,
        CircuitBreaker,
        CircuitBreakerOptions,
        CircuitEvent,
        CircuitState,
        FailurePredicate,
        is_circuit_open,
        is_transient_failure,
        with_circuit_breaker,
        PrBranchEntry,
        PrDecorationEvent,
        PrDecorationLoader,
        PrDecorationLoaderDeps,
        PrDecorationProvider,
        PrDecorationSnapshot,
        BranchCommands,
        RemoteCommands,
        WorktreeCommands,
        IntegrationServices,
        IntegrationServicesDeps,
        create_integration_services,
        IssueCreateRequest,
        IssueListQuery,
        IssueService,
        IssueServiceDeps,
        IssueTracker,
        OAuthClient,
        OAuthClientSource,
        OAuthEvent,
        OAuthFlow,
        OAuthFlowInfo,
        OAuthFlowKind,
        OAuthService,
        OAuthServiceDeps,
        OAuthStartRequest,
        PkcePair,
        create_pkce,
        pkce_challenge,
        safe_equal,
        with_query,
        PullRequestCheckoutMode,
        PullRequestCheckoutOptions,
        PullRequestCheckoutResult,
        PullRequestCreateRequest,
        PullRequestFilter,
        PullRequestListQuery,
        PullRequestRefFetcher,
        PullRequestService,
        PullRequestServiceDeps,
        PullRequestTarget,
        default_worktree_path,
        fork_remote_name,
        remote_port_ref_fetcher,
        AccountAuth,
        AccountTokenSource,
        HostingAccount,
        ProviderRegistry,
        ProviderRegistryDeps,
        ProviderRegistryEvent,
        ProviderResolution,
        match_account,
        HostedRemote,
        RemoteLister,
        RemoteMatcher,
        RemoteMatcherDeps,
        ParsedRemoteUrl,
        generic_repo_id,
        parse_remote_url,
        repo_full_name,
        repo_id_of_remote,
        same_repo,
        DefaultTrackerService,
        IssueLink,
        IssueLinkSource,
        IssueTrackerConfig,
        IssueTrackerSource,
        MAX_ISSUE_LINKS_PER_REPO,
        TRACKERS_DOCUMENT_NAME,
        TRACKERS_DOCUMENT_VERSION,
        TrackerScope,
        TrackerSetting
    );
}

/// Every root item of `gitaverse-app-settings` (TS `Object.keys(settings)`) is reachable at the facade
/// root as the same item: the module glob-imports both crates, so a name the two resolve to
/// different items is ambiguous and fails to compile, and the explicit facade paths fail when
/// the facade lacks a name.
mod settings_barrel {
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_app_settings::*;
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_application::*;

    same_items!(
        LaunchCommand,
        LaunchCommandBuilder,
        LaunchContext,
        MAX_TEMPLATE_ARGS,
        MAX_TEMPLATE_LENGTH,
        ParsedTemplate,
        TEMPLATE_PLACEHOLDERS,
        TemplatePlaceholder,
        parse_command_template,
        CommitTemplateContext,
        CommitTemplates,
        normalise_template_body,
        render_commit_template,
        ticket_from_branch,
        DetectedEditor,
        EditorDetector,
        EditorSource,
        ExternalToolsDeps,
        ExternalToolsService,
        LaunchResult,
        GlobalGitConfig,
        IDENTITY_CONFIG_KEYS,
        IdentityConfigKey,
        IdentityMemento,
        PortGlobalGitConfig,
        SyncedIdentity,
        apply_identity,
        global_git_config_from_port,
        restore_identity,
        MAX_JSONC_LENGTH,
        parse_jsonc,
        strip_jsonc,
        Keybinding,
        KeybindingConflict,
        KeybindingConflictKind,
        KeybindingIssue,
        KeybindingResolution,
        KeybindingSource,
        MAX_CHORDS,
        ResolvedKeybinding,
        default_keybindings,
        detect_keybinding_conflicts,
        normalise_chord,
        normalise_chord_sequence,
        resolve_keybindings,
        validate_user_keybindings,
        SpawnerExternalLauncher,
        DateFormatter,
        FALLBACK_LANGUAGE,
        LocalePreferences,
        create_date_formatter,
        resolve_language,
        CommitTemplate,
        LocaleDateFormat,
        LocaleTimeFormat,
        LocaleTimeZone,
        NOTIFICATION_ROUTES,
        NOTIFICATION_SEVERITIES,
        NotificationPosition,
        NotificationRoute,
        NotificationRoutes,
        NotificationSeverity,
        SETTING_KEYS,
        SETTINGS_SCHEMA_VERSION,
        Setting,
        SettingDefinition,
        SettingKey,
        SettingOrigin,
        SettingScope,
        SettingValues,
        SettingsDocument,
        SettingsIssue,
        SettingsValidation,
        TOOL_KINDS,
        ToolKind,
        ToolSelection,
        UiAvatarStyle,
        is_setting_key,
        setting,
        validate_values,
        validate_values_strict,
        DeliveredNotification,
        DeliveryRoute,
        MAX_TRACKED_NOTIFICATIONS,
        Notification,
        NotificationEvent,
        NotificationService,
        SuppressionReason,
        ProfileChangeKind,
        ProfileEvent,
        ProfileService,
        ProfileServiceDeps,
        TabsStore,
        DEFAULT_PROFILE_ID,
        MAX_PROFILES,
        NewProfile,
        PROFILES_SCHEMA_VERSION,
        Profile,
        ProfileAvatar,
        ProfileBuilder,
        ProfileIdentity,
        ProfileIntegration,
        ProfilePatch,
        ProfilesDocument,
        KnownCommands,
        REPO_SETTINGS_CAP,
        ResolvedSetting,
        SETTINGS_DOCUMENT_NAMES,
        SettingsChangeScope,
        SettingsDocumentNames,
        SettingsEvent,
        SettingsKeybindings,
        SettingsReadOptions,
        SettingsService,
        SettingsServiceDeps,
        SettingsThemes,
        SettingsWriteOptions,
        ThemeSummary,
        BUILTIN_THEME_IDS,
        BuiltinThemeId,
        CustomTheme,
        MAX_CUSTOM_THEMES,
        MAX_THEME_COLOURS,
        ResolvedTheme,
        SystemColourScheme,
        ThemeChoice,
        builtin_theme,
        choose_theme_id,
        is_builtin_theme_id,
        is_safe_colour,
        is_valid_theme_id,
        parse_theme_file,
        resolve_theme,
        PlatformCommands,
        TOOL_PRESETS,
        ToolPreset,
        default_preset_id,
        find_preset,
        presets_for
    );
}

/// Every root item of `gitaverse-app-workspaces` (TS `Object.keys(workspaces)`) is reachable at the facade
/// root as the same item: the module glob-imports both crates, so a name the two resolve to
/// different items is ambiguous and fails to compile, and the explicit facade paths fail when
/// the facade lacks a name.
mod workspaces_barrel {
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_app_workspaces::*;
    #[allow(
        unused_imports,
        reason = "the globs only provide the names checked below"
    )]
    use gitaverse_application::*;

    same_items!(
        BulkAction,
        BulkDeps,
        BulkItem,
        BulkItemStatus,
        BulkOptions,
        BulkProgress,
        BulkProgressListener,
        BulkProgressState,
        BulkPuller,
        BulkResult,
        BulkSkipReason,
        BulkSummary,
        DEFAULT_BULK_CONCURRENCY,
        run_bulk,
        CodeWorkspaceFolder,
        MAX_CODE_WORKSPACE_FOLDERS,
        MAX_CODE_WORKSPACE_LENGTH,
        ParsedCodeWorkspace,
        SkippedFolder,
        SkippedFolderReason,
        code_workspace_name,
        file_uri_to_path,
        parse_code_workspace,
        strip_json_comments,
        DEFAULT_LAUNCHPAD_LIMIT,
        IssueLister,
        LaunchpadCounts,
        LaunchpadDetail,
        LaunchpadFailure,
        LaunchpadFilters,
        LaunchpadIssue,
        LaunchpadItem,
        LaunchpadItemBase,
        LaunchpadKind,
        LaunchpadOptions,
        LaunchpadPullRequest,
        LaunchpadResult,
        LaunchpadScope,
        LaunchpadService,
        LaunchpadServiceDeps,
        LaunchpadSkipReason,
        LaunchpadSkipped,
        LaunchpadSource,
        LaunchpadStateFilter,
        LaunchpadWip,
        PullRequestLister,
        compare_items,
        matches_text,
        MAX_WORKSPACE_NAME_LENGTH,
        MAX_WORKSPACE_REPOS,
        MAX_WORKSPACES,
        RepoRecord,
        WORKSPACE_KINDS,
        WORKSPACES_DOCUMENT_NAME,
        WORKSPACES_SCHEMA_VERSION,
        Workspace,
        WorkspaceKind,
        WorkspaceRecord,
        WorkspaceRepo,
        WorkspacesDocument,
        FoundRepo,
        MAX_ROOT_SEARCH_DEPTH,
        RepoKind,
        ScanOptions,
        ScanResult,
        detect_repository,
        find_repository_root,
        scan_for_repositories,
        SessionProvider,
        WorkspaceSessions,
        StatusCounts,
        StatusReader,
        WipFailure,
        WipOperation,
        WipOptions,
        WipRead,
        WipRepo,
        WipReport,
        WipService,
        WipServiceDeps,
        WipSkipReason,
        WipSkipped,
        WipUpstream,
        WorkspaceSource,
        count_status,
        read_wip,
        wip_repo_of,
        ListOptions,
        MissingRepo,
        SyncResult,
        SyncSkipReason,
        SyncSkipped,
        WorkspaceChangeReason,
        WorkspaceEvent,
        WorkspacePatch,
        WorkspaceService,
        WorkspaceServiceDeps,
        WorkspaceSpec,
        WorkspaceServices,
        WorkspaceServicesDeps,
        create_workspace_services
    );
}

macro_rules! same_type {
    ($($name:ident),* $(,)?) => {
        $(
            assert_eq!(
                TypeId::of::<gitaverse_application::$name>(),
                TypeId::of::<integrations_crate::$name>(),
                stringify!($name)
            );
        )*
    };
}

macro_rules! same_fn {
    ($($name:ident),* $(,)?) => {
        $(
            assert_eq!(
                type_name_of_val(&gitaverse_application::$name),
                type_name_of_val(&integrations_crate::$name),
                stringify!($name)
            );
            assert!(type_name_of_val(&gitaverse_application::$name).starts_with("gitaverse_app_integrations::"));
        )*
    };
}

#[test]
fn integrations_exports_the_public_services_and_helpers_also_through_the_package_barrel() {
    same_type!(
        ProviderRegistry,
        AccountService,
        RemoteMatcher,
        OAuthService,
        PullRequestService,
        IssueService,
        BranchFromIssue,
        DefaultTrackerService,
        PrDecorationProvider,
        PrDecorationLoader,
        CircuitBreaker,
    );
    same_fn!(
        with_circuit_breaker,
        create_integration_services,
        remote_port_ref_fetcher,
        parse_remote_url,
        render_branch_name,
        match_account,
        create_pkce,
    );
    assert_eq!(
        gitaverse_application::DEFAULT_BRANCH_TEMPLATE,
        "{type}/{number}-{title}"
    );
    assert_eq!(
        gitaverse_application::ACCOUNTS_DOCUMENT_NAME,
        "integrations/accounts"
    );
    assert_eq!(
        gitaverse_application::TRACKERS_DOCUMENT_NAME,
        "integrations/trackers"
    );
}

#[test]
fn settings_and_workspaces_services_are_reachable_at_the_facade_root() {
    assert_eq!(
        TypeId::of::<gitaverse_application::SettingsService>(),
        TypeId::of::<gitaverse_app_settings::SettingsService>()
    );
    assert_eq!(
        TypeId::of::<gitaverse_application::WorkspaceService>(),
        TypeId::of::<gitaverse_app_workspaces::WorkspaceService>()
    );
    assert_eq!(
        type_name_of_val(&gitaverse_application::create_workspace_services),
        type_name_of_val(&gitaverse_app_workspaces::create_workspace_services)
    );
}

#[test]
fn every_module_is_also_reachable_as_a_module_named_after_its_directory() {
    use gitaverse_application as app;
    assert_eq!(
        TypeId::of::<app::session::RepositorySession>(),
        TypeId::of::<app::RepositorySession>()
    );
    assert_eq!(
        TypeId::of::<app::commands::CommandExecutor>(),
        TypeId::of::<app::CommandExecutor>()
    );
    assert_eq!(
        TypeId::of::<app::settings::SettingsService>(),
        TypeId::of::<app::SettingsService>()
    );
    assert_eq!(
        TypeId::of::<app::workspaces::WorkspaceService>(),
        TypeId::of::<app::WorkspaceService>()
    );
    assert_eq!(
        TypeId::of::<app::integrations::ProviderRegistry>(),
        TypeId::of::<app::ProviderRegistry>()
    );
}
