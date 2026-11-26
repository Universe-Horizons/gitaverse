//! Gitaverse application layer (L3), settings and profiles: the typed settings catalogue, layered
//! settings, keybindings, themes and external tools.
//!
//! Port of `packages/application/src/settings` (TS module M-43). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-appstate` (the TS imports of
//! `../<module>/index.js`), and only on their public items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! The services are [`SettingsService`] (app, profile and repository scopes, keybindings and
//! custom themes), [`ProfileService`], [`ExternalToolsService`] with [`EditorDetector`],
//! [`CommitTemplates`], [`NotificationService`] and the locale helpers.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4).

#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "unit tests check emptiness with plain assertions, as the TS tests do"
    )
)]

mod command_template;
mod commit_templates;
mod doc_slot;
mod editor_detector;
mod errors;
mod external_tools;
mod global_git_config;
mod jsonc;
mod keybindings;
mod launcher;
mod locale;
mod model;
mod notifications;
mod paths;
mod profile_service;
mod profiles;
mod settings_service;
mod themes;
mod tool_presets;
mod zod;

#[cfg(test)]
mod test_support;

pub use command_template::{
    LaunchCommand, LaunchCommandBuilder, LaunchContext, MAX_TEMPLATE_ARGS, MAX_TEMPLATE_LENGTH,
    ParsedTemplate, TEMPLATE_PLACEHOLDERS, TemplatePlaceholder, parse_command_template,
};
pub use commit_templates::{
    CommitTemplateContext, CommitTemplates, normalise_template_body, render_commit_template,
    ticket_from_branch,
};
pub use editor_detector::{DetectedEditor, EditorDetector, EditorSource};
pub use external_tools::{ExternalToolsDeps, ExternalToolsService, LaunchResult};
pub use global_git_config::{
    GlobalGitConfig, IDENTITY_CONFIG_KEYS, IdentityConfigKey, IdentityMemento, PortGlobalGitConfig,
    SyncedIdentity, apply_identity, global_git_config_from_port, read_identity, restore_identity,
};
pub use jsonc::{MAX_JSONC_LENGTH, parse_jsonc, strip_jsonc};
pub use keybindings::{
    Keybinding, KeybindingConflict, KeybindingConflictKind, KeybindingIssue, KeybindingResolution,
    KeybindingSource, MAX_CHORDS, ResolvedKeybinding, default_keybindings,
    detect_keybinding_conflicts, normalise_chord, normalise_chord_sequence, resolve_keybindings,
    validate_user_keybindings,
};
pub use launcher::SpawnerExternalLauncher;
pub use locale::{
    DateFormatter, FALLBACK_LANGUAGE, LocalePreferences, create_date_formatter, resolve_language,
};
pub use model::{
    ANALYSIS_BACKENDS, CommitTemplate, DEFAULT_ANALYSIS_BACKEND, DEFAULT_ANALYSIS_MODEL, DiffLayer,
    LocaleDateFormat, LocaleTimeFormat, LocaleTimeZone, MAX_DIFF_LAYER_PATTERNS, MAX_DIFF_LAYERS,
    NOTIFICATION_ROUTES, NOTIFICATION_SEVERITIES, NotificationPosition, NotificationRoute,
    NotificationRoutes, NotificationSeverity, SETTING_KEYS, SETTINGS_SCHEMA_VERSION, Setting,
    SettingDefinition, SettingKey, SettingOrigin, SettingScope, SettingValues, SettingsDocument,
    SettingsIssue, SettingsValidation, TOOL_KINDS, ToolKind, ToolSelection, UiAvatarStyle,
    is_setting_key, setting, validate_values, validate_values_strict,
};
pub use notifications::{
    DeliveredNotification, DeliveryRoute, MAX_TRACKED_NOTIFICATIONS, Notification,
    NotificationEvent, NotificationService, SuppressionReason,
};
pub use profile_service::{
    ProfileChangeKind, ProfileEvent, ProfileService, ProfileServiceDeps, TabsStore,
};
pub use profiles::{
    DEFAULT_PROFILE_ID, GpgFormatChange, MAX_PROFILES, NewProfile, PROFILES_SCHEMA_VERSION,
    Profile, ProfileAvatar, ProfileBuilder, ProfileIdentity, ProfileIntegration, ProfilePatch,
    ProfileSigningFormat, ProfilesDocument, is_public_key_line,
};
pub use settings_service::{
    KnownCommands, REPO_SETTINGS_CAP, ResolvedSetting, SETTINGS_DOCUMENT_NAMES,
    SettingsChangeScope, SettingsDocumentNames, SettingsEvent, SettingsKeybindings,
    SettingsReadOptions, SettingsService, SettingsServiceDeps, SettingsThemes,
    SettingsWriteOptions, ThemeSummary,
};
pub use themes::{
    BUILTIN_THEME_IDS, BuiltinThemeId, CustomTheme, MAX_CUSTOM_THEMES, MAX_THEME_COLOURS,
    ResolvedTheme, SystemColourScheme, ThemeChoice, builtin_theme, choose_theme_id,
    is_builtin_theme_id, is_safe_colour, is_valid_theme_id, parse_theme_file, resolve_theme,
};
pub use tool_presets::{
    PlatformCommands, TOOL_PRESETS, ToolPreset, default_preset_id, find_preset, presets_for,
};
