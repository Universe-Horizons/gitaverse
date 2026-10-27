//! `SettingsService`: typed, layered settings plus keybindings and custom themes, persisted as
//! versioned documents (Repository + Memento: documents are copied aside when corrupt). Port of
//! `settings/settings-service.ts`.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_app_appstate::path_key;
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, EventBus, Message, Result,
};
use gitaverse_ports::{ClockPort, DocumentStorePort, Platform};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::doc_slot::{DocumentSlot, Pending, SlotDoc, SlotOptions, lock};
use crate::errors::{fail, invalid, js_prefix, js_trim};
use crate::jsonc::parse_jsonc;
use crate::keybindings::{
    Keybinding, KeybindingResolution, default_keybindings, resolve_keybindings,
    validate_user_keybindings,
};
use crate::model::{
    SETTINGS_SCHEMA_VERSION, Setting, SettingKey, SettingOrigin, SettingScope, SettingValues,
    SettingsDocument, decode, invalid_value, setting, validate_values, validate_values_strict,
};
use crate::themes::{
    BUILTIN_THEME_IDS, BuiltinThemeId, CustomTheme, MAX_CUSTOM_THEMES, ResolvedTheme,
    SystemColourScheme, ThemeChoice, builtin_theme, choose_theme_id, is_builtin_theme_id,
    parse_theme_file, reserved_theme, resolve_theme,
};

/// Maximum repositories with their own settings (oldest dropped).
pub const REPO_SETTINGS_CAP: usize = 1000;

/// Document names in the store (TS `settingsDocumentNames`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsDocumentNames {
    /// `settings/app`.
    pub app: &'static str,
    /// `settings/repos`.
    pub repos: &'static str,
    /// `settings/keybindings`.
    pub keybindings: &'static str,
    /// `settings/themes`.
    pub themes: &'static str,
}

/// The names of the settings documents.
pub const SETTINGS_DOCUMENT_NAMES: SettingsDocumentNames = SettingsDocumentNames {
    app: "settings/app",
    repos: "settings/repos",
    keybindings: "settings/keybindings",
    themes: "settings/themes",
};

/// The part of the configuration a change touched (TS `SettingsChangeScope`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SettingsChangeScope {
    /// `app`.
    App,
    /// `repo`.
    Repo,
    /// `profile`.
    Profile,
    /// `keybindings`.
    Keybindings,
    /// `themes`.
    Themes,
}

/// Events of [`SettingsService`] (TS `SettingsEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsEvent {
    /// `settings.changed`: fired after every change, local or external.
    Changed {
        /// What changed.
        scope: SettingsChangeScope,
        /// The changed keys; empty when not key-addressed.
        keys: Vec<String>,
        /// The repository, for `repo` changes.
        repo: Option<String>,
    },
}

impl SettingsEvent {
    /// The TypeScript event name (`settings.changed`).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Changed { .. } => "settings.changed",
        }
    }
}

/// Ids of the commands the host knows.
pub type KnownCommands = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Dependencies of [`SettingsService`] (TS `SettingsServiceDeps`; logging goes through
/// `tracing`).
#[derive(Clone)]
pub struct SettingsServiceDeps {
    /// Where the documents live.
    pub store: Arc<dyn DocumentStorePort>,
    /// Timestamps of quarantined documents.
    pub clock: Arc<dyn ClockPort>,
    /// Used to resolve `mod` in keybindings.
    pub platform: Platform,
    /// Ids of the commands the host knows, to flag unknown ones in the user keybindings.
    pub known_commands: Option<KnownCommands>,
}

impl std::fmt::Debug for SettingsServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsServiceDeps")
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

/// Options of reads (TS `SettingsReadOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsReadOptions {
    /// Repository path whose overrides apply.
    pub repo: Option<String>,
}

impl SettingsReadOptions {
    /// Reads with the overrides of `repo`.
    pub fn repo(repo: impl Into<String>) -> Self {
        Self {
            repo: Some(repo.into()),
        }
    }
}

/// Options of writes (TS `SettingsWriteOptions`: `CallOptions` plus `repo`). `repo` writes into
/// that repository's overrides instead of the app scope.
#[derive(Debug, Clone, Default)]
pub struct SettingsWriteOptions {
    /// The repository whose overrides are written.
    pub repo: Option<String>,
    /// Cancellation and the other call options.
    pub call: CallOptions,
}

impl SettingsWriteOptions {
    /// Writes into the overrides of `repo`.
    pub fn repo(repo: impl Into<String>) -> Self {
        Self {
            repo: Some(repo.into()),
            call: CallOptions::default(),
        }
    }

    /// Writes into the app scope with `call`.
    pub fn with_call(call: CallOptions) -> Self {
        Self { repo: None, call }
    }
}

/// A value and where it came from (TS `ResolvedSetting`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedSetting<T> {
    /// The effective value.
    pub value: T,
    /// The scope it comes from.
    pub origin: SettingOrigin,
}

/// One entry of [`SettingsThemes::list`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSummary {
    /// Theme id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Built-in or custom.
    pub builtin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RepoEntry {
    key: String,
    values: SettingValues,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReposDocument {
    schema_version: u64,
    repos: Vec<RepoEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeybindingsDocument {
    schema_version: u64,
    bindings: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThemesDocument {
    schema_version: u64,
    themes: Vec<Value>,
}

fn version_issue(v: u64) -> Option<String> {
    (v < 1).then(|| "schemaVersion: Number must be greater than or equal to 1".to_owned())
}

fn max_issue(field: &str, len: usize, max: usize) -> Option<String> {
    (len > max).then(|| format!("{field}: Array must contain at most {max} element(s)"))
}

impl SlotDoc for SettingsDocument {
    fn issue(&self) -> Option<String> {
        SettingsDocument::issue(self)
    }
}

impl SlotDoc for ReposDocument {
    fn issue(&self) -> Option<String> {
        version_issue(self.schema_version)
            .or_else(|| max_issue("repos", self.repos.len(), REPO_SETTINGS_CAP + 100))
            .or_else(|| {
                self.repos.iter().find_map(|r| {
                    crate::zod::check_len(&r.key, 1, 4096)
                        .err()
                        .map(|i| format!("repos.key: {}", i.message))
                })
            })
    }
}

impl SlotDoc for KeybindingsDocument {
    fn issue(&self) -> Option<String> {
        version_issue(self.schema_version)
            .or_else(|| max_issue("bindings", self.bindings.len(), 5000))
    }
}

impl SlotDoc for ThemesDocument {
    fn issue(&self) -> Option<String> {
        version_issue(self.schema_version)
            .or_else(|| max_issue("themes", self.themes.len(), MAX_CUSTOM_THEMES + 50))
    }
}

const APP: usize = 0;
const REPOS: usize = 1;
const KEYS: usize = 2;
const THEMES: usize = 3;

#[derive(Default)]
struct State {
    app_values: SettingValues,
    repo_values: HashMap<String, SettingValues>,
    profile_values: SettingValues,
    custom_themes: Vec<CustomTheme>,
    resolution: Option<KeybindingResolution>,
    /// Bumped whenever the keybindings change, so a resolution computed from older bindings is
    /// not cached.
    keys_generation: u64,
}

/// Layered settings (default < app < profile < repo), keybindings and custom themes (TS
/// `SettingsService`). Reads are synchronous (state is loaded by [`load`](Self::load)); writes
/// are validated against the catalogue and persisted before the in-memory state changes.
///
/// External changes of the documents (another process, a hand-edited keybindings file) are
/// reloaded by [`run`](Self::run), which the host spawns after `load`, or step by step by
/// [`reload_pending`](Self::reload_pending).
pub struct SettingsService {
    events: EventBus<SettingsEvent>,
    platform: Platform,
    known_commands: Option<KnownCommands>,
    app: DocumentSlot<SettingsDocument>,
    repos: DocumentSlot<ReposDocument>,
    keys: DocumentSlot<KeybindingsDocument>,
    themes: DocumentSlot<ThemesDocument>,
    state: Mutex<State>,
    pending: Arc<Pending>,
    disposed: AtomicBool,
}

impl std::fmt::Debug for SettingsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsService")
            .field("platform", &self.platform)
            .field("disposed", &self.disposed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

fn changed_keys(a: &SettingValues, b: &SettingValues) -> Vec<String> {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

fn id_of(raw: &Value) -> Option<String> {
    raw.as_object()?
        .get("id")?
        .as_str()
        .map(|s| js_prefix(s, 64).to_owned())
}

fn slot<T: SlotDoc>(
    deps: &SettingsServiceDeps,
    name: &'static str,
    label: &'static str,
    empty: fn() -> T,
) -> DocumentSlot<T> {
    DocumentSlot::new(SlotOptions {
        store: Arc::clone(&deps.store),
        clock: Arc::clone(&deps.clock),
        name,
        label,
        empty,
        current_version: SETTINGS_SCHEMA_VERSION,
    })
}

async fn load_slot<T: SlotDoc>(
    slot: &DocumentSlot<T>,
    opts: &CallOptions,
    problem: &mut Option<AppError>,
) -> Result<()> {
    opts.cancel.check()?;
    match slot.load(opts).await {
        Ok(_) => Ok(()),
        Err(e) if matches!(e.code(), ErrorCode::ParseError | ErrorCode::Unsupported) => {
            problem.get_or_insert(e);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

impl SettingsService {
    /// A service over `deps.store`; nothing is read until [`load`](Self::load).
    pub fn new(deps: SettingsServiceDeps) -> Self {
        let names = SETTINGS_DOCUMENT_NAMES;
        Self {
            events: EventBus::new(),
            platform: deps.platform,
            app: slot(&deps, names.app, "settings", || SettingsDocument {
                schema_version: SETTINGS_SCHEMA_VERSION,
                values: SettingValues::new(),
            }),
            repos: slot(&deps, names.repos, "repository settings", || {
                ReposDocument {
                    schema_version: SETTINGS_SCHEMA_VERSION,
                    repos: Vec::new(),
                }
            }),
            keys: slot(&deps, names.keybindings, "keybindings", || {
                KeybindingsDocument {
                    schema_version: SETTINGS_SCHEMA_VERSION,
                    bindings: Vec::new(),
                }
            }),
            themes: slot(&deps, names.themes, "themes", || ThemesDocument {
                schema_version: SETTINGS_SCHEMA_VERSION,
                themes: Vec::new(),
            }),
            state: Mutex::new(State::default()),
            pending: Arc::default(),
            disposed: AtomicBool::new(false),
            known_commands: deps.known_commands,
        }
    }

    /// The change events: [`SettingsEvent::Changed`] fires after every change.
    pub fn events(&self) -> &EventBus<SettingsEvent> {
        &self.events
    }

    /// Reads every document and starts watching the store for external changes (for instance
    /// a hand-edited keybindings file: live reload, see [`run`](Self::run)).
    ///
    /// # Errors
    ///
    /// `Cancelled`, `Io`, or the first `ParseError` / `Unsupported` of an unusable document
    /// (the others are loaded and the service works with defaults for that one).
    pub async fn load(&self, opts: &CallOptions) -> Result<()> {
        let mut problem = None;
        load_slot(&self.app, opts, &mut problem).await?;
        load_slot(&self.repos, opts, &mut problem).await?;
        load_slot(&self.keys, opts, &mut problem).await?;
        load_slot(&self.themes, opts, &mut problem).await?;
        self.refresh_app();
        self.refresh_repos();
        self.after_keybindings(false);
        self.after_themes(false);
        self.start_watching();
        for scope in [
            SettingsChangeScope::App,
            SettingsChangeScope::Keybindings,
            SettingsChangeScope::Themes,
        ] {
            self.emit(scope, Vec::new(), None);
        }
        problem.map_or(Ok(()), Err)
    }

    /// Stops watching, ends [`run`](Self::run) and drops listeners. Idempotent.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        self.app.dispose();
        self.repos.dispose();
        self.keys.dispose();
        self.themes.dispose();
        self.pending.close();
        self.events.clear();
    }

    /// Reloads the documents whose store copies changed, whenever the store reports a change,
    /// until `cancel` fires or the service is disposed. The host spawns this future after
    /// [`load`](Self::load) (TS reloaded inside the watch callback).
    pub async fn run(&self, cancel: CancellationToken) {
        while self.pending.wait_until(&cancel).await {
            if self.disposed.load(Ordering::SeqCst) {
                return;
            }
            self.reload_pending().await;
        }
    }

    /// Reloads every document the store reported as changed since the last reload (one step
    /// of [`run`](Self::run)) and emits `settings.changed` for each one whose state changed. A
    /// failed reload is logged (`settings reload failed`) and treated as a change.
    pub async fn reload_pending(&self) {
        while let Some(id) = self.pending.next() {
            match id {
                APP => {
                    if self.reloaded(&self.app, "app").await {
                        self.refresh_app();
                        self.emit(SettingsChangeScope::App, Vec::new(), None);
                    }
                }
                REPOS => {
                    if self.reloaded(&self.repos, "repo").await {
                        self.refresh_repos();
                        self.emit(SettingsChangeScope::Repo, Vec::new(), None);
                    }
                }
                KEYS => {
                    if self.reloaded(&self.keys, "keybindings").await {
                        self.after_keybindings(true);
                    }
                }
                _ => {
                    if self.reloaded(&self.themes, "themes").await {
                        self.after_themes(true);
                    }
                }
            }
        }
    }

    async fn reloaded<T: SlotDoc>(&self, slot: &DocumentSlot<T>, scope: &str) -> bool {
        match slot.reload().await {
            None => false,
            Some(Ok(changed)) => changed,
            Some(Err(e)) => {
                tracing::warn!(
                    module = "settings",
                    scope,
                    code = e.code().as_str(),
                    "settings reload failed"
                );
                true
            }
        }
    }

    /// The effective value of a setting (default < app < profile < repo).
    pub fn get<T: DeserializeOwned + Default>(
        &self,
        s: Setting<T>,
        opts: &SettingsReadOptions,
    ) -> T {
        self.get_resolved(s, opts).value
    }

    /// The effective value and the scope it comes from.
    pub fn get_resolved<T: DeserializeOwned + Default>(
        &self,
        s: Setting<T>,
        opts: &SettingsReadOptions,
    ) -> ResolvedSetting<T> {
        let r = self.get_resolved_value(s.key(), opts);
        ResolvedSetting {
            value: decode(s.key(), &r.value),
            origin: r.origin,
        }
    }

    /// The effective value of `key` as JSON and the scope it comes from (for untyped callers
    /// such as the API).
    pub fn get_resolved_value(
        &self,
        key: SettingKey,
        opts: &SettingsReadOptions,
    ) -> ResolvedSetting<Value> {
        let d = key.definition();
        let name = key.as_str();
        let repo_key = opts.repo.as_deref().map(path_key);
        let s = lock(&self.state);
        let found = [
            (
                SettingOrigin::Repo,
                d.repo,
                repo_key.as_ref().and_then(|k| s.repo_values.get(k)),
            ),
            (SettingOrigin::Profile, d.profile, Some(&s.profile_values)),
            (SettingOrigin::App, true, Some(&s.app_values)),
        ]
        .into_iter()
        .find_map(|(origin, allowed, values)| {
            let value = values.filter(|_| allowed)?.get(name)?;
            Some(ResolvedSetting {
                value: value.clone(),
                origin,
            })
        });
        found.unwrap_or(ResolvedSetting {
            value: d.default_value,
            origin: SettingOrigin::Default,
        })
    }

    /// Stores `value` for a setting in the app scope, or in the repository's overrides when
    /// `opts.repo` is given (only for settings that allow it).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid value, a setting not allowed in the scope or a blank
    /// repository; `Cancelled`; `ParseError` / `Unsupported` while the stored document is
    /// unusable; `Stale` after repeated races; the store's write errors.
    pub async fn set<T: Serialize>(
        &self,
        s: Setting<T>,
        value: &T,
        opts: &SettingsWriteOptions,
    ) -> Result<()> {
        let value = serde_json::to_value(value)
            .map_err(|e| invalid_value(s.key().as_str(), &e.to_string()))?;
        self.set_by_key(s.key().as_str(), &value, opts).await
    }

    /// Like [`set`](Self::set) for untyped input (API requests): the key and value are
    /// validated at run time.
    ///
    /// # Errors
    ///
    /// As [`set`](Self::set), plus `InvalidArgument` (`error.settings.unknown-key`) for an
    /// unknown key.
    pub async fn set_by_key(
        &self,
        key: &str,
        value: &Value,
        opts: &SettingsWriteOptions,
    ) -> Result<()> {
        let Some(k) = SettingKey::parse(key) else {
            return Err(invalid(
                Message::new("error.settings.unknown-key", "Unknown setting {key}.")
                    .with_param("key", js_prefix(key, 100)),
            ));
        };
        let d = k.definition();
        if opts.repo.is_some() && !d.repo {
            return Err(invalid(
                Message::new(
                    "error.settings.scope",
                    "The setting {key} cannot be set per repository.",
                )
                .with_param("key", key),
            ));
        }
        let data = d
            .parse(value)
            .map_err(|issue| invalid_value(key, &issue.message))?;
        let name = k.as_str();
        self.write_values(
            opts,
            |values| {
                let mut next = values.clone();
                next.insert(name.to_owned(), data.clone());
                next
            },
            name,
        )
        .await
    }

    /// Removes the override of `key` in the scope (the next scope or the default applies
    /// again).
    ///
    /// # Errors
    ///
    /// As [`set`](Self::set), without the value checks.
    pub async fn reset(&self, key: SettingKey, opts: &SettingsWriteOptions) -> Result<()> {
        let name = key.as_str();
        self.write_values(
            opts,
            |values| {
                let mut next = values.clone();
                next.remove(name);
                next
            },
            name,
        )
        .await
    }

    /// Checks a settings document (for import or hand edits) without applying it.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.invalid-document` for a malformed document,
    /// `error.settings.invalid-values` listing the invalid or unknown keys in the `issues`
    /// detail), `Unsupported` for a newer `schemaVersion`.
    pub fn validate(&self, doc: &Value) -> Result<SettingsDocument> {
        let shape = DocumentSlot::<SettingsDocument>::parse(doc).map_err(|reason| {
            invalid(
                Message::new(
                    "error.settings.invalid-document",
                    "The settings document is not valid: {reason}",
                )
                .with_param("reason", reason),
            )
        })?;
        if shape.schema_version > SETTINGS_SCHEMA_VERSION {
            return Err(fail(
                ErrorCode::Unsupported,
                Message::new(
                    "error.settings.newer-document",
                    "The saved {label} was written by a newer version of the application.",
                )
                .with_param("label", "settings"),
            ));
        }
        let values = validate_values_strict(&Value::Object(shape.values), SettingScope::App)?;
        Ok(SettingsDocument {
            schema_version: SETTINGS_SCHEMA_VERSION,
            values,
        })
    }

    /// Replaces the overrides coming from the active profile (called by `ProfileService`).
    /// Invalid and out-of-scope entries are dropped and logged.
    pub fn set_profile_layer(&self, values: &SettingValues) {
        let checked = validate_values(&Value::Object(values.clone()), SettingScope::Profile);
        if !checked.issues.is_empty() {
            let keys: Vec<&str> = checked.issues.iter().map(|i| i.key.as_str()).collect();
            tracing::warn!(
                module = "settings",
                keys = ?keys,
                "profile preferences contain invalid entries"
            );
        }
        let keys = {
            let mut s = lock(&self.state);
            let keys = changed_keys(&s.profile_values, &checked.values);
            s.profile_values = checked.values;
            keys
        };
        if !keys.is_empty() {
            self.emit(SettingsChangeScope::Profile, keys, None);
        }
    }

    /// Keybindings as data (F-135, F-138), TS `settings.keybindings`.
    pub fn keybindings(&self) -> SettingsKeybindings<'_> {
        SettingsKeybindings { service: self }
    }

    /// Built-in and custom themes (F-136, F-139, F-140), TS `settings.themes`.
    pub fn themes(&self) -> SettingsThemes<'_> {
        SettingsThemes { service: self }
    }

    async fn write_values(
        &self,
        opts: &SettingsWriteOptions,
        change: impl Fn(&SettingValues) -> SettingValues + Send + Sync,
        key: &str,
    ) -> Result<()> {
        let Some(repo) = &opts.repo else {
            let changed = self
                .app
                .update(
                    |doc| {
                        Ok(SettingsDocument {
                            schema_version: doc.schema_version,
                            values: change(&doc.values),
                        })
                    },
                    &opts.call,
                )
                .await?;
            if changed {
                self.refresh_app();
                self.emit(SettingsChangeScope::App, vec![key.to_owned()], None);
            }
            return Ok(());
        };
        let repo = js_trim(repo);
        if repo.is_empty() {
            return Err(invalid(Message::new(
                "error.settings.repo",
                "A repository path must not be empty.",
            )));
        }
        let rk = path_key(repo);
        let changed = self
            .repos
            .update(
                |doc| {
                    let existing = doc
                        .repos
                        .iter()
                        .find(|x| x.key == rk)
                        .map(|x| x.values.clone())
                        .unwrap_or_default();
                    let next = change(&existing);
                    let mut repos: Vec<RepoEntry> =
                        doc.repos.iter().filter(|x| x.key != rk).cloned().collect();
                    if !next.is_empty() {
                        repos.push(RepoEntry {
                            key: rk.clone(),
                            values: next,
                        });
                    }
                    let excess = repos.len().saturating_sub(REPO_SETTINGS_CAP);
                    repos.drain(..excess);
                    Ok(ReposDocument {
                        schema_version: doc.schema_version,
                        repos,
                    })
                },
                &opts.call,
            )
            .await?;
        if changed {
            self.refresh_repos();
            self.emit(
                SettingsChangeScope::Repo,
                vec![key.to_owned()],
                Some(repo.to_owned()),
            );
        }
        Ok(())
    }

    fn emit(&self, scope: SettingsChangeScope, keys: Vec<String>, repo: Option<String>) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        // A panicking listener is a defect and propagates (kernel `EventBus`); the change it
        // reports is already stored and visible.
        self.events
            .emit(&SettingsEvent::Changed { scope, keys, repo });
    }

    fn refresh_app(&self) {
        let values = self.app.with_value(|d| Value::Object(d.values.clone()));
        let v = validate_values(&values, SettingScope::App);
        // Unknown keys are normal after a downgrade; invalid values fall back to defaults.
        let invalid_keys: Vec<&str> = v
            .issues
            .iter()
            .filter(|i| i.reason != "unknown setting")
            .map(|i| i.key.as_str())
            .collect();
        if !invalid_keys.is_empty() {
            tracing::warn!(
                module = "settings",
                keys = ?invalid_keys,
                "ignoring invalid saved settings"
            );
        }
        lock(&self.state).app_values = v.values;
    }

    fn refresh_repos(&self) {
        let repos = self.repos.with_value(|d| d.repos.clone());
        let mut map = HashMap::new();
        for r in repos {
            let v = validate_values(&Value::Object(r.values), SettingScope::Repo);
            if !v.issues.is_empty() {
                let keys: Vec<&str> = v.issues.iter().map(|i| i.key.as_str()).collect();
                tracing::warn!(
                    module = "settings",
                    keys = ?keys,
                    "ignoring invalid saved repository settings"
                );
            }
            map.insert(r.key, v.values);
        }
        lock(&self.state).repo_values = map;
    }

    fn after_keybindings(&self, emit: bool) {
        {
            let mut s = lock(&self.state);
            s.resolution = None;
            s.keys_generation += 1;
        }
        if emit {
            self.emit(SettingsChangeScope::Keybindings, Vec::new(), None);
        }
    }

    fn after_themes(&self, emit: bool) {
        let raw = self.themes.with_value(|d| d.themes.clone());
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for t in &raw {
            match CustomTheme::check(t) {
                Ok(theme) if !is_builtin_theme_id(&theme.id) && !seen.contains(&theme.id) => {
                    seen.insert(theme.id.clone());
                    out.push(theme);
                }
                _ => {
                    tracing::warn!(
                        module = "settings",
                        id = id_of(t).as_deref(),
                        "ignoring invalid saved theme"
                    );
                }
            }
        }
        lock(&self.state).custom_themes = out;
        if emit {
            self.emit(SettingsChangeScope::Themes, Vec::new(), None);
        }
    }

    fn start_watching(&self) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        self.app.watch(&self.pending, APP);
        self.repos.watch(&self.pending, REPOS);
        self.keys.watch(&self.pending, KEYS);
        self.themes.watch(&self.pending, THEMES);
    }

    fn custom_themes(&self) -> Vec<CustomTheme> {
        lock(&self.state).custom_themes.clone()
    }
}

/// The keybindings of a [`SettingsService`] (TS `settings.keybindings`).
#[derive(Debug, Clone, Copy)]
pub struct SettingsKeybindings<'a> {
    service: &'a SettingsService,
}

impl SettingsKeybindings<'_> {
    /// The user's entries exactly as stored (may contain invalid ones).
    pub fn user(self) -> Vec<Value> {
        self.service.keys.with_value(|d| d.bindings.clone())
    }

    /// Defaults plus user entries, with conflicts and rejected entries.
    pub fn resolve(self) -> KeybindingResolution {
        let generation = {
            let s = lock(&self.service.state);
            if let Some(r) = &s.resolution {
                return r.clone();
            }
            s.keys_generation
        };
        let user = self.user();
        let r = resolve_keybindings(&default_keybindings(), &user, self.service.platform);
        let mut s = lock(&self.service.state);
        if s.keys_generation == generation {
            s.resolution = Some(r.clone());
        }
        r
    }

    /// User bindings whose command the host does not know (empty without `known_commands`),
    /// sorted.
    pub fn unknown_commands(self) -> Vec<String> {
        let Some(known) = &self.service.known_commands else {
            return Vec::new();
        };
        let known: BTreeSet<String> = known().into_iter().collect();
        let out: BTreeSet<String> = self
            .resolve()
            .bindings
            .into_iter()
            .filter(|b| {
                b.source == crate::keybindings::KeybindingSource::User
                    && !known.contains(&b.command)
            })
            .map(|b| b.command)
            .collect();
        out.into_iter().collect()
    }

    /// Replaces the user entries; every entry must be valid (conflicts are allowed and
    /// reported by [`resolve`](Self::resolve)).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.keybinding-entry`) for an invalid entry; the store
    /// errors of [`SettingsService::set`].
    pub async fn set_user(self, list: &[Value], opts: &CallOptions) -> Result<()> {
        let valid = validate_user_keybindings(list, self.service.platform)?;
        let bindings: Vec<Value> = valid
            .iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| invalid_value("keybindings", &e.to_string()))?;
        let changed = self
            .service
            .keys
            .update(
                |doc| {
                    Ok(KeybindingsDocument {
                        schema_version: doc.schema_version,
                        bindings: bindings.clone(),
                    })
                },
                opts,
            )
            .await?;
        if changed {
            self.service.after_keybindings(true);
        }
        Ok(())
    }

    /// Imports a `keybindings.json` text (JSONC array) and returns the resulting resolution.
    ///
    /// # Errors
    ///
    /// `ParseError` for malformed JSONC, `InvalidArgument` for a non-array
    /// (`error.settings.keybindings-file`) or an invalid entry; the errors of
    /// [`set_user`](Self::set_user).
    pub async fn import_jsonc(
        self,
        text: &str,
        opts: &CallOptions,
    ) -> Result<KeybindingResolution> {
        let parsed = parse_jsonc(text, "keybindings")?;
        let Value::Array(list) = parsed else {
            return Err(invalid(Message::new(
                "error.settings.keybindings-file",
                "The keybindings file must contain a JSON array.",
            )));
        };
        self.set_user(&list, opts).await?;
        Ok(self.resolve())
    }

    /// The user entries as a JSONC document (with a comment header) for editing.
    pub fn export_jsonc(self) -> String {
        // Valid entries keep the field order of the file format (key, command, when, args).
        let entries: Vec<Value> = self.user();
        let mut body = String::from("[");
        for (i, entry) in entries.iter().enumerate() {
            let text = match Keybinding::check(entry) {
                Ok(b) => serde_json::to_string_pretty(&b),
                Err(_) => serde_json::to_string_pretty(entry),
            }
            .unwrap_or_default();
            body.push_str(if i == 0 { "\n  " } else { ",\n  " });
            body.push_str(&text.replace('\n', "\n  "));
        }
        body.push_str(if entries.is_empty() { "]" } else { "\n]" });
        format!(
            "// Gitaverse keybindings: entries override the defaults; \"-command\" removes a binding.\n{body}\n"
        )
    }
}

/// The themes of a [`SettingsService`] (TS `settings.themes`).
#[derive(Debug, Clone, Copy)]
pub struct SettingsThemes<'a> {
    service: &'a SettingsService,
}

impl SettingsThemes<'_> {
    /// The valid custom themes.
    pub fn custom(self) -> Vec<CustomTheme> {
        self.service.custom_themes()
    }

    /// Every selectable theme: built-ins first.
    pub fn list(self) -> Vec<ThemeSummary> {
        let builtins = BUILTIN_THEME_IDS.iter().map(|id| {
            let t = builtin_theme(*id);
            ThemeSummary {
                id: t.id,
                name: t.name,
                builtin: true,
            }
        });
        let customs = self.custom().into_iter().map(|t| ThemeSummary {
            id: t.id,
            name: t.name,
            builtin: false,
        });
        builtins.chain(customs).collect()
    }

    /// The theme with that id (the built-in `dark` for an unknown id).
    pub fn resolve(self, id: &str) -> ResolvedTheme {
        resolve_theme(id, &self.custom(), BuiltinThemeId::Dark)
    }

    /// The theme to show now: honours `ui.themeSync` and the OS scheme.
    pub fn active(self, system: SystemColourScheme, opts: &SettingsReadOptions) -> ResolvedTheme {
        let s = self.service;
        let choice = ThemeChoice {
            theme: s.get(setting::UI_THEME, opts),
            theme_sync: s.get(setting::UI_THEME_SYNC, opts),
            theme_light: s.get(setting::UI_THEME_LIGHT, opts),
            theme_dark: s.get(setting::UI_THEME_DARK, opts),
        };
        self.resolve(choose_theme_id(&choice, system))
    }

    /// Adds or replaces (by id) a custom theme from a JSONC theme file.
    ///
    /// # Errors
    ///
    /// The errors of [`parse_theme_file`]; `InvalidArgument` (`error.settings.too-many-themes`)
    /// beyond [`MAX_CUSTOM_THEMES`]; the store errors of [`SettingsService::set`].
    pub async fn import_file(self, text: &str, opts: &CallOptions) -> Result<CustomTheme> {
        let theme = parse_theme_file(text)?;
        let value =
            serde_json::to_value(&theme).map_err(|e| invalid_value("themes", &e.to_string()))?;
        let changed = self
            .service
            .themes
            .update(
                |doc| {
                    let mut others: Vec<Value> = doc
                        .themes
                        .iter()
                        .filter(|t| id_of(t).as_deref() != Some(theme.id.as_str()))
                        .cloned()
                        .collect();
                    if others.len() >= MAX_CUSTOM_THEMES {
                        return Err(invalid(
                            Message::new(
                                "error.settings.too-many-themes",
                                "At most {max} custom themes are supported.",
                            )
                            .with_param("max", MAX_CUSTOM_THEMES),
                        ));
                    }
                    others.push(value.clone());
                    Ok(ThemesDocument {
                        schema_version: doc.schema_version,
                        themes: others,
                    })
                },
                opts,
            )
            .await?;
        if changed {
            self.service.after_themes(true);
        }
        Ok(theme)
    }

    /// Removes a custom theme; unknown ids are ignored.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.theme-reserved`) for a built-in id; the store errors
    /// of [`SettingsService::set`].
    pub async fn remove(self, id: &str, opts: &CallOptions) -> Result<()> {
        if is_builtin_theme_id(id) {
            return Err(reserved_theme(id));
        }
        let changed = self
            .service
            .themes
            .update(
                |doc| {
                    Ok(ThemesDocument {
                        schema_version: doc.schema_version,
                        themes: doc
                            .themes
                            .iter()
                            .filter(|t| id_of(t).as_deref() != Some(id))
                            .cloned()
                            .collect(),
                    })
                },
                opts,
            )
            .await?;
        if changed {
            self.service.after_themes(true);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "settings_service_tests.rs"]
mod tests;
