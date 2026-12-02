//! The typed settings catalogue (M-43): every setting has a dotted key, a schema, a default and
//! the scopes it may be set in. Precedence when reading: default < app < profile < repo. Port of
//! `settings/settings-model.ts`.

use std::marker::PhantomData;

use gitaverse_kernel::{AppError, DetailValue, Message, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::command_template::parse_command_template;
use crate::errors::{invalid, is_lower_alnum, is_lower_alnum_dash, matches_id};
use crate::locale::canonical_language;
use crate::themes::theme_id;
use crate::zod::{self, Check, Issue};

/// Schema version of every settings document written by this build.
pub const SETTINGS_SCHEMA_VERSION: u64 = 1;

/// External tool kinds that can be launched (F-036, F-097, F-137, F-143), TS `ToolKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolKind {
    /// `diff`.
    Diff,
    /// `merge`.
    Merge,
    /// `editor`.
    Editor,
    /// `terminal`.
    Terminal,
    /// `fileManager`.
    FileManager,
}

impl ToolKind {
    /// The TS name (`fileManager`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Diff => "diff",
            Self::Merge => "merge",
            Self::Editor => "editor",
            Self::Terminal => "terminal",
            Self::FileManager => "fileManager",
        }
    }

    /// The `tools.<kind>` setting of this kind.
    pub const fn setting(self) -> Setting<ToolSelection> {
        match self {
            Self::Diff => setting::TOOLS_DIFF,
            Self::Merge => setting::TOOLS_MERGE,
            Self::Editor => setting::TOOLS_EDITOR,
            Self::Terminal => setting::TOOLS_TERMINAL,
            Self::FileManager => setting::TOOLS_FILE_MANAGER,
        }
    }
}

/// Every tool kind (TS `toolKinds`).
pub const TOOL_KINDS: [ToolKind; 5] = [
    ToolKind::Diff,
    ToolKind::Merge,
    ToolKind::Editor,
    ToolKind::Terminal,
    ToolKind::FileManager,
];

/// Severities of notifications, least to most severe (F-146), TS `NotificationSeverity`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum NotificationSeverity {
    /// `info` (the default minimum).
    #[default]
    Info,
    /// `success`.
    Success,
    /// `warning`.
    Warning,
    /// `error`.
    Error,
}

impl NotificationSeverity {
    /// The TS name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Every severity, least severe first (TS `notificationSeverities`).
pub const NOTIFICATION_SEVERITIES: [NotificationSeverity; 4] = [
    NotificationSeverity::Info,
    NotificationSeverity::Success,
    NotificationSeverity::Warning,
    NotificationSeverity::Error,
];

/// Where a notification is shown (TS `NotificationRoute`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotificationRoute {
    /// `toast`.
    Toast,
    /// `desktop`.
    Desktop,
    /// `both`.
    Both,
    /// `none`.
    None,
}

/// Every route (TS `notificationRoutes`).
pub const NOTIFICATION_ROUTES: [NotificationRoute; 4] = [
    NotificationRoute::Toast,
    NotificationRoute::Desktop,
    NotificationRoute::Both,
    NotificationRoute::None,
];

/// The route of each severity (`notifications.routes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationRoutes {
    /// Route of `info`.
    pub info: NotificationRoute,
    /// Route of `success`.
    pub success: NotificationRoute,
    /// Route of `warning`.
    pub warning: NotificationRoute,
    /// Route of `error`.
    pub error: NotificationRoute,
}

impl Default for NotificationRoutes {
    /// Toasts, and errors on both channels.
    fn default() -> Self {
        Self {
            info: NotificationRoute::Toast,
            success: NotificationRoute::Toast,
            warning: NotificationRoute::Toast,
            error: NotificationRoute::Both,
        }
    }
}

impl NotificationRoutes {
    /// The route of `severity`.
    pub const fn get(&self, severity: NotificationSeverity) -> NotificationRoute {
        match severity {
            NotificationSeverity::Info => self.info,
            NotificationSeverity::Success => self.success,
            NotificationSeverity::Warning => self.warning,
            NotificationSeverity::Error => self.error,
        }
    }
}

/// Where on screen toasts appear (`ui.notificationPosition`, TS `NotificationPosition`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationPosition {
    /// `top-left`.
    TopLeft,
    /// `top-right`.
    TopRight,
    /// `bottom-left`.
    BottomLeft,
    /// `bottom-right` (the default).
    #[default]
    BottomRight,
}

/// How people are shown (`ui.avatars`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiAvatarStyle {
    /// `avatars` (the default).
    #[default]
    Avatars,
    /// `initials`.
    Initials,
}

/// The date preference (`locale.dateFormat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocaleDateFormat {
    /// `locale`: the language's medium date (the default).
    #[default]
    Locale,
    /// `iso`: `YYYY-MM-DD`.
    Iso,
    /// `relative`: `3 hours ago`.
    Relative,
}

/// The time preference (`locale.timeFormat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LocaleTimeFormat {
    /// `locale`: the language's hour cycle (the default).
    #[default]
    #[serde(rename = "locale")]
    Locale,
    /// `12h`.
    #[serde(rename = "12h")]
    H12,
    /// `24h`.
    #[serde(rename = "24h")]
    H24,
}

/// The time-zone preference (`locale.timeZone`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocaleTimeZone {
    /// `local` (the default).
    #[default]
    Local,
    /// `utc`.
    Utc,
}

fn is_preset_id(s: &str) -> bool {
    matches_id(s, is_lower_alnum, is_lower_alnum_dash, 40)
}

/// The tool a user picked: `auto` (the platform default, the first detected editor, or git's
/// configured tool for diff and merge), a preset id, or `custom` with a command template (TS
/// `toolSelectionSchema`, `ToolSelection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolSelection {
    /// `auto`, `custom` or a preset id.
    #[serde(default = "auto")]
    pub preset: String,
    /// The command template of a `custom` tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
}

fn auto() -> String {
    "auto".to_owned()
}

impl Default for ToolSelection {
    fn default() -> Self {
        Self::auto()
    }
}

impl ToolSelection {
    /// `{ preset: "auto" }`.
    pub fn auto() -> Self {
        Self {
            preset: auto(),
            template: None,
        }
    }

    /// A preset (`{ preset: id }`).
    pub fn preset(id: impl Into<String>) -> Self {
        Self {
            preset: id.into(),
            template: None,
        }
    }

    /// A custom tool with a command template.
    pub fn custom(template: impl Into<String>) -> Self {
        Self {
            preset: "custom".to_owned(),
            template: Some(template.into()),
        }
    }

    /// Checks an untyped value against the schema (TS `toolSelectionSchema.safeParse`); the
    /// preset defaults to `auto`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.invalid-value`) with the problem as `reason`.
    pub fn from_value(value: &Value) -> Result<Self> {
        Self::check(value).map_err(|issue| invalid_value("tools", &issue.message))
    }

    pub(crate) fn check(value: &Value) -> Check<Self> {
        let map = zod::object(value)?;
        let preset = match map.get("preset") {
            None => auto(),
            Some(p) => {
                let s = zod::string(p).map_err(|e| e.at("preset"))?;
                if !is_preset_id(s) {
                    return Err(Issue::new("invalid preset id").at("preset"));
                }
                s.to_owned()
            }
        };
        let template = match map.get("template") {
            None => None,
            Some(t) => Some(
                zod::string_len(t, 0, 2000)
                    .map_err(|e| e.at("template"))?
                    .to_owned(),
            ),
        };
        zod::strict(map, &["preset", "template"])?;
        if preset == "custom" {
            let Some(t) = &template else {
                return Err(Issue::new("a custom tool needs a command template"));
            };
            if let Err(e) = parse_command_template(t) {
                return Err(Issue::new(e.message().fallback.to_string()));
            }
        } else if template.is_some() {
            return Err(Issue::new("a template is only allowed for a custom tool"));
        }
        Ok(Self { preset, template })
    }
}

fn is_template_id(s: &str) -> bool {
    matches_id(s, is_lower_alnum, is_lower_alnum_dash, 62)
}

/// A commit message template (F-061 style templates, stored locally), TS
/// `commitTemplateSchema`, `CommitTemplate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitTemplate {
    /// Slug id (`[a-z0-9][a-z0-9-]{0,62}`).
    pub id: String,
    /// Display name (1 to 100 characters).
    pub name: String,
    /// Template text (at most 10 000 characters).
    pub body: String,
}

impl CommitTemplate {
    /// Checks an untyped value against the schema (TS `commitTemplateSchema.safeParse`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.invalid-value`) with the problem as `reason`.
    pub fn from_value(value: &Value) -> Result<Self> {
        Self::check(value).map_err(|issue| invalid_value("commit.templates", &issue.message))
    }

    pub(crate) fn check(value: &Value) -> Check<Self> {
        let map = zod::object(value)?;
        let id = zod::string(zod::required(map, "id")?).map_err(|e| e.at("id"))?;
        if !is_template_id(id) {
            return Err(Issue::new("invalid template id").at("id"));
        }
        let name =
            zod::string_len(zod::required(map, "name")?, 1, 100).map_err(|e| e.at("name"))?;
        let body =
            zod::string_len(zod::required(map, "body")?, 0, 10_000).map_err(|e| e.at("body"))?;
        zod::strict(map, &["id", "name", "body"])?;
        Ok(Self {
            id: id.to_owned(),
            name: name.to_owned(),
            body: body.to_owned(),
        })
    }
}

/// The most layers `ui.diffLayers` may hold.
pub const MAX_DIFF_LAYERS: usize = 16;
/// The most patterns one layer of `ui.diffLayers` may hold.
pub const MAX_DIFF_LAYER_PATTERNS: usize = 32;

/// One layer of the changed-files composition bar (`ui.diffLayers`, Rust addition): its name and
/// the glob patterns of its paths (`gitaverse_change_map::Glob`); the first layer with a
/// matching pattern wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffLayer {
    /// The name the legend shows (1 to 32 characters).
    pub name: String,
    /// Glob patterns (at most 32, each at most 256 characters and compiling).
    pub patterns: Vec<String>,
}

impl DiffLayer {
    pub(crate) fn check(value: &Value) -> Check<Self> {
        let map = zod::object(value)?;
        let name = zod::string_len(zod::required(map, "name")?, 1, 32).map_err(|e| e.at("name"))?;
        let items = zod::array(zod::required(map, "patterns")?, MAX_DIFF_LAYER_PATTERNS)
            .map_err(|e| e.at("patterns"))?;
        let mut patterns = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let p = zod::string_len(item, 1, gitaverse_change_map::MAX_GLOB_LEN)
                .map_err(|e| e.at(i.to_string()).at("patterns"))?;
            if let Err(e) = gitaverse_change_map::Glob::new(p) {
                return Err(Issue::new(e.describe()).at(i.to_string()).at("patterns"));
            }
            patterns.push(p.to_owned());
        }
        zod::strict(map, &["name", "patterns"])?;
        Ok(Self {
            name: name.to_owned(),
            patterns,
        })
    }
}

/// A setting key such as `ui.theme` (TS `SettingKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingKey {
    /// `ui.theme`: the theme id.
    UiTheme,
    /// `ui.themeSync`: follow the OS light/dark scheme.
    UiThemeSync,
    /// `ui.themeLight`: the theme for a light OS scheme.
    UiThemeLight,
    /// `ui.themeDark`: the theme for a dark OS scheme.
    UiThemeDark,
    /// `ui.avatars`.
    UiAvatars,
    /// `ui.notificationPosition`.
    UiNotificationPosition,
    /// `ui.hiddenPanels`.
    UiHiddenPanels,
    /// `ui.showMergedWork`: merged and deleted branches on lanes of their own instead of
    /// folded into their merge commits (Rust addition).
    UiShowMergedWork,
    /// `ui.diffLayers`: the layers of the changed-files composition bar, `{name, patterns}` in
    /// order; empty for the built-in rules (Rust addition).
    UiDiffLayers,
    /// `ui.diffTestsNested`: tests shown under the code they test in the changed-files tree
    /// (Rust addition).
    UiDiffTestsNested,
    /// `ui.imagination`: Imagination's pen pressure curve, navigation puck and brush presets,
    /// one object (Rust addition).
    UiImagination,
    /// `analysis.enabled`: "Analyse with Claude" offered; the repository override is the
    /// per-repository off switch (Rust addition, ADR-0007).
    AnalysisEnabled,
    /// `analysis.backend`: how the request reaches Claude: `claude-code` (the Claude Code
    /// CLI and its login, the default) or `api-key` (the Messages API with a key) (Rust
    /// addition).
    AnalysisBackend,
    /// `analysis.model`: the model id sent to the API (Rust addition).
    AnalysisModel,
    /// `analysis.effort`: `low`, `medium`, `high`, `xhigh` or `max` (Rust addition).
    AnalysisEffort,
    /// `analysis.maxInputTokens`: the input budget; larger changes leave files out (Rust
    /// addition).
    AnalysisMaxInputTokens,
    /// `analysis.allowFallback`: let the API answer a refusal with its fallback model (Rust
    /// addition).
    AnalysisAllowFallback,
    /// `analysis.alwaysConfirm`: ask for consent before every send (Rust addition).
    AnalysisAlwaysConfirm,
    /// `analysis.confirmAboveUsd`: ask again when the upper cost estimate exceeds this many
    /// dollars (Rust addition).
    AnalysisConfirmAboveUsd,
    /// `locale.language`: `system` or a BCP 47 tag.
    LocaleLanguage,
    /// `locale.dateFormat`.
    LocaleDateFormat,
    /// `locale.timeFormat`.
    LocaleTimeFormat,
    /// `locale.timeZone`.
    LocaleTimeZone,
    /// `tools.diff`.
    ToolsDiff,
    /// `tools.merge`.
    ToolsMerge,
    /// `tools.editor`.
    ToolsEditor,
    /// `tools.terminal`.
    ToolsTerminal,
    /// `tools.fileManager`.
    ToolsFileManager,
    /// `commit.templates`.
    CommitTemplates,
    /// `commit.defaultTemplateId`.
    CommitDefaultTemplateId,
    /// `notifications.enabled`.
    NotificationsEnabled,
    /// `notifications.minSeverity`.
    NotificationsMinSeverity,
    /// `notifications.routes`.
    NotificationsRoutes,
    /// `notifications.dedupeWindowMs`.
    NotificationsDedupeWindowMs,
    /// `notifications.mutedSources`.
    NotificationsMutedSources,
}

/// Every key, in catalogue order (TS `settingKeys`).
pub const SETTING_KEYS: [SettingKey; 35] = [
    SettingKey::UiTheme,
    SettingKey::UiThemeSync,
    SettingKey::UiThemeLight,
    SettingKey::UiThemeDark,
    SettingKey::UiAvatars,
    SettingKey::UiNotificationPosition,
    SettingKey::UiHiddenPanels,
    SettingKey::UiShowMergedWork,
    SettingKey::UiDiffLayers,
    SettingKey::UiDiffTestsNested,
    SettingKey::UiImagination,
    SettingKey::AnalysisEnabled,
    SettingKey::AnalysisBackend,
    SettingKey::AnalysisModel,
    SettingKey::AnalysisEffort,
    SettingKey::AnalysisMaxInputTokens,
    SettingKey::AnalysisAllowFallback,
    SettingKey::AnalysisAlwaysConfirm,
    SettingKey::AnalysisConfirmAboveUsd,
    SettingKey::LocaleLanguage,
    SettingKey::LocaleDateFormat,
    SettingKey::LocaleTimeFormat,
    SettingKey::LocaleTimeZone,
    SettingKey::ToolsDiff,
    SettingKey::ToolsMerge,
    SettingKey::ToolsEditor,
    SettingKey::ToolsTerminal,
    SettingKey::ToolsFileManager,
    SettingKey::CommitTemplates,
    SettingKey::CommitDefaultTemplateId,
    SettingKey::NotificationsEnabled,
    SettingKey::NotificationsMinSeverity,
    SettingKey::NotificationsRoutes,
    SettingKey::NotificationsDedupeWindowMs,
    SettingKey::NotificationsMutedSources,
];

impl SettingKey {
    /// The dotted key (`ui.theme`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UiTheme => "ui.theme",
            Self::UiThemeSync => "ui.themeSync",
            Self::UiThemeLight => "ui.themeLight",
            Self::UiThemeDark => "ui.themeDark",
            Self::UiAvatars => "ui.avatars",
            Self::UiNotificationPosition => "ui.notificationPosition",
            Self::UiHiddenPanels => "ui.hiddenPanels",
            Self::UiShowMergedWork => "ui.showMergedWork",
            Self::UiDiffLayers => "ui.diffLayers",
            Self::UiDiffTestsNested => "ui.diffTestsNested",
            Self::UiImagination => "ui.imagination",
            Self::AnalysisEnabled => "analysis.enabled",
            Self::AnalysisBackend => "analysis.backend",
            Self::AnalysisModel => "analysis.model",
            Self::AnalysisEffort => "analysis.effort",
            Self::AnalysisMaxInputTokens => "analysis.maxInputTokens",
            Self::AnalysisAllowFallback => "analysis.allowFallback",
            Self::AnalysisAlwaysConfirm => "analysis.alwaysConfirm",
            Self::AnalysisConfirmAboveUsd => "analysis.confirmAboveUsd",
            Self::LocaleLanguage => "locale.language",
            Self::LocaleDateFormat => "locale.dateFormat",
            Self::LocaleTimeFormat => "locale.timeFormat",
            Self::LocaleTimeZone => "locale.timeZone",
            Self::ToolsDiff => "tools.diff",
            Self::ToolsMerge => "tools.merge",
            Self::ToolsEditor => "tools.editor",
            Self::ToolsTerminal => "tools.terminal",
            Self::ToolsFileManager => "tools.fileManager",
            Self::CommitTemplates => "commit.templates",
            Self::CommitDefaultTemplateId => "commit.defaultTemplateId",
            Self::NotificationsEnabled => "notifications.enabled",
            Self::NotificationsMinSeverity => "notifications.minSeverity",
            Self::NotificationsRoutes => "notifications.routes",
            Self::NotificationsDedupeWindowMs => "notifications.dedupeWindowMs",
            Self::NotificationsMutedSources => "notifications.mutedSources",
        }
    }

    /// The key called `key` (TS `isSettingKey` as a parse).
    pub fn parse(key: &str) -> Option<Self> {
        SETTING_KEYS.into_iter().find(|k| k.as_str() == key)
    }

    /// The catalogue entry of this key (TS `settingDefinitions[key]`).
    pub fn definition(self) -> SettingDefinition {
        use SettingKey as K;
        let (default_value, profile, repo) = match self {
            K::UiTheme | K::UiThemeDark => (json!("dark"), true, false),
            K::UiThemeLight => (json!("light"), true, false),
            K::UiThemeSync | K::UiShowMergedWork | K::AnalysisAlwaysConfirm => {
                (json!(false), true, false)
            }
            K::UiAvatars => (json!("avatars"), true, false),
            K::UiDiffLayers => (json!([]), true, true),
            K::UiImagination => (json!({}), true, false),
            K::UiNotificationPosition => (json!("bottom-right"), true, false),
            K::UiHiddenPanels | K::NotificationsMutedSources => (json!([]), true, false),
            K::LocaleLanguage => (json!("system"), true, false),
            K::LocaleDateFormat | K::LocaleTimeFormat => (json!("locale"), true, false),
            K::LocaleTimeZone => (json!("local"), true, false),
            K::ToolsDiff
            | K::ToolsMerge
            | K::ToolsEditor
            | K::ToolsTerminal
            | K::ToolsFileManager => (json!({ "preset": "auto" }), true, true),
            K::CommitTemplates => (json!([]), false, true),
            K::CommitDefaultTemplateId => (Value::Null, false, true),
            K::NotificationsEnabled | K::UiDiffTestsNested | K::AnalysisAllowFallback => {
                (json!(true), true, false)
            }
            K::NotificationsMinSeverity => (json!("info"), true, false),
            K::NotificationsRoutes => (
                json!({ "info": "toast", "success": "toast", "warning": "toast", "error": "both" }),
                true,
                false,
            ),
            K::NotificationsDedupeWindowMs => (json!(5000), true, false),
            K::AnalysisEnabled => (json!(true), true, true),
            K::AnalysisBackend => (json!(DEFAULT_ANALYSIS_BACKEND), true, false),
            K::AnalysisModel => (json!(DEFAULT_ANALYSIS_MODEL), true, false),
            K::AnalysisEffort => (json!("medium"), true, false),
            K::AnalysisMaxInputTokens => (json!(150_000), true, false),
            K::AnalysisConfirmAboveUsd => (json!(0.5), true, false),
        };
        SettingDefinition {
            key: self,
            default_value,
            profile,
            repo,
        }
    }
}

impl std::fmt::Display for SettingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// True when `key` is a known setting (TS `isSettingKey`).
pub fn is_setting_key(key: &str) -> bool {
    SettingKey::parse(key).is_some()
}

/// Metadata of one setting (TS `SettingDefinition`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingDefinition {
    /// The key.
    pub key: SettingKey,
    /// The default, as JSON.
    pub default_value: Value,
    /// May a profile override it?
    pub profile: bool,
    /// May a repository override it?
    pub repo: bool,
}

/// The values of `analysis.backend`.
pub const ANALYSIS_BACKENDS: [&str; 2] = ["claude-code", "api-key"];

/// The default of `analysis.backend`: the Claude Code CLI with the user's own login.
pub const DEFAULT_ANALYSIS_BACKEND: &str = "claude-code";

/// The default of `analysis.model`.
pub const DEFAULT_ANALYSIS_MODEL: &str = "claude-opus-5-5";

/// `^[a-z0-9][a-z0-9.-]{2,63}$`: a model id as the API names it.
fn is_model_id(s: &str) -> bool {
    let b = s.as_bytes();
    (3..=64).contains(&b.len())
        && b.first()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
}

fn hidden_panel(s: &str) -> bool {
    matches_id(
        s,
        is_lower_alnum,
        |b| is_lower_alnum_dash(b) || b == b'.',
        40,
    )
}

impl SettingDefinition {
    /// Checks `value` against the setting's schema and returns the parsed value (defaults
    /// applied, as zod's output).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.invalid-value`) with the problem as `reason`.
    pub fn check(&self, value: &Value) -> Result<Value> {
        self.parse(value)
            .map_err(|issue| invalid_value(self.key.as_str(), &issue.message))
    }

    pub(crate) fn parse(&self, v: &Value) -> Check<Value> {
        use SettingKey as K;
        match self.key {
            K::UiTheme | K::UiThemeLight | K::UiThemeDark => theme_id(v).map(|_| v.clone()),
            K::UiThemeSync
            | K::UiShowMergedWork
            | K::UiDiffTestsNested
            | K::NotificationsEnabled => zod::boolean(v).map(|_| v.clone()),
            K::UiDiffLayers => {
                let items = zod::array(v, MAX_DIFF_LAYERS)?;
                zod::each(items, |item| DiffLayer::check(item).map(|_| ()))?;
                Ok(v.clone())
            }
            K::UiImagination => imagination(v).map(|()| v.clone()),
            K::UiAvatars => zod::one_of(v, &["avatars", "initials"]).map(|_| v.clone()),
            K::UiNotificationPosition => {
                zod::one_of(v, &["top-left", "top-right", "bottom-left", "bottom-right"])
                    .map(|_| v.clone())
            }
            K::UiHiddenPanels => {
                let items = zod::array(v, 50)?;
                zod::each(items, |item| {
                    let s = zod::string(item)?;
                    if hidden_panel(s) {
                        Ok(())
                    } else {
                        Err(Issue::new("Invalid"))
                    }
                })?;
                Ok(v.clone())
            }
            K::LocaleLanguage => {
                let s = zod::string_len(v, 0, 35)?;
                if s == "system" || canonical_language(s).is_some() {
                    Ok(v.clone())
                } else {
                    Err(Issue::new("invalid language tag"))
                }
            }
            K::LocaleDateFormat => {
                zod::one_of(v, &["locale", "iso", "relative"]).map(|_| v.clone())
            }
            K::LocaleTimeFormat => zod::one_of(v, &["locale", "12h", "24h"]).map(|_| v.clone()),
            K::LocaleTimeZone => zod::one_of(v, &["local", "utc"]).map(|_| v.clone()),
            K::ToolsDiff
            | K::ToolsMerge
            | K::ToolsEditor
            | K::ToolsTerminal
            | K::ToolsFileManager => {
                let t = ToolSelection::check(v)?;
                serde_json::to_value(t).map_err(|e| Issue::new(e.to_string()))
            }
            K::CommitTemplates => {
                let items = zod::array(v, 100)?;
                zod::each(items, CommitTemplate::check)?;
                Ok(v.clone())
            }
            K::CommitDefaultTemplateId => {
                if v.is_null() {
                    return Ok(Value::Null);
                }
                zod::string_len(v, 0, 63).map(|_| v.clone())
            }
            K::NotificationsMinSeverity => {
                zod::one_of(v, &["info", "success", "warning", "error"]).map(|_| v.clone())
            }
            K::NotificationsRoutes => {
                let map = zod::object(v)?;
                let routes = ["toast", "desktop", "both", "none"];
                for field in ["info", "success", "warning", "error"] {
                    zod::one_of(zod::required(map, field)?, &routes).map_err(|e| e.at(field))?;
                }
                zod::strict(map, &["info", "success", "warning", "error"])?;
                Ok(v.clone())
            }
            K::NotificationsDedupeWindowMs => zod::int(v, 0, 3_600_000).map(|_| v.clone()),
            K::AnalysisEnabled | K::AnalysisAllowFallback | K::AnalysisAlwaysConfirm => {
                zod::boolean(v).map(|_| v.clone())
            }
            K::AnalysisModel => {
                let s = zod::string(v)?;
                if is_model_id(s) {
                    Ok(v.clone())
                } else {
                    Err(Issue::new(
                        "a model id: 3 to 64 lower-case letters, digits, '.' and '-'",
                    ))
                }
            }
            K::AnalysisEffort => {
                zod::one_of(v, &["low", "medium", "high", "xhigh", "max"]).map(|_| v.clone())
            }
            K::AnalysisBackend => zod::one_of(v, &ANALYSIS_BACKENDS).map(|_| v.clone()),
            K::AnalysisMaxInputTokens => zod::int(v, 10_000, 900_000).map(|_| v.clone()),
            K::AnalysisConfirmAboveUsd => zod::number(v, 0.0, 100.0).map(|_| v.clone()),
            K::NotificationsMutedSources => {
                let items = zod::array(v, 200)?;
                zod::each(items, |item| zod::string_len(item, 1, 100).map(|_| ()))?;
                Ok(v.clone())
            }
        }
    }
}

/// The brushes `ui.imagination` keeps presets for.
pub(crate) const IMAGINATION_BRUSHES: [&str; 5] = ["pencil", "ink", "marker", "airbrush", "eraser"];

/// Checks `ui.imagination` (Rust addition): an object with an optional `pressure`
/// (`firmness` 0 to 1, `min` 0 to 0.9, `top` 0.3 to 1: the pen pressure that counts as full
/// pressure, missing in settings saved before it existed, which read as 1), `puck` (a
/// boolean), `puck_at` (where the puck sits:
/// `x` and `y` fractions 0 to 1 of the room it has over the canvas) and `brushes` (by brush name:
/// `size` 0.5 to 500, `opacity` and `smoothing` 0 to 1, `pressure` `size`, `opacity` or
/// `both`, `tilt`, `taper` and `classic_smoothing` booleans; `classic_smoothing`, the
/// stabilizer of before the averaging one, is missing in settings saved before it existed,
/// which read as off; `taper_length`, how long the tapered ends are in brush sizes, 1 to 8,
/// is missing in settings saved before it existed, which read as 2.5). Keys it does not know are kept, so a newer Gitaverse's settings survive an older one.
fn imagination(v: &Value) -> Check<()> {
    let map = zod::object(v)?;
    if let Some(p) = map.get("pressure") {
        let p = zod::object(p).map_err(|e| e.at("pressure"))?;
        for (field, min, max) in [("firmness", 0.0, 1.0), ("min", 0.0, 0.9), ("top", 0.3, 1.0)] {
            if let Some(n) = p.get(field) {
                zod::number(n, min, max).map_err(|e| e.at(field).at("pressure"))?;
            }
        }
    }
    if let Some(puck) = map.get("puck") {
        zod::boolean(puck).map_err(|e| e.at("puck"))?;
    }
    if let Some(at) = map.get("puck_at") {
        let at = zod::object(at).map_err(|e| e.at("puck_at"))?;
        for field in ["x", "y"] {
            if let Some(n) = at.get(field) {
                zod::number(n, 0.0, 1.0).map_err(|e| e.at(field).at("puck_at"))?;
            }
        }
    }
    if let Some(brushes) = map.get("brushes") {
        let brushes = zod::object(brushes).map_err(|e| e.at("brushes"))?;
        for (name, b) in brushes {
            let at = |e: Issue| e.at(name.as_str()).at("brushes");
            if !IMAGINATION_BRUSHES.contains(&name.as_str()) {
                return Err(at(Issue::new("unknown brush")));
            }
            let b = zod::object(b).map_err(at)?;
            for (field, min, max) in [
                ("size", 0.5, 500.0),
                ("opacity", 0.0, 1.0),
                ("smoothing", 0.0, 1.0),
                ("taper_length", 1.0, 8.0),
            ] {
                if let Some(n) = b.get(field) {
                    zod::number(n, min, max).map_err(|e| at(e.at(field)))?;
                }
            }
            if let Some(d) = b.get("pressure") {
                zod::one_of(d, &["size", "opacity", "both"]).map_err(|e| at(e.at("pressure")))?;
            }
            for field in ["tilt", "taper", "classic_smoothing"] {
                if let Some(t) = b.get(field) {
                    zod::boolean(t).map_err(|e| at(e.at(field)))?;
                }
            }
        }
    }
    Ok(())
}

/// A setting with its value type, for typed reads and writes (TS `SettingValue<K>`). The
/// constants are in [`setting`].
pub struct Setting<T> {
    key: SettingKey,
    marker: PhantomData<fn() -> T>,
}

impl<T> Setting<T> {
    const fn new(key: SettingKey) -> Self {
        Self {
            key,
            marker: PhantomData,
        }
    }

    /// The key.
    pub const fn key(&self) -> SettingKey {
        self.key
    }
}

impl<T> Clone for Setting<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Setting<T> {}

impl<T> std::fmt::Debug for Setting<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Setting").field(&self.key.as_str()).finish()
    }
}

impl<T: DeserializeOwned + Default> Setting<T> {
    /// The typed default.
    pub fn default_value(&self) -> T {
        decode(self.key, &self.key.definition().default_value)
    }
}

/// Decodes a stored (validated) value. A value the catalogue did not produce is a defect: it
/// is logged and the default is used (every default decodes; a unit test checks each key).
pub(crate) fn decode<T: DeserializeOwned + Default>(key: SettingKey, value: &Value) -> T {
    match serde_json::from_value(value.clone()) {
        Ok(v) => v,
        Err(error) => {
            debug_assert!(false, "setting {key} holds an undecodable value: {error}");
            tracing::error!(
                module = "settings",
                key = key.as_str(),
                "setting value does not match its type"
            );
            serde_json::from_value(key.definition().default_value).unwrap_or_default()
        }
    }
}

/// The typed settings (TS `settingDefinitions` keys with their value types).
pub mod setting {
    use super::{
        CommitTemplate, DiffLayer, LocaleDateFormat, LocaleTimeFormat, LocaleTimeZone,
        NotificationPosition, NotificationRoutes, NotificationSeverity, Setting, SettingKey,
        ToolSelection, UiAvatarStyle,
    };

    /// `ui.theme` (default `dark`, profile).
    pub const UI_THEME: Setting<String> = Setting::new(SettingKey::UiTheme);
    /// `ui.themeSync` (default `false`, profile).
    pub const UI_THEME_SYNC: Setting<bool> = Setting::new(SettingKey::UiThemeSync);
    /// `ui.showMergedWork` (default `false`, profile).
    pub const UI_SHOW_MERGED_WORK: Setting<bool> = Setting::new(SettingKey::UiShowMergedWork);
    /// `ui.diffLayers` (default empty: the built-in layers; profile and repo).
    pub const UI_DIFF_LAYERS: Setting<Vec<DiffLayer>> = Setting::new(SettingKey::UiDiffLayers);
    /// `ui.diffTestsNested` (default `true`, profile).
    pub const UI_DIFF_TESTS_NESTED: Setting<bool> = Setting::new(SettingKey::UiDiffTestsNested);
    /// `ui.themeLight` (default `light`, profile).
    pub const UI_THEME_LIGHT: Setting<String> = Setting::new(SettingKey::UiThemeLight);
    /// `ui.themeDark` (default `dark`, profile).
    pub const UI_THEME_DARK: Setting<String> = Setting::new(SettingKey::UiThemeDark);
    /// `ui.avatars` (default `avatars`, profile).
    pub const UI_AVATARS: Setting<UiAvatarStyle> = Setting::new(SettingKey::UiAvatars);
    /// `ui.notificationPosition` (default `bottom-right`, profile).
    pub const UI_NOTIFICATION_POSITION: Setting<NotificationPosition> =
        Setting::new(SettingKey::UiNotificationPosition);
    /// `ui.hiddenPanels` (default empty, profile).
    pub const UI_HIDDEN_PANELS: Setting<Vec<String>> = Setting::new(SettingKey::UiHiddenPanels);
    /// `locale.language` (default `system`, profile).
    pub const LOCALE_LANGUAGE: Setting<String> = Setting::new(SettingKey::LocaleLanguage);
    /// `locale.dateFormat` (default `locale`, profile).
    pub const LOCALE_DATE_FORMAT: Setting<LocaleDateFormat> =
        Setting::new(SettingKey::LocaleDateFormat);
    /// `locale.timeFormat` (default `locale`, profile).
    pub const LOCALE_TIME_FORMAT: Setting<LocaleTimeFormat> =
        Setting::new(SettingKey::LocaleTimeFormat);
    /// `locale.timeZone` (default `local`, profile).
    pub const LOCALE_TIME_ZONE: Setting<LocaleTimeZone> = Setting::new(SettingKey::LocaleTimeZone);
    /// `tools.diff` (default `auto`, profile and repo).
    pub const TOOLS_DIFF: Setting<ToolSelection> = Setting::new(SettingKey::ToolsDiff);
    /// `tools.merge` (default `auto`, profile and repo).
    pub const TOOLS_MERGE: Setting<ToolSelection> = Setting::new(SettingKey::ToolsMerge);
    /// `tools.editor` (default `auto`, profile and repo).
    pub const TOOLS_EDITOR: Setting<ToolSelection> = Setting::new(SettingKey::ToolsEditor);
    /// `tools.terminal` (default `auto`, profile and repo).
    pub const TOOLS_TERMINAL: Setting<ToolSelection> = Setting::new(SettingKey::ToolsTerminal);
    /// `tools.fileManager` (default `auto`, profile and repo).
    pub const TOOLS_FILE_MANAGER: Setting<ToolSelection> =
        Setting::new(SettingKey::ToolsFileManager);
    /// `commit.templates` (default empty, repo).
    pub const COMMIT_TEMPLATES: Setting<Vec<CommitTemplate>> =
        Setting::new(SettingKey::CommitTemplates);
    /// `commit.defaultTemplateId` (default `null`, repo).
    pub const COMMIT_DEFAULT_TEMPLATE_ID: Setting<Option<String>> =
        Setting::new(SettingKey::CommitDefaultTemplateId);
    /// `notifications.enabled` (default `true`, profile).
    pub const NOTIFICATIONS_ENABLED: Setting<bool> = Setting::new(SettingKey::NotificationsEnabled);
    /// `notifications.minSeverity` (default `info`, profile).
    pub const NOTIFICATIONS_MIN_SEVERITY: Setting<NotificationSeverity> =
        Setting::new(SettingKey::NotificationsMinSeverity);
    /// `notifications.routes` (default toast, toast, toast, both; profile).
    pub const NOTIFICATIONS_ROUTES: Setting<NotificationRoutes> =
        Setting::new(SettingKey::NotificationsRoutes);
    /// `notifications.dedupeWindowMs` (default 5000, 0 to 3 600 000, profile).
    pub const NOTIFICATIONS_DEDUPE_WINDOW_MS: Setting<u64> =
        Setting::new(SettingKey::NotificationsDedupeWindowMs);
    /// `notifications.mutedSources` (default empty, profile).
    pub const NOTIFICATIONS_MUTED_SOURCES: Setting<Vec<String>> =
        Setting::new(SettingKey::NotificationsMutedSources);
    /// `analysis.enabled` (default `true`, profile and repo).
    pub const ANALYSIS_ENABLED: Setting<bool> = Setting::new(SettingKey::AnalysisEnabled);
    /// `analysis.backend` (default `claude-code`, profile).
    pub const ANALYSIS_BACKEND: Setting<String> = Setting::new(SettingKey::AnalysisBackend);
    /// `analysis.model` (default `claude-opus-5-5`, profile).
    pub const ANALYSIS_MODEL: Setting<String> = Setting::new(SettingKey::AnalysisModel);
    /// `analysis.effort` (default `medium`, profile).
    pub const ANALYSIS_EFFORT: Setting<String> = Setting::new(SettingKey::AnalysisEffort);
    /// `analysis.maxInputTokens` (default 150 000, 10 000 to 900 000, profile).
    pub const ANALYSIS_MAX_INPUT_TOKENS: Setting<u64> =
        Setting::new(SettingKey::AnalysisMaxInputTokens);
    /// `analysis.allowFallback` (default `true`, profile).
    pub const ANALYSIS_ALLOW_FALLBACK: Setting<bool> =
        Setting::new(SettingKey::AnalysisAllowFallback);
    /// `analysis.alwaysConfirm` (default `false`, profile).
    pub const ANALYSIS_ALWAYS_CONFIRM: Setting<bool> =
        Setting::new(SettingKey::AnalysisAlwaysConfirm);
    /// `analysis.confirmAboveUsd` (default 0.50, 0 to 100, profile).
    pub const ANALYSIS_CONFIRM_ABOVE_USD: Setting<f64> =
        Setting::new(SettingKey::AnalysisConfirmAboveUsd);
}

/// Where a setting's effective value came from (TS `SettingOrigin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingOrigin {
    /// The catalogue default.
    Default,
    /// The app scope.
    App,
    /// The active profile.
    Profile,
    /// The repository's overrides.
    Repo,
}

/// A scope settings can be written to (the TS `'app' | 'profile' | 'repo'` of
/// `validateValues`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingScope {
    /// `app`.
    App,
    /// `profile`.
    Profile,
    /// `repo`.
    Repo,
}

impl SettingScope {
    /// The TS name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Profile => "profile",
            Self::Repo => "repo",
        }
    }
}

/// One validation finding of a settings document (TS `SettingsIssue`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsIssue {
    /// The key (`""` for the whole record).
    pub key: String,
    /// What is wrong.
    pub reason: String,
}

/// A settings values record: the sparse overrides of one scope, keyed by dotted key (TS
/// `SettingValues`).
pub type SettingValues = Map<String, Value>;

/// Validated overrides of a scope plus what was rejected (TS `SettingsValidation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsValidation {
    /// The valid values, parsed.
    pub values: SettingValues,
    /// The rejected entries.
    pub issues: Vec<SettingsIssue>,
}

/// Validates a values record against the catalogue. Unknown keys and invalid values are
/// reported and left out; `scope` additionally rejects keys that may not be set there. Parsed
/// (defaulted) values are returned.
pub fn validate_values(raw: &Value, scope: SettingScope) -> SettingsValidation {
    let mut issues = Vec::new();
    let mut values = SettingValues::new();
    let Some(map) = raw.as_object() else {
        return SettingsValidation {
            values,
            issues: vec![SettingsIssue {
                key: String::new(),
                reason: "values must be an object".to_owned(),
            }],
        };
    };
    for (key, value) in map {
        let Some(k) = SettingKey::parse(key) else {
            issues.push(SettingsIssue {
                key: key.clone(),
                reason: "unknown setting".to_owned(),
            });
            continue;
        };
        let d = k.definition();
        if (scope == SettingScope::Profile && !d.profile)
            || (scope == SettingScope::Repo && !d.repo)
        {
            issues.push(SettingsIssue {
                key: key.clone(),
                reason: format!("not allowed in the {} scope", scope.as_str()),
            });
            continue;
        }
        match d.parse(value) {
            Ok(v) => {
                values.insert(key.clone(), v);
            }
            Err(issue) => issues.push(SettingsIssue {
                key: key.clone(),
                reason: issue.message,
            }),
        }
    }
    SettingsValidation { values, issues }
}

/// Strict form of [`validate_values`].
///
/// # Errors
///
/// `InvalidArgument` (`error.settings.invalid-values`) listing every issue in the `issues`
/// detail (objects with `key` and `reason`).
pub fn validate_values_strict(raw: &Value, scope: SettingScope) -> Result<SettingValues> {
    let r = validate_values(raw, scope);
    let Some(first) = r.issues.first() else {
        return Ok(r.values);
    };
    let issues: Vec<DetailValue> = r
        .issues
        .iter()
        .map(|i| {
            DetailValue::Map(
                [
                    ("key".to_owned(), DetailValue::from(i.key.as_str())),
                    ("reason".to_owned(), DetailValue::from(i.reason.as_str())),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    Err(invalid(
        Message::new(
            "error.settings.invalid-values",
            "The settings are not valid ({count} problems); first: {key}: {reason}",
        )
        .with_param("count", r.issues.len())
        .with_param("key", first.key.as_str())
        .with_param("reason", first.reason.as_str()),
    )
    .with_detail("issues", DetailValue::List(issues)))
}

/// `InvalidArgument` `error.settings.invalid-value` for `key`.
pub(crate) fn invalid_value(key: &str, reason: &str) -> AppError {
    invalid(
        Message::new(
            "error.settings.invalid-value",
            "The value of {key} is not valid: {reason}",
        )
        .with_param("key", key)
        .with_param("reason", reason),
    )
}

/// The stored shape of the app and profile settings documents (TS `settingsDocumentSchema`,
/// `SettingsDocument`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsDocument {
    /// At least 1.
    pub schema_version: u64,
    /// The sparse values (unknown keys kept for forward compatibility).
    pub values: SettingValues,
}

impl SettingsDocument {
    /// The first rule beyond structure that the document breaks.
    pub(crate) fn issue(&self) -> Option<String> {
        (self.schema_version < 1)
            .then(|| "schemaVersion: Number must be greater than or equal to 1".to_owned())
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
