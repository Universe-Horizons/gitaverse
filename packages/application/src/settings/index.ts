/**
 * Settings and profiles (module M-43, wave 11): the typed settings catalogue and layered
 * `SettingsService` (app, profile and repository scopes; keybindings; custom themes),
 * `ProfileService`, `ExternalToolsService` with `EditorDetector`, commit templates,
 * `NotificationService` policy and locale preferences.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-43), minimal:
 *
 * 1. `ExternalLauncherPort` is not in `@git-averse/ports` (frozen in Round 1), so it is defined
 *    here with `SpawnerExternalLauncher`, an implementation over `ProcessSpawnerPort`. A future
 *    adapter may implement the port directly.
 * 2. `SettingsService.get` is synchronous (state is loaded by `load()`); `set` is
 *    `AsyncResult<void>` and takes `SettingsWriteOptions` (`CallOptions` plus `repo`) as its
 *    last parameter. `get` takes `{ repo }` to apply repository overrides. Additive:
 *    `getResolved`, `setByKey` (untyped input), `reset`, `setProfileLayer`, `events`,
 *    `keybindings.*` and `themes.*`.
 * 3. `validate(doc)` is synchronous and returns `Result<SettingsDocument>`.
 * 4. `ProfileService` has `create(input)`, `update(id, patch)`, `switch(id)` as specified plus
 *    `load`, `get`, `active`, `remove` and `events`. `list()` is synchronous. Tabs are saved
 *    and restored through a `TabsStore` (satisfied by `AppStateService.tabs`) and the optional
 *    git config sync goes through `GlobalGitConfig` (adapt a `ConfigPort` with
 *    `globalGitConfigFromPort`; `ConfigPort.set` needs an anchor repository).
 * 5. `ExternalToolsService.launch(kind, ctx)` takes `CallOptions` as a third parameter and also
 *    offers `resolve`. For `diff` and `merge`, the `auto` selection means "git's own tool" and
 *    `launch` returns `Unsupported` so the caller falls back to `git difftool/mergetool`.
 * 6. `EditorDetector.detect(o?)` takes `CallOptions` (the plan wrote `o?` without a type).
 * 7. `NotificationService.notify` is as specified; it additionally emits
 *    `notification.suppressed` so hosts and tests can see why nothing was shown.
 * 8. Exported names are prefixed or distinctive (`ToolKind`, `NotificationSeverity`, ...) because
 *    the `application` barrel re-exports every module with `export *`.
 */
export {
  SettingsService,
  REPO_SETTINGS_CAP,
  settingsDocumentNames,
  type ResolvedSetting,
  type SettingsChangeScope,
  type SettingsEvents,
  type SettingsReadOptions,
  type SettingsServiceDeps,
  type SettingsWriteOptions,
} from './settings-service.js';
export {
  SETTINGS_SCHEMA_VERSION,
  commitTemplateSchema,
  isSettingKey,
  notificationRoutes,
  notificationSeverities,
  settingDefinitions,
  settingKeys,
  settingsDocumentSchema,
  toolKinds,
  toolSelectionSchema,
  validateValues,
  validateValuesStrict,
  type CommitTemplate,
  type NotificationRoute,
  type NotificationSeverity,
  type SettingDefinition,
  type SettingKey,
  type SettingOrigin,
  type SettingValue,
  type SettingValues,
  type SettingsDocument,
  type SettingsIssue,
  type SettingsValidation,
  type ToolKind,
  type ToolSelection,
} from './settings-model.js';
export {
  ProfileService,
  type ProfileEvents,
  type ProfileServiceDeps,
  type TabsStore,
} from './profile-service.js';
export {
  DEFAULT_PROFILE_ID,
  MAX_PROFILES,
  PROFILES_SCHEMA_VERSION,
  ProfileBuilder,
  profileAvatarSchema,
  profileIdentitySchema,
  profileIntegrationSchema,
  profileSchema,
  profilesDocumentSchema,
  type NewProfile,
  type Profile,
  type ProfileAvatar,
  type ProfileIdentity,
  type ProfileIntegration,
  type ProfilePatch,
  type ProfilesDocument,
} from './profiles.js';
export {
  applyIdentity,
  globalGitConfigFromPort,
  identityConfigKeys,
  restoreIdentity,
  type GlobalGitConfig,
  type IdentityConfigKey,
  type IdentityMemento,
  type SyncedIdentity,
} from './global-git-config.js';
export {
  ExternalToolsService,
  type ExternalToolsDeps,
  type LaunchResult,
} from './external-tools-service.js';
export {
  LaunchCommandBuilder,
  MAX_TEMPLATE_ARGS,
  MAX_TEMPLATE_LENGTH,
  parseCommandTemplate,
  templatePlaceholders,
  type LaunchCommand,
  type LaunchContext,
  type ParsedTemplate,
  type TemplatePlaceholder,
} from './command-template.js';
export {
  SpawnerExternalLauncher,
  type ExternalLauncherPort,
  type LaunchRequest,
  type LaunchedTool,
} from './launcher.js';
export {
  defaultPresetId,
  findPreset,
  presetsFor,
  toolPresets,
  type ToolPreset,
} from './tool-presets.js';
export { EditorDetector, type DetectedEditor } from './editor-detector.js';
export {
  MAX_TRACKED_NOTIFICATIONS,
  NotificationService,
  type DeliveredNotification,
  type Notification,
  type NotificationEvents,
  type NotificationPosition,
  type SuppressionReason,
} from './notification-service.js';
export {
  FALLBACK_LANGUAGE,
  createDateFormatter,
  resolveLanguage,
  type DateFormatter,
  type LocalePreferences,
} from './locale.js';
export {
  CommitTemplates,
  normaliseTemplateBody,
  renderCommitTemplate,
  ticketFromBranch,
  type CommitTemplateContext,
} from './commit-templates.js';
export {
  MAX_CHORDS,
  defaultKeybindings,
  detectKeybindingConflicts,
  keybindingSchema,
  normaliseChord,
  normaliseChordSequence,
  resolveKeybindings,
  validateUserKeybindings,
  type Keybinding,
  type KeybindingConflict,
  type KeybindingIssue,
  type KeybindingResolution,
  type ResolvedKeybinding,
} from './keybindings.js';
export {
  MAX_CUSTOM_THEMES,
  MAX_THEME_COLOURS,
  builtinTheme,
  builtinThemeIds,
  chooseThemeId,
  customThemeSchema,
  isBuiltinThemeId,
  isSafeColour,
  parseThemeFile,
  resolveTheme,
  themeIdSchema,
  type BuiltinThemeId,
  type CustomTheme,
  type ResolvedTheme,
  type SystemColourScheme,
  type ThemeChoice,
} from './themes.js';
export { MAX_JSONC_LENGTH, parseJsonc, stripJsonc } from './jsonc.js';
