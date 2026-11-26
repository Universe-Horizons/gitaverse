//! `ProfileService`: multiple profiles with their own identity, integrations, preferences, tabs
//! and avatar; switching restores the profile's tabs and optionally syncs the identity to the
//! global git config (F-141). Switching is all-or-nothing: every step is compensated on
//! failure. Port of `settings/profile-service.ts`.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_app_appstate::{AppStateService, OpenTab};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, EventBus, Message, Result,
    redact,
};
use gitaverse_ports::{ClockPort, DocumentStorePort};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::doc_slot::{DocumentSlot, Pending, SlotDoc, SlotOptions, lock};
use crate::errors::{fail, invalid, js_len, js_prefix, js_trim, millis, panic_text, slug};
use crate::global_git_config::{
    GlobalGitConfig, IdentityMemento, SyncedIdentity, apply_identity, read_identity,
    restore_identity,
};
use crate::model::{SettingScope, SettingValues, validate_values_strict};
use crate::profiles::{
    DEFAULT_PROFILE_ID, MAX_PROFILES, NewProfile, PROFILES_SCHEMA_VERSION, Profile, ProfileAvatar,
    ProfileIdentity, ProfileIntegration, ProfilePatch, ProfilesDocument,
};
use crate::settings_service::SettingsService;

/// The open-tabs store `ProfileService` swaps on switch (TS `TabsStore`, satisfied by
/// `AppStateService::tabs`).
pub trait TabsStore: Send + Sync {
    /// The open tabs in display order.
    fn list(&self) -> Vec<OpenTab>;

    /// Replaces the open tabs.
    ///
    /// # Errors
    ///
    /// The store's errors (`InvalidArgument`, `Cancelled`, `Io`, ...).
    fn set<'a>(&'a self, tabs: &'a [OpenTab], opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
}

impl TabsStore for AppStateService {
    fn list(&self) -> Vec<OpenTab> {
        self.tabs().list()
    }

    fn set<'a>(&'a self, tabs: &'a [OpenTab], opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.tabs().set(tabs, opts))
    }
}

/// Dependencies of [`ProfileService`] (TS `ProfileServiceDeps`; logging goes through
/// `tracing`).
#[derive(Clone)]
pub struct ProfileServiceDeps {
    /// Where the profiles document lives.
    pub store: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// The open tabs.
    pub tabs: Arc<dyn TabsStore>,
    /// Receives the active profile's preferences as the `profile` settings layer.
    pub settings: Option<Arc<SettingsService>>,
    /// Where the identity is synced for profiles with `gitconfig_sync`.
    pub git_config: Option<Arc<dyn GlobalGitConfig>>,
}

impl std::fmt::Debug for ProfileServiceDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileServiceDeps")
            .field("settings", &self.settings.is_some())
            .field("git_config", &self.git_config.is_some())
            .finish_non_exhaustive()
    }
}

/// What happened to a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileChangeKind {
    /// `created`.
    Created,
    /// `updated`.
    Updated,
    /// `switched`.
    Switched,
    /// `removed`.
    Removed,
    /// `reloaded`: another process changed the document.
    Reloaded,
}

/// Events of [`ProfileService`] (TS `ProfileEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileEvent {
    /// `profile.changed`: fires after every change, local or external.
    Changed {
        /// What happened.
        kind: ProfileChangeKind,
        /// The profile (the active one for `reloaded`).
        id: String,
    },
}

impl ProfileEvent {
    /// The TypeScript event name (`profile.changed`).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Changed { .. } => "profile.changed",
        }
    }
}

impl SlotDoc for ProfilesDocument {
    fn issue(&self) -> Option<String> {
        ProfilesDocument::issue(self)
    }
}

/// A copy of `doc` marked with the current schema version: every write stores the current
/// version, since the profiles it holds may use fields an older version does not know.
fn current_version(doc: &ProfilesDocument) -> ProfilesDocument {
    ProfilesDocument {
        schema_version: PROFILES_SCHEMA_VERSION,
        ..doc.clone()
    }
}

fn empty_doc() -> ProfilesDocument {
    ProfilesDocument {
        schema_version: PROFILES_SCHEMA_VERSION,
        active_id: String::new(),
        profiles: Vec::new(),
    }
}

/// The name of the profile created on first run when git has no usable `user.name`.
const SEED_NAME: &str = "Default";

/// The first profile's name and sync for the global git `identity`: the git name (cut to 100
/// characters) or [`SEED_NAME`], and the sync on when git has both a name and an email, so the
/// identity commits already use stays in force. The sync stays off when [`read_identity`]
/// `dropped` a value git holds (a signing key over 512 characters, say): syncing the identity
/// as read would overwrite or remove that value on the first save.
fn seed_name_and_sync(identity: &ProfileIdentity, dropped: bool) -> (String, bool) {
    let name = identity
        .name
        .as_deref()
        .map(|n| js_trim(js_prefix(n, 100)).to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| SEED_NAME.to_owned());
    (
        name,
        identity.name.is_some() && identity.email.is_some() && !dropped,
    )
}

/// The first profile exactly as earlier versions created it and nobody changed it since.
fn is_untouched_seed(p: &Profile) -> bool {
    p.name == SEED_NAME
        && p.identity == ProfileIdentity::default()
        && !p.gitconfig_sync
        && p.avatar == ProfileAvatar::Initials
}

fn name_key(name: &str) -> String {
    js_trim(name).to_lowercase()
}

fn not_found(id: &str) -> AppError {
    fail(
        ErrorCode::NotFound,
        Message::new(
            "error.settings.profile-not-found",
            "There is no profile \"{id}\".",
        )
        .with_param("id", js_prefix(id, 100)),
    )
}

fn duplicate(name: &str) -> AppError {
    invalid(
        Message::new(
            "error.settings.duplicate-profile",
            "A profile named \"{name}\" already exists.",
        )
        .with_param("name", name),
    )
}

/// A validated profile description (id, tabs and timestamps excluded).
struct Checked {
    name: String,
    identity: ProfileIdentity,
    avatar: ProfileAvatar,
    integrations: Vec<ProfileIntegration>,
    preferences: SettingValues,
    gitconfig_sync: bool,
}

impl Checked {
    fn apply_to(&self, p: &mut Profile) {
        p.name.clone_from(&self.name);
        p.identity = self.identity.clone();
        p.avatar = self.avatar.clone();
        p.integrations.clone_from(&self.integrations);
        p.preferences.clone_from(&self.preferences);
        p.gitconfig_sync = self.gitconfig_sync;
    }
}

/// Profiles over a `DocumentStorePort` (TS `ProfileService`). The first [`load`](Self::load)
/// creates the `default` profile from the current tabs when none exists. Compound operations
/// (switch touches three stores) are serialised. External changes are reloaded by
/// [`run`](Self::run), which the host spawns after `load`.
pub struct ProfileService {
    events: EventBus<ProfileEvent>,
    slot: DocumentSlot<ProfilesDocument>,
    clock: Arc<dyn ClockPort>,
    tabs: Arc<dyn TabsStore>,
    settings: Option<Arc<SettingsService>>,
    git: Option<Arc<dyn GlobalGitConfig>>,
    counter: Mutex<u64>,
    serial: async_lock::Mutex<()>,
    pending: Arc<Pending>,
    disposed: AtomicBool,
}

impl std::fmt::Debug for ProfileService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileService")
            .field("disposed", &self.disposed.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl ProfileService {
    /// A service over `deps.store`; nothing is read until [`load`](Self::load).
    pub fn new(deps: ProfileServiceDeps) -> Self {
        Self {
            events: EventBus::new(),
            slot: DocumentSlot::new(SlotOptions {
                store: deps.store,
                clock: Arc::clone(&deps.clock),
                name: "settings/profiles",
                label: "profiles",
                empty: empty_doc,
                current_version: PROFILES_SCHEMA_VERSION,
            }),
            clock: deps.clock,
            tabs: deps.tabs,
            settings: deps.settings,
            git: deps.git_config,
            counter: Mutex::new(0),
            serial: async_lock::Mutex::new(()),
            pending: Arc::default(),
            disposed: AtomicBool::new(false),
        }
    }

    /// The change events: [`ProfileEvent::Changed`] fires after every change.
    pub fn events(&self) -> &EventBus<ProfileEvent> {
        &self.events
    }

    fn now(&self) -> u64 {
        millis(self.clock.now())
    }

    /// Loads the profiles, creating the default one when there is none, applies the active
    /// profile's preferences as the settings layer and starts watching the store.
    ///
    /// The default profile is seeded from the global git config's identity (`user.name`,
    /// `user.email`, `user.signingkey`; values that break the identity rules are left out): its
    /// name is the git name (else "Default") and its sync is on when git has a name and an
    /// email, so commits keep the identity they had. An untouched default profile from an
    /// earlier version adopts that identity the same way. Nothing is written to git here, and a
    /// git config that cannot be read never fails loading (the plain "Default" is used). An
    /// identity only in a file included from the global config is not seen.
    ///
    /// # Errors
    ///
    /// `Io`, `Cancelled`, or `ParseError` / `Unsupported` for an unusable document (in-memory
    /// defaults are used, and nothing is overwritten for `Unsupported`).
    pub async fn load(&self, opts: &CallOptions) -> Result<()> {
        let problem = match self.slot.load(opts).await {
            Ok(_) => None,
            Err(e) if matches!(e.code(), ErrorCode::ParseError | ErrorCode::Unsupported) => Some(e),
            Err(e) => return Err(e),
        };
        let mut seeded = false;
        if self.slot.with_value(|d| d.profiles.is_empty()) {
            seeded = true;
            let (identity, dropped) = self.global_identity(opts).await;
            let (name, gitconfig_sync) = seed_name_and_sync(&identity, dropped);
            let now = self.now();
            let created = self
                .slot
                .update(
                    |doc| {
                        if !doc.profiles.is_empty() {
                            return Ok(doc.clone());
                        }
                        Ok(ProfilesDocument {
                            schema_version: PROFILES_SCHEMA_VERSION,
                            active_id: DEFAULT_PROFILE_ID.to_owned(),
                            profiles: vec![Profile {
                                id: DEFAULT_PROFILE_ID.to_owned(),
                                name: name.clone(),
                                identity: identity.clone(),
                                avatar: ProfileAvatar::Initials,
                                integrations: Vec::new(),
                                preferences: SettingValues::new(),
                                tabs: Vec::new(),
                                gitconfig_sync,
                                created_at: now,
                                updated_at: now,
                            }],
                        })
                    },
                    opts,
                )
                .await;
            if let Err(e) = created {
                return Err(problem.unwrap_or(e));
            }
        }
        if !seeded && problem.is_none() {
            self.adopt_global_identity(opts).await;
            self.migrate_signing_keys(opts).await;
        }
        self.apply_layer();
        if !self.disposed.load(Ordering::SeqCst) {
            self.slot.watch(&self.pending, 0);
        }
        problem.map_or(Ok(()), Err)
    }

    /// The global git config's identity and whether a value was dropped ([`read_identity`]),
    /// empty without a git config or when it cannot be read (logged at debug level, without the
    /// values).
    async fn global_identity(&self, opts: &CallOptions) -> (ProfileIdentity, bool) {
        let Some(git) = &self.git else {
            return (ProfileIdentity::default(), false);
        };
        match read_identity(git.as_ref(), opts).await {
            Ok(read) => read,
            Err(e) => {
                tracing::debug!(
                    module = "profiles",
                    code = e.code().as_str(),
                    "global git identity not read"
                );
                (ProfileIdentity::default(), false)
            }
        }
    }

    /// Gives the untouched first profile (still named "Default", no identity, no sync, initials:
    /// what earlier versions created) the global git config's identity, once there is one, as
    /// a first run does now. Nothing is written to git; a failure only leaves the profile as it
    /// was.
    async fn adopt_global_identity(&self, opts: &CallOptions) {
        if self.git.is_none()
            || !self.slot.with_value(|d| {
                d.profiles
                    .iter()
                    .any(|p| p.id == DEFAULT_PROFILE_ID && is_untouched_seed(p))
            })
        {
            return;
        }
        let (identity, dropped) = self.global_identity(opts).await;
        if identity.name.is_none() && identity.email.is_none() {
            return;
        }
        let (name, gitconfig_sync) = seed_name_and_sync(&identity, dropped);
        let now = self.now();
        let adopted = self
            .slot
            .update(
                |doc| {
                    let mut next = current_version(doc);
                    for p in &mut next.profiles {
                        if p.id == DEFAULT_PROFILE_ID && is_untouched_seed(p) {
                            p.name.clone_from(&name);
                            p.identity = identity.clone();
                            p.gitconfig_sync = gitconfig_sync;
                            p.updated_at = now;
                        }
                    }
                    Ok(next)
                },
                opts,
            )
            .await;
        if let Err(e) = adopted {
            tracing::debug!(
                module = "profiles",
                code = e.code().as_str(),
                "default profile kept without the global git identity"
            );
        }
    }

    /// Splits the single signing key of profiles saved before the signing format existed into
    /// the SSH key fields or the GPG key id, once
    /// ([`ProfileIdentity::with_legacy_signing_key_split`]). Nothing is written to git: the next
    /// synced save writes `gpg.format` too. Fires one `updated` event for the active profile. A
    /// failed write is logged and loading goes on with the stored values.
    async fn migrate_signing_keys(&self, opts: &CallOptions) {
        let needs = self.slot.with_value(|d| {
            d.profiles
                .iter()
                .any(|p| p.identity.with_legacy_signing_key_split().is_some())
        });
        if !needs {
            return;
        }
        let migrated = self
            .slot
            .update(
                |doc| {
                    let mut next = current_version(doc);
                    for p in &mut next.profiles {
                        if let Some(identity) = p.identity.with_legacy_signing_key_split() {
                            p.identity = identity;
                        }
                    }
                    Ok(next)
                },
                opts,
            )
            .await;
        match migrated {
            Ok(_) => {
                let id = self.slot.with_value(|d| d.active_id.clone());
                self.emit(ProfileChangeKind::Updated, id);
            }
            Err(e) => tracing::warn!(
                module = "profiles",
                code = e.code().as_str(),
                "profile signing keys not migrated"
            ),
        }
    }

    /// Stops watching, ends [`run`](Self::run) and drops listeners. Idempotent.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
        self.slot.dispose();
        self.pending.close();
        self.events.clear();
    }

    /// Reloads the profiles whenever the store reports a change, until `cancel` fires or the
    /// service is disposed. The host spawns this future after [`load`](Self::load).
    pub async fn run(&self, cancel: CancellationToken) {
        while self.pending.wait_until(&cancel).await {
            if self.disposed.load(Ordering::SeqCst) {
                return;
            }
            self.reload_pending().await;
        }
    }

    /// Processes the store notifications seen so far (one step of [`run`](Self::run)): a
    /// changed document re-applies the active profile's preferences and emits `reloaded`.
    pub async fn reload_pending(&self) {
        while self.pending.next().is_some() {
            let changed = match self.slot.reload().await {
                None => false,
                Some(r) => r.unwrap_or(true),
            };
            if !changed || self.disposed.load(Ordering::SeqCst) {
                continue;
            }
            self.apply_layer();
            let id = self.slot.with_value(|d| d.active_id.clone());
            self.emit(ProfileChangeKind::Reloaded, id);
        }
    }

    /// All profiles in creation order.
    pub fn list(&self) -> Vec<Profile> {
        self.slot.with_value(|d| d.profiles.clone())
    }

    /// The active profile (the default one exists after [`load`](Self::load)).
    pub fn active(&self) -> Option<Profile> {
        self.slot
            .with_value(|d| d.profiles.iter().find(|p| p.id == d.active_id).cloned())
    }

    /// The profile with `id`.
    pub fn get(&self, id: &str) -> Option<Profile> {
        self.slot
            .with_value(|d| d.profiles.iter().find(|p| p.id == id).cloned())
    }

    /// Creates a profile (it does not become active). The id is derived from the name.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an invalid or duplicate name, an invalid identity, avatar,
    /// integrations or preferences, a sync without name and email or without a git config, or
    /// more than [`MAX_PROFILES`] profiles; the store's errors.
    pub async fn create(&self, input: &NewProfile, opts: &CallOptions) -> Result<Profile> {
        let created = {
            let _serial = self.serial.lock().await;
            self.create_locked(input, opts).await?
        };
        self.emit(ProfileChangeKind::Created, created.id.clone());
        Ok(created)
    }

    async fn create_locked(&self, input: &NewProfile, opts: &CallOptions) -> Result<Profile> {
        let checked = self.check(input, None)?;
        let mut created = None;
        self.slot
            .update(
                |doc| {
                    if doc.profiles.len() >= MAX_PROFILES {
                        return Err(invalid(
                            Message::new(
                                "error.settings.too-many-profiles",
                                "At most {max} profiles are supported.",
                            )
                            .with_param("max", MAX_PROFILES),
                        ));
                    }
                    if doc
                        .profiles
                        .iter()
                        .any(|p| name_key(&p.name) == name_key(&checked.name))
                    {
                        return Err(duplicate(&checked.name));
                    }
                    let now = self.now();
                    let mut profile = Profile {
                        id: self.new_id(&checked.name, doc),
                        name: String::new(),
                        identity: ProfileIdentity::default(),
                        avatar: ProfileAvatar::Initials,
                        integrations: Vec::new(),
                        preferences: SettingValues::new(),
                        tabs: Vec::new(),
                        gitconfig_sync: false,
                        created_at: now,
                        updated_at: now,
                    };
                    checked.apply_to(&mut profile);
                    let mut next = current_version(doc);
                    if next.active_id.is_empty() {
                        next.active_id.clone_from(&profile.id);
                    }
                    next.profiles.push(profile.clone());
                    created = Some(profile);
                    Ok(next)
                },
                opts,
            )
            .await?;
        created.ok_or_else(|| {
            invalid(Message::new(
                "error.settings.profile",
                "The profile was not created.",
            ))
        })
    }

    /// Changes a profile. For the active profile the new preferences apply at once and, with
    /// `gitconfig_sync`, the identity is written to the global git config (undone when saving
    /// fails).
    ///
    /// # Errors
    ///
    /// `NotFound` for an unknown id, `InvalidArgument` as for [`create`](Self::create), the git
    /// config's errors, the store's errors.
    pub async fn update(
        &self,
        id: &str,
        patch: &ProfilePatch,
        opts: &CallOptions,
    ) -> Result<Profile> {
        let (updated, active) = {
            let _serial = self.serial.lock().await;
            self.update_locked(id, patch, opts).await?
        };
        if active {
            self.apply_layer();
        }
        self.emit(ProfileChangeKind::Updated, id.to_owned());
        Ok(updated)
    }

    async fn update_locked(
        &self,
        id: &str,
        patch: &ProfilePatch,
        opts: &CallOptions,
    ) -> Result<(Profile, bool)> {
        let current = self.get(id).ok_or_else(|| not_found(id))?;
        let input = NewProfile {
            name: patch.name.clone().unwrap_or_else(|| current.name.clone()),
            identity: Some(
                patch
                    .identity
                    .clone()
                    .unwrap_or_else(|| current.identity.clone()),
            ),
            avatar: Some(
                patch
                    .avatar
                    .clone()
                    .unwrap_or_else(|| current.avatar.clone()),
            ),
            integrations: Some(
                patch
                    .integrations
                    .clone()
                    .unwrap_or_else(|| current.integrations.clone()),
            ),
            preferences: Some(
                patch
                    .preferences
                    .clone()
                    .unwrap_or_else(|| current.preferences.clone()),
            ),
            gitconfig_sync: Some(patch.gitconfig_sync.unwrap_or(current.gitconfig_sync)),
        };
        let checked = self.check(&input, Some(&current))?;
        let is_active = self.slot.with_value(|d| d.active_id == id);
        let memento = if is_active && checked.gitconfig_sync {
            self.sync(&checked.identity, opts).await?
        } else {
            None
        };
        let mut updated = None;
        let r = self
            .slot
            .update(
                |doc| {
                    let Some(existing) = doc.profiles.iter().find(|p| p.id == id) else {
                        return Err(not_found(id));
                    };
                    if doc
                        .profiles
                        .iter()
                        .any(|p| p.id != id && name_key(&p.name) == name_key(&checked.name))
                    {
                        return Err(duplicate(&checked.name));
                    }
                    let mut next = existing.clone();
                    checked.apply_to(&mut next);
                    next.updated_at = self.now();
                    let mut doc = current_version(doc);
                    for p in &mut doc.profiles {
                        if p.id == id {
                            *p = next.clone();
                        }
                    }
                    updated = Some(next);
                    Ok(doc)
                },
                opts,
            )
            .await;
        if let Err(e) = r {
            self.undo_sync(memento).await;
            return Err(e);
        }
        let updated = updated.ok_or_else(|| not_found(id))?;
        Ok((updated, is_active))
    }

    /// Switches the active profile: saves the current tabs into the profile being left, syncs
    /// the target's identity when it has `gitconfig_sync`, replaces the open tabs with the
    /// target's and applies its preferences. If any step fails, the earlier ones are undone
    /// and the original error is returned. Switching to the active profile is a no-op.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Cancelled` (only before the first change), or the failing step's error.
    pub async fn switch(&self, id: &str, opts: &CallOptions) -> Result<Profile> {
        let (profile, switched) = {
            let _serial = self.serial.lock().await;
            self.switch_locked(id, opts).await?
        };
        if switched {
            self.apply_layer();
            self.emit(ProfileChangeKind::Switched, id.to_owned());
        }
        Ok(self.get(id).unwrap_or(profile))
    }

    async fn switch_locked(&self, id: &str, opts: &CallOptions) -> Result<(Profile, bool)> {
        let target = self.get(id).ok_or_else(|| not_found(id))?;
        if self.slot.with_value(|d| d.active_id == id) {
            return Ok((target, false));
        }
        opts.cancel.check()?;
        let memento = if target.gitconfig_sync {
            self.sync(&target.identity, opts).await?
        } else {
            None
        };
        let saved_tabs = self.tabs.list();
        let previous = self.slot.value();
        let now = self.now();
        let saved = self
            .slot
            .update(
                |doc| {
                    if !doc.profiles.iter().any(|p| p.id == id) {
                        return Err(not_found(id));
                    }
                    let mut next = current_version(doc);
                    for p in &mut next.profiles {
                        if p.id == doc.active_id {
                            p.tabs.clone_from(&saved_tabs);
                            p.updated_at = now;
                        }
                    }
                    id.clone_into(&mut next.active_id);
                    Ok(next)
                },
                opts,
            )
            .await;
        if let Err(e) = saved {
            self.undo_sync(memento).await;
            return Err(e);
        }
        // From here on the compensation runs even if the caller cancels.
        if let Err(e) = self.tabs.set(&target.tabs, opts).await {
            let rolled_back = self
                .slot
                .update(|_| Ok(previous.clone()), &CallOptions::default())
                .await;
            if let Err(rollback) = rolled_back {
                tracing::error!(
                    module = "profiles",
                    code = rollback.code().as_str(),
                    "profile switch rollback failed"
                );
            }
            self.undo_sync(memento).await;
            return Err(e);
        }
        Ok((target, true))
    }

    /// Removes a profile. The active profile cannot be removed.
    ///
    /// # Errors
    ///
    /// `NotFound`; `InvalidArgument` (`error.settings.profile-active`) for the active profile;
    /// the store's errors.
    pub async fn remove(&self, id: &str, opts: &CallOptions) -> Result<()> {
        {
            let _serial = self.serial.lock().await;
            if self.get(id).is_none() {
                return Err(not_found(id));
            }
            if self.slot.with_value(|d| d.active_id == id) {
                return Err(invalid(Message::new(
                    "error.settings.profile-active",
                    "The active profile cannot be removed; switch to another one first.",
                )));
            }
            self.slot
                .update(
                    |doc| {
                        let mut next = current_version(doc);
                        next.profiles.retain(|p| p.id != id);
                        Ok(next)
                    },
                    opts,
                )
                .await?;
        }
        self.emit(ProfileChangeKind::Removed, id.to_owned());
        Ok(())
    }

    /// Validates and normalises a profile description (id and timestamps excluded).
    fn check(&self, input: &NewProfile, existing: Option<&Profile>) -> Result<Checked> {
        let name = js_trim(&input.name);
        if name.is_empty() || js_len(name) > 100 {
            return Err(invalid(Message::new(
                "error.settings.profile-name",
                "A profile needs a name of 1 to 100 characters.",
            )));
        }
        let identity = input
            .identity
            .clone()
            .or_else(|| existing.map(|p| p.identity.clone()))
            .unwrap_or_default();
        let avatar = input
            .avatar
            .clone()
            .or_else(|| existing.map(|p| p.avatar.clone()))
            .unwrap_or_default();
        let integrations = input
            .integrations
            .clone()
            .or_else(|| existing.map(|p| p.integrations.clone()))
            .unwrap_or_default();
        let field_error = |what: &str, reason: &str| {
            invalid(
                Message::new(
                    "error.settings.profile-field",
                    "The profile {what} is not valid: {reason}",
                )
                .with_param("what", what.to_owned())
                .with_param("reason", reason),
            )
        };
        if let Some(r) = identity.issue() {
            return Err(field_error("identity", &r));
        }
        if let Some(r) = avatar.issue() {
            return Err(field_error("avatar", &r));
        }
        if integrations.len() > 50 {
            return Err(field_error(
                "integrations",
                "Array must contain at most 50 element(s)",
            ));
        }
        if let Some(r) = integrations.iter().find_map(ProfileIntegration::issue) {
            return Err(field_error("integrations", &r));
        }
        let keys: HashSet<(&str, &str)> = integrations
            .iter()
            .map(|i| (i.provider.as_str(), i.account_id.as_str()))
            .collect();
        if keys.len() != integrations.len() {
            return Err(field_error("integrations", "duplicate account"));
        }
        let preferences = input
            .preferences
            .clone()
            .or_else(|| existing.map(|p| p.preferences.clone()))
            .unwrap_or_default();
        let preferences =
            validate_values_strict(&Value::Object(preferences), SettingScope::Profile)?;
        let gitconfig_sync = input
            .gitconfig_sync
            .or_else(|| existing.map(|p| p.gitconfig_sync))
            .unwrap_or(false);
        if gitconfig_sync && (identity.name.is_none() || identity.email.is_none()) {
            return Err(invalid(Message::new(
                "error.settings.identity",
                "A synced identity needs a name and an email.",
            )));
        }
        if gitconfig_sync && self.git.is_none() {
            return Err(invalid(Message::new(
                "error.settings.sync-unavailable",
                "The git config sync is not available.",
            )));
        }
        Ok(Checked {
            name: name.to_owned(),
            identity,
            avatar,
            integrations,
            preferences,
            gitconfig_sync,
        })
    }

    /// Writes the identity to the global git config: `user.name`, `user.email`,
    /// `user.signingkey` ([`ProfileIdentity::git_signing_key`]) and `gpg.format`
    /// ([`ProfileIdentity::gpg_format_change`]).
    async fn sync(
        &self,
        identity: &ProfileIdentity,
        opts: &CallOptions,
    ) -> Result<Option<IdentityMemento>> {
        let (Some(git), Some(name), Some(email)) = (&self.git, &identity.name, &identity.email)
        else {
            return Ok(None);
        };
        let synced = SyncedIdentity {
            name: name.clone(),
            email: email.clone(),
            signing_key: identity.git_signing_key(),
            gpg_format: identity.gpg_format_change(),
        };
        apply_identity(git.as_ref(), &synced, opts).await.map(Some)
    }

    async fn undo_sync(&self, memento: Option<IdentityMemento>) {
        let (Some(memento), Some(git)) = (memento, &self.git) else {
            return;
        };
        if let Err(e) = restore_identity(git.as_ref(), &memento).await {
            tracing::error!(
                module = "profiles",
                code = e.code().as_str(),
                "git config identity rollback failed"
            );
        }
    }

    fn apply_layer(&self) {
        let Some(settings) = &self.settings else {
            return;
        };
        let preferences = self.active().map(|p| p.preferences).unwrap_or_default();
        // Stored preferences were validated on write; a hand-edited document falls back to the
        // lenient path (the settings service drops what is invalid).
        let values =
            validate_values_strict(&Value::Object(preferences.clone()), SettingScope::Profile)
                .unwrap_or(preferences);
        settings.set_profile_layer(&values);
    }

    fn emit(&self, kind: ProfileChangeKind, id: String) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        // A panicking listener is a defect in the listener; the change it reports is already
        // stored, so the operation still succeeds (TS logged a throwing listener).
        let event = ProfileEvent::Changed { kind, id };
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| self.events.emit(&event))) {
            tracing::error!(
                module = "profiles",
                error = %redact(&panic_text(payload.as_ref())),
                "profile listener threw"
            );
        }
    }

    /// `<slug of the name>`, made unique with a numeric suffix.
    fn new_id(&self, name: &str, doc: &ProfilesDocument) -> String {
        let base = slug(name, 40, "profile");
        let taken: HashSet<&str> = doc.profiles.iter().map(|p| p.id.as_str()).collect();
        let mut id = base.clone();
        let mut counter = lock(&self.counter);
        while taken.contains(id.as_str()) {
            *counter += 1;
            id = format!("{base}-{counter}");
        }
        id
    }
}

#[cfg(test)]
#[path = "profile_service_tests.rs"]
mod tests;
