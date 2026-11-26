//! Port of `settings/profile-service.test.ts`.

use std::sync::Mutex as StdMutex;

use gitaverse_kernel::Release;
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore, RecordingLogger};
use serde_json::json;

use super::*;
use crate::model::SettingOrigin;
use crate::model::setting;
use crate::profiles::{ProfileBuilder, ProfileSigningFormat};
use crate::settings_service::{ResolvedSetting, SettingsReadOptions};
use crate::test_support::{
    FakeGitConfig, FakeTabs, GitOp, HarnessOptions, SettingsHarness, cancelled, code, harness,
    harness_on, join_all, o, run, settings_harness, stored, tab,
};

const NAME: &str = "settings/profiles";

struct T {
    h: SettingsHarness,
    tabs: Arc<FakeTabs>,
    git: Arc<FakeGitConfig>,
    profiles: Arc<ProfileService>,
    events: Arc<StdMutex<Vec<(ProfileChangeKind, String)>>>,
    _sub: Release,
}

impl T {
    fn store(&self) -> &Arc<InMemoryDocumentStore> {
        &self.h.store
    }

    fn events(&self) -> Vec<(ProfileChangeKind, String)> {
        self.events.lock().unwrap().clone()
    }

    fn last_event(&self) -> Option<(ProfileChangeKind, String)> {
        self.events().last().cloned()
    }

    fn theme(&self) -> String {
        self.h
            .settings
            .get(setting::UI_THEME, &SettingsReadOptions::default())
    }

    fn create(&self, input: &NewProfile) -> Result<Profile> {
        run(self.profiles.create(input, &o()))
    }

    fn update(&self, id: &str, patch: &ProfilePatch) -> Result<Profile> {
        run(self.profiles.update(id, patch, &o()))
    }

    fn switch(&self, id: &str) -> Result<Profile> {
        run(self.profiles.switch(id, &o()))
    }

    fn active_id(&self) -> Option<String> {
        self.profiles.active().map(|p| p.id)
    }

    /// A second service on the same store, without settings or git config.
    fn another(&self, tabs: Arc<FakeTabs>) -> ProfileService {
        plain(self.store(), tabs)
    }
}

fn plain(store: &Arc<InMemoryDocumentStore>, tabs: Arc<FakeTabs>) -> ProfileService {
    ProfileService::new(ProfileServiceDeps {
        store: Arc::clone(store) as Arc<dyn DocumentStorePort>,
        clock: Arc::new(gitaverse_testing::FakeClock::new()),
        tabs,
        settings: None,
        git_config: None,
    })
}

#[derive(Default)]
struct MakeOpts {
    tabs: Option<FakeTabs>,
    git: Option<FakeGitConfig>,
}

fn make_with(opts: MakeOpts) -> T {
    let h = harness();
    run(h.settings.load(&o())).unwrap();
    let tabs = Arc::new(opts.tabs.unwrap_or_default());
    let git = Arc::new(opts.git.unwrap_or_default());
    let profiles = Arc::new(ProfileService::new(ProfileServiceDeps {
        store: Arc::clone(&h.store) as Arc<dyn DocumentStorePort>,
        clock: Arc::clone(&h.clock) as Arc<dyn ClockPort>,
        tabs: Arc::clone(&tabs) as Arc<dyn TabsStore>,
        settings: Some(Arc::clone(&h.settings)),
        git_config: Some(Arc::clone(&git) as Arc<dyn GlobalGitConfig>),
    }));
    run(profiles.load(&o())).unwrap();
    let events = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let sub = profiles.events().on(move |e| {
        let ProfileEvent::Changed { kind, id } = e;
        sink.lock().unwrap().push((*kind, id.clone()));
    });
    T {
        h,
        tabs,
        git,
        profiles,
        events,
        _sub: sub,
    }
}

fn make() -> T {
    make_with(MakeOpts::default())
}

fn identity(name: Option<&str>, email: Option<&str>, key: Option<&str>) -> ProfileIdentity {
    ProfileIdentity {
        name: name.map(str::to_owned),
        email: email.map(str::to_owned),
        signing_key: key.map(str::to_owned),
        ..ProfileIdentity::default()
    }
}

fn work() -> NewProfile {
    ProfileBuilder::new("Work")
        .identity(identity(
            Some("Ada Lovelace"),
            Some("ada@work.example"),
            Some("WORKKEY"),
        ))
        .integration("github", "acct-1")
        .preference("ui.theme", json!("light"))
        .preference("tools.editor", json!({ "preset": "vscode" }))
        .build()
}

fn synced(name: &str, user: &str, email: &str) -> NewProfile {
    NewProfile {
        identity: Some(identity(Some(user), Some(email), None)),
        gitconfig_sync: Some(true),
        ..NewProfile::named(name)
    }
}

fn prefs(v: Value) -> SettingValues {
    match v {
        Value::Object(m) => m,
        _ => SettingValues::new(),
    }
}

fn tab_paths(tabs: &[OpenTab]) -> Vec<String> {
    tabs.iter().map(|t| t.repo_path.clone()).collect()
}

fn git_with(pairs: &[(&str, &str)]) -> FakeGitConfig {
    FakeGitConfig::with(pairs)
}

fn orig_git() -> FakeGitConfig {
    git_with(&[("user.name", "Orig"), ("user.email", "orig@x.org")])
}

fn entries(git: &FakeGitConfig) -> Vec<(String, String)> {
    let mut e = git.entries();
    e.sort();
    e
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = list
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    v.sort();
    v
}

mod load {
    use super::*;

    #[test]
    fn creates_the_default_profile_once() {
        let t = make();
        assert_eq!(
            t.profiles
                .list()
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            [DEFAULT_PROFILE_ID]
        );
        let active = t.profiles.active().unwrap();
        assert_eq!(active.name, "Default");
        assert_eq!(active.avatar, ProfileAvatar::Initials);
        let again = t.another(Arc::clone(&t.tabs));
        run(again.load(&o())).unwrap();
        assert_eq!(again.list().len(), 1);
        assert_eq!(
            t.store().writes().iter().filter(|w| w.name == NAME).count(),
            1
        );
    }

    #[test]
    fn applies_the_active_profile_preferences_as_the_settings_layer() {
        let t = make();
        t.create(&work()).unwrap();
        t.switch("work").unwrap();
        let again = harness_on(t.store());
        run(again.settings.load(&o())).unwrap();
        let p = ProfileService::new(ProfileServiceDeps {
            store: Arc::clone(t.store()) as Arc<dyn DocumentStorePort>,
            clock: Arc::clone(&t.h.clock) as Arc<dyn ClockPort>,
            tabs: Arc::new(FakeTabs::default()),
            settings: Some(Arc::clone(&again.settings)),
            git_config: None,
        });
        run(p.load(&o())).unwrap();
        assert_eq!(
            again
                .settings
                .get_resolved(setting::UI_THEME, &SettingsReadOptions::default()),
            ResolvedSetting {
                value: "light".to_owned(),
                origin: SettingOrigin::Profile
            }
        );
    }

    #[test]
    fn reports_a_corrupt_document_and_keeps_working() {
        let store = Arc::new(InMemoryDocumentStore::new());
        store.simulate_external_change(
            NAME,
            Some(&json!({ "schemaVersion": 1, "activeId": 3, "profiles": "x" })),
        );
        let p = plain(&store, Arc::new(FakeTabs::default()));
        assert_eq!(code(run(p.load(&o()))), ErrorCode::ParseError);
        assert_eq!(p.list().len(), 1);
    }

    #[test]
    fn does_not_overwrite_a_document_from_a_newer_version() {
        let store = Arc::new(InMemoryDocumentStore::new());
        store.simulate_external_change(
            NAME,
            Some(&json!({ "schemaVersion": 5, "activeId": "x", "profiles": [] })),
        );
        let p = plain(&store, Arc::new(FakeTabs::default()));
        assert_eq!(code(run(p.load(&o()))), ErrorCode::Unsupported);
        assert_eq!(store.version(NAME), Some(1));
    }

    #[test]
    fn propagates_io_and_is_cancellable() {
        let h = harness();
        let p = plain(&h.store, Arc::new(FakeTabs::default()));
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(code(run(p.load(&o()))), ErrorCode::Io);
        assert_eq!(code(run(p.load(&cancelled()))), ErrorCode::Cancelled);
    }
}

/// Seeding the first profile from the global git identity, and adopting it into an untouched
/// default profile of an earlier version. Fixture identities only.
mod seed {
    use super::*;

    fn full_git() -> FakeGitConfig {
        git_with(&[
            ("user.name", "Alex Example"),
            ("user.email", "alex@example.com"),
            ("user.signingkey", "ABC123"),
        ])
    }

    fn service(
        store: &Arc<InMemoryDocumentStore>,
        git: Option<Arc<FakeGitConfig>>,
    ) -> ProfileService {
        ProfileService::new(ProfileServiceDeps {
            store: Arc::clone(store) as Arc<dyn DocumentStorePort>,
            clock: Arc::new(gitaverse_testing::FakeClock::new()),
            tabs: Arc::new(FakeTabs::default()),
            settings: None,
            git_config: git.map(|g| g as Arc<dyn GlobalGitConfig>),
        })
    }

    /// A stored document with only the default profile, as given.
    fn legacy(store: &InMemoryDocumentStore, profile: &Value) {
        let mut p = json!({
            "id": "default",
            "name": "Default",
            "identity": {},
            "avatar": { "kind": "initials" },
            "integrations": [],
            "preferences": {},
            "tabs": [],
            "gitconfigSync": false,
            "createdAt": 1,
            "updatedAt": 1
        });
        if let (Value::Object(base), Value::Object(over)) = (&mut p, profile) {
            for (k, v) in over {
                base.insert(k.clone(), v.clone());
            }
        }
        let doc = json!({ "schemaVersion": 1, "activeId": "default", "profiles": [p] });
        store.seed_raw(NAME, &doc.to_string(), 1);
    }

    fn writes(store: &InMemoryDocumentStore) -> usize {
        store.writes().iter().filter(|w| w.name == NAME).count()
    }

    #[test]
    fn a_full_global_identity_seeds_the_default_profile_without_writing_git() {
        let t = make_with(MakeOpts {
            git: Some(full_git()),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(p.id, DEFAULT_PROFILE_ID);
        assert_eq!(p.name, "Alex Example");
        assert_eq!(
            p.identity,
            ProfileIdentity {
                signing_format: Some(ProfileSigningFormat::Openpgp),
                ..identity(
                    Some("Alex Example"),
                    Some("alex@example.com"),
                    Some("ABC123")
                )
            }
        );
        assert!(p.gitconfig_sync);
        assert_eq!(p.avatar, ProfileAvatar::Initials);
        assert!(t.git.log().is_empty(), "{:?}", t.git.log());
    }

    #[test]
    fn no_global_identity_seeds_the_plain_default() {
        let t = make();
        let p = t.profiles.active().unwrap();
        assert_eq!(p.name, "Default");
        assert_eq!(p.identity, ProfileIdentity::default());
        assert!(!p.gitconfig_sync);
    }

    #[test]
    fn an_invalid_email_is_dropped_and_the_sync_stays_off() {
        let t = make_with(MakeOpts {
            git: Some(git_with(&[
                ("user.name", "Alex Example"),
                ("user.email", "not an email"),
            ])),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(p.name, "Alex Example");
        assert_eq!(p.identity, identity(Some("Alex Example"), None, None));
        assert!(!p.gitconfig_sync);
    }

    #[test]
    fn a_long_git_name_is_cut_for_the_display_name_only() {
        let long = "n".repeat(150);
        let t = make_with(MakeOpts {
            git: Some(git_with(&[("user.name", &long)])),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(p.name, "n".repeat(100));
        assert_eq!(p.identity.name.as_deref(), Some(long.as_str()));
        assert!(!p.gitconfig_sync);
    }

    #[test]
    fn a_git_read_failure_seeds_the_defaults_and_load_succeeds() {
        let git = full_git();
        git.fail_on(GitOp::Get, "user.email");
        let t = make_with(MakeOpts {
            git: Some(git),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(p.name, "Default");
        assert_eq!(p.identity, ProfileIdentity::default());
        assert!(!p.gitconfig_sync);
    }

    #[test]
    fn without_a_git_config_the_default_stays_plain() {
        let store = Arc::new(InMemoryDocumentStore::new());
        let p = service(&store, None);
        run(p.load(&o())).unwrap();
        assert_eq!(p.active().unwrap().name, "Default");
        assert_eq!(p.active().unwrap().identity, ProfileIdentity::default());
    }

    #[test]
    fn an_untouched_default_adopts_the_global_identity_once() {
        let store = Arc::new(InMemoryDocumentStore::new());
        legacy(&store, &json!({}));
        let git = Arc::new(full_git());
        let p = service(&store, Some(Arc::clone(&git)));
        run(p.load(&o())).unwrap();
        let active = p.active().unwrap();
        assert_eq!(active.name, "Alex Example");
        assert_eq!(
            active.identity,
            ProfileIdentity {
                signing_format: Some(ProfileSigningFormat::Openpgp),
                ..identity(
                    Some("Alex Example"),
                    Some("alex@example.com"),
                    Some("ABC123")
                )
            }
        );
        assert!(active.gitconfig_sync);
        assert_eq!(active.created_at, 1);
        assert!(git.log().is_empty());
        assert_eq!(writes(&store), 1);
        // The next launch finds a profile that is no longer the untouched seed.
        let again = service(&store, Some(Arc::clone(&git)));
        run(again.load(&o())).unwrap();
        assert_eq!(writes(&store), 1);
        assert_eq!(again.active().unwrap().name, "Alex Example");
    }

    #[test]
    fn a_changed_default_profile_is_never_adopted() {
        for changed in [
            json!({ "name": "Personal" }),
            json!({ "identity": { "email": "alex@work.example" } }),
            json!({ "gitconfigSync": true, "identity": { "name": "A", "email": "a@b.c" } }),
            json!({ "avatar": { "kind": "url", "url": "https://example.com/a.png" } }),
        ] {
            let store = Arc::new(InMemoryDocumentStore::new());
            legacy(&store, &changed);
            let before = stored(&store, NAME).unwrap();
            let git = Arc::new(full_git());
            let p = service(&store, Some(Arc::clone(&git)));
            run(p.load(&o())).unwrap();
            assert_eq!(writes(&store), 0, "{changed}");
            assert_eq!(stored(&store, NAME).unwrap(), before, "{changed}");
        }
    }

    #[test]
    fn an_untouched_default_waits_while_git_has_no_identity() {
        let store = Arc::new(InMemoryDocumentStore::new());
        legacy(&store, &json!({}));
        let git = Arc::new(FakeGitConfig::default());
        let p = service(&store, Some(Arc::clone(&git)));
        run(p.load(&o())).unwrap();
        assert_eq!(writes(&store), 0);
        assert_eq!(p.active().unwrap().name, "Default");
        // Once git has one, a later launch adopts it.
        run(git.set("user.email", "alex@example.com", &o())).unwrap();
        let again = service(&store, Some(Arc::clone(&git)));
        run(again.load(&o())).unwrap();
        let active = again.active().unwrap();
        assert_eq!(active.name, "Default");
        assert_eq!(
            active.identity,
            identity(None, Some("alex@example.com"), None)
        );
        assert!(!active.gitconfig_sync);
    }

    /// A literal SSH RSA key (`key::ssh-rsa …`, about 740 characters) is kept as the public
    /// key, signing with SSH, and the sync stays on: a save writes it back unchanged.
    #[test]
    fn a_long_literal_ssh_key_is_kept_and_a_save_writes_it_back() {
        let long_key = format!("key::ssh-rsa {}", "A".repeat(728));
        let t = make_with(MakeOpts {
            git: Some(git_with(&[
                ("user.name", "Alex Example"),
                ("user.email", "alex@example.com"),
                ("user.signingkey", &long_key),
                ("gpg.format", "ssh"),
            ])),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(
            p.identity.ssh_public_key.as_deref(),
            Some(long_key.as_str())
        );
        assert_eq!(p.identity.signing_format, Some(ProfileSigningFormat::Ssh));
        assert!(p.gitconfig_sync);
        t.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                name: Some("Alex".to_owned()),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
        assert!(t.git.log().is_empty(), "{:?}", t.git.log());
    }

    /// A signing key git accepts but the profile cannot hold (over 8192 characters) is left out
    /// of the identity, and the sync stays off so a later save cannot remove it from the global
    /// config.
    #[test]
    fn a_dropped_signing_key_keeps_the_sync_off_and_a_later_save_keeps_it() {
        let long_key = format!("key::ssh-rsa {}", "A".repeat(9000));
        let git = || {
            git_with(&[
                ("user.name", "Alex Example"),
                ("user.email", "alex@example.com"),
                ("user.signingkey", &long_key),
            ])
        };
        let t = make_with(MakeOpts {
            git: Some(git()),
            ..MakeOpts::default()
        });
        let p = t.profiles.active().unwrap();
        assert_eq!(p.name, "Alex Example");
        assert_eq!(
            p.identity,
            identity(Some("Alex Example"), Some("alex@example.com"), None)
        );
        assert!(!p.gitconfig_sync);
        t.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                name: Some("Alex".to_owned()),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
        assert!(t.git.log().is_empty(), "{:?}", t.git.log());
        assert_eq!(
            t.git.value("user.signingkey").as_deref(),
            Some(long_key.as_str())
        );

        // Adoption by an untouched default follows the same rule.
        let store = Arc::new(InMemoryDocumentStore::new());
        legacy(&store, &json!({}));
        let git = Arc::new(git());
        let adopted = service(&store, Some(Arc::clone(&git)));
        run(adopted.load(&o())).unwrap();
        let active = adopted.active().unwrap();
        assert_eq!(active.name, "Alex Example");
        assert!(!active.gitconfig_sync);
        assert!(git.log().is_empty(), "{:?}", git.log());
    }

    #[test]
    fn saving_with_sync_and_an_empty_signing_key_removes_the_global_one() {
        let t = make_with(MakeOpts {
            git: Some(full_git()),
            ..MakeOpts::default()
        });
        t.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                identity: Some(identity(
                    Some("Alex Example"),
                    Some("alex@example.com"),
                    None,
                )),
                gitconfig_sync: Some(true),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
        assert_eq!(t.git.log(), ["unset user.signingkey"]);
        assert_eq!(t.git.value("user.signingkey"), None);
        assert_eq!(
            t.git.value("user.email").as_deref(),
            Some("alex@example.com")
        );
    }
}

/// The SSH key pair and signing format (Rust addition): the one-time split of the single
/// signing key, and what the sync writes. Fictional paths and keys only.
mod signing_keys {
    use super::*;

    fn v1_doc(store: &InMemoryDocumentStore, identity: &Value, sync: bool) {
        let doc = json!({
            "schemaVersion": 1,
            "activeId": "default",
            "profiles": [{
                "id": "default",
                "name": "Alex",
                "identity": identity,
                "avatar": { "kind": "initials" },
                "integrations": [],
                "preferences": {},
                "tabs": [],
                "gitconfigSync": sync,
                "createdAt": 1,
                "updatedAt": 1
            }]
        });
        store.seed_raw(NAME, &doc.to_string(), 1);
    }

    fn loaded(
        store: &Arc<InMemoryDocumentStore>,
        git: &Arc<FakeGitConfig>,
    ) -> (
        ProfileService,
        Arc<StdMutex<Vec<ProfileChangeKind>>>,
        Release,
    ) {
        let p = ProfileService::new(ProfileServiceDeps {
            store: Arc::clone(store) as Arc<dyn DocumentStorePort>,
            clock: Arc::new(gitaverse_testing::FakeClock::new()),
            tabs: Arc::new(FakeTabs::default()),
            settings: None,
            git_config: Some(Arc::clone(git) as Arc<dyn GlobalGitConfig>),
        });
        let events = Arc::new(StdMutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let sub = p.events().on(move |e| {
            let ProfileEvent::Changed { kind, .. } = e;
            sink.lock().unwrap().push(*kind);
        });
        run(p.load(&o())).unwrap();
        (p, events, sub)
    }

    fn writes(store: &InMemoryDocumentStore) -> usize {
        store.writes().iter().filter(|w| w.name == NAME).count()
    }

    fn ssh(private: Option<&str>, public: Option<&str>) -> ProfileIdentity {
        ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Ssh),
            ssh_private_key: private.map(str::to_owned),
            ssh_public_key: public.map(str::to_owned),
            ..identity(Some("Alex Example"), Some("alex@example.com"), None)
        }
    }

    fn gpg(key: &str) -> ProfileIdentity {
        ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Openpgp),
            ..identity(Some("Alex Example"), Some("alex@example.com"), Some(key))
        }
    }

    fn synced_git(extra: &[(&str, &str)]) -> Arc<FakeGitConfig> {
        let mut pairs = vec![
            ("user.name", "Alex Example"),
            ("user.email", "alex@example.com"),
        ];
        pairs.extend_from_slice(extra);
        Arc::new(git_with(&pairs))
    }

    fn save(p: &ProfileService, identity: ProfileIdentity) -> Result<Profile> {
        run(p.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                identity: Some(identity),
                gitconfig_sync: Some(true),
                ..ProfilePatch::default()
            },
            &o(),
        ))
    }

    #[test]
    fn load_splits_a_version_1_signing_key_once_without_touching_git() {
        let store = Arc::new(InMemoryDocumentStore::new());
        v1_doc(
            &store,
            &json!({"name": "Alex Example", "email": "alex@example.com",
                    "signingKey": "/home/alex/.ssh/id_ed25519.pub"}),
            true,
        );
        let git = synced_git(&[]);
        let (p, events, _sub) = loaded(&store, &git);
        let identity = p.active().unwrap().identity;
        assert_eq!(identity, ssh(None, Some("/home/alex/.ssh/id_ed25519.pub")));
        assert_eq!(writes(&store), 1);
        let doc = stored(&store, NAME).unwrap();
        assert_eq!(doc["schemaVersion"], json!(2));
        assert_eq!(
            doc["profiles"][0]["identity"]["signingFormat"],
            json!("ssh")
        );
        assert_eq!(*events.lock().unwrap(), [ProfileChangeKind::Updated]);
        assert!(git.log().is_empty(), "{:?}", git.log());
        // The next launch finds nothing to split.
        let (_again, events, _sub2) = loaded(&store, &git);
        assert_eq!(writes(&store), 1);
        assert!(events.lock().unwrap().is_empty());
    }

    #[test]
    fn a_gpg_key_id_is_kept_and_marked_as_gpg() {
        let store = Arc::new(InMemoryDocumentStore::new());
        v1_doc(&store, &json!({"signingKey": "3AA5C34371567BD2"}), false);
        let (p, _events, _sub) = loaded(&store, &synced_git(&[]));
        let identity = p.active().unwrap().identity;
        assert_eq!(identity.signing_key.as_deref(), Some("3AA5C34371567BD2"));
        assert_eq!(identity.signing_format, Some(ProfileSigningFormat::Openpgp));
    }

    #[test]
    fn a_version_1_document_without_a_signing_key_is_not_rewritten() {
        let store = Arc::new(InMemoryDocumentStore::new());
        v1_doc(&store, &json!({"name": "Alex Example"}), false);
        let (_p, events, _sub) = loaded(&store, &synced_git(&[]));
        assert_eq!(writes(&store), 0);
        assert!(events.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_migration_write_is_logged_and_loading_goes_on() {
        let store = Arc::new(InMemoryDocumentStore::new());
        v1_doc(&store, &json!({"signingKey": "/k/id.pub"}), false);
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        let (p, events, _sub) = loaded(&store, &synced_git(&[]));
        assert_eq!(
            p.active().unwrap().identity.signing_key.as_deref(),
            Some("/k/id.pub")
        );
        assert!(events.lock().unwrap().is_empty());
    }

    #[test]
    fn a_synced_ssh_save_writes_the_pub_path_and_gpg_format() {
        let store = Arc::new(InMemoryDocumentStore::new());
        let git = synced_git(&[]);
        let (p, _events, _sub) = loaded(&store, &git);
        save(&p, ssh(Some("/k/id_ed25519"), Some("/k/id_ed25519.pub"))).unwrap();
        assert_eq!(
            git.value("user.signingkey").as_deref(),
            Some("/k/id_ed25519.pub")
        );
        assert_eq!(git.value("gpg.format").as_deref(), Some("ssh"));
        assert_eq!(stored(&store, NAME).unwrap()["schemaVersion"], json!(2));
        // The private key elsewhere: git gets the private key path.
        save(&p, ssh(Some("/k/id_ed25519"), Some("/other/id.pub"))).unwrap();
        assert_eq!(
            git.value("user.signingkey").as_deref(),
            Some("/k/id_ed25519")
        );
    }

    #[test]
    fn switching_to_gpg_clears_only_an_ssh_gpg_format() {
        let git = synced_git(&[("gpg.format", "ssh")]);
        let (p, _events, _sub) = loaded(&Arc::new(InMemoryDocumentStore::new()), &git);
        save(&p, gpg("3AA5C34371567BD2")).unwrap();
        assert_eq!(git.value("gpg.format"), None);
        assert_eq!(
            git.value("user.signingkey").as_deref(),
            Some("3AA5C34371567BD2")
        );

        let git = synced_git(&[("gpg.format", "x509")]);
        let (p, _events, _sub) = loaded(&Arc::new(InMemoryDocumentStore::new()), &git);
        save(&p, gpg("3AA5C34371567BD2")).unwrap();
        assert_eq!(git.value("gpg.format").as_deref(), Some("x509"));
    }

    #[test]
    fn signing_with_nothing_removes_the_key_and_leaves_gpg_format() {
        let git = synced_git(&[("gpg.format", "ssh"), ("user.signingkey", "/k/id.pub")]);
        let (p, _events, _sub) = loaded(&Arc::new(InMemoryDocumentStore::new()), &git);
        save(
            &p,
            identity(Some("Alex Example"), Some("alex@example.com"), None),
        )
        .unwrap();
        assert_eq!(git.value("user.signingkey"), None);
        assert_eq!(git.value("gpg.format").as_deref(), Some("ssh"));
    }

    #[test]
    fn a_failed_save_restores_all_four_keys() {
        let git = synced_git(&[("gpg.format", "x509"), ("user.signingkey", "OLD")]);
        let store = Arc::new(InMemoryDocumentStore::new());
        let (p, _events, _sub) = loaded(&store, &git);
        let before = entries(&git);
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        let mut changed = ssh(Some("/k/id"), Some("/k/id.pub"));
        changed.name = Some("Someone Else".into());
        assert_eq!(code(save(&p, changed)), ErrorCode::Io);
        assert_eq!(entries(&git), before);
    }

    #[test]
    fn invalid_ssh_fields_are_refused_before_git_is_touched() {
        let git = synced_git(&[]);
        let (p, _events, _sub) = loaded(&Arc::new(InMemoryDocumentStore::new()), &git);
        for bad in [
            ssh(Some("/k/id.pub"), None),
            ssh(None, Some("/k/id")),
            ssh(None, None),
        ] {
            assert_eq!(
                code(save(&p, bad.clone())),
                ErrorCode::InvalidArgument,
                "{bad:?}"
            );
        }
        assert!(git.log().is_empty(), "{:?}", git.log());
    }
}

mod create {
    use super::*;

    #[test]
    fn stores_a_full_profile_and_derives_the_id_from_the_name() {
        let t = make();
        let p = t.create(&work()).unwrap();
        assert_eq!(p.id, "work");
        assert_eq!(p.name, "Work");
        assert!(!p.gitconfig_sync);
        assert!(p.tabs.is_empty());
        assert_eq!(
            p.identity,
            identity(
                Some("Ada Lovelace"),
                Some("ada@work.example"),
                Some("WORKKEY")
            )
        );
        assert_eq!(
            p.integrations,
            [ProfileIntegration::new("github", "acct-1")]
        );
        assert_eq!(
            Value::Object(p.preferences),
            json!({ "ui.theme": "light", "tools.editor": { "preset": "vscode" } })
        );
        assert_eq!(t.active_id().as_deref(), Some(DEFAULT_PROFILE_ID));
        assert_eq!(
            t.events(),
            [(ProfileChangeKind::Created, "work".to_owned())]
        );
    }

    #[test]
    fn makes_ids_unique_and_slug_safe_also_for_unicode_and_odd_names() {
        let t = make();
        let zoe = t.create(&NewProfile::named("Zoë & Co.")).unwrap();
        let cjk = t.create(&NewProfile::named("  日本語")).unwrap();
        let long = t.create(&NewProfile::named("a".repeat(100))).unwrap();
        assert!(
            !zoe.id.is_empty()
                && zoe
                    .id
                    .bytes()
                    .all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == b'-'),
            "{}",
            zoe.id
        );
        assert_eq!(cjk.id, "profile");
        assert_eq!(long.id, "a".repeat(40));
        let caps = t.create(&NewProfile::named("ZOE   CO")).unwrap();
        let ids: HashSet<String> = [zoe.id, cjk.id, long.id, caps.id].into_iter().collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn rejects_duplicate_names_case_insensitively() {
        let t = make();
        t.create(&NewProfile::named("Work")).unwrap();
        assert_eq!(
            code(t.create(&NewProfile::named(" work "))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(t.create(&NewProfile::named("DEFAULT"))),
            ErrorCode::InvalidArgument
        );
    }

    /// TS `it.each` table "rejects %s". Inputs arrive as JSON at the API boundary; the shapes
    /// zod's `.strict()` rejected (unknown keys, unknown avatar kind) are rejected by serde
    /// when deserialising [`NewProfile`], the rest by the service.
    #[test]
    fn rejects() {
        let cases = [
            ("empty name", json!({ "name": "   " })),
            ("long name", json!({ "name": "x".repeat(101) })),
            ("control chars in name", json!({ "name": "a\nb" })),
            (
                "bad email",
                json!({ "name": "a", "identity": { "email": "not-an-email" } }),
            ),
            (
                "email with space",
                json!({ "name": "a", "identity": { "email": "a b@c" } }),
            ),
            (
                "newline in identity name",
                json!({ "name": "a", "identity": { "name": "Eve\n[core] editor=evil" } }),
            ),
            (
                "newline in signing key",
                json!({ "name": "a", "identity": { "signingKey": "k\n" } }),
            ),
            (
                "unknown identity key",
                json!({ "name": "a", "identity": { "token": "ghp_x" } }),
            ),
            (
                "bad avatar url",
                json!({ "name": "a", "avatar": { "kind": "url", "url": "javascript:alert(1)" } }),
            ),
            (
                "avatar url with space",
                json!({ "name": "a", "avatar": { "kind": "url", "url": "https://x/a b" } }),
            ),
            (
                "unknown avatar kind",
                json!({ "name": "a", "avatar": { "kind": "blob" } }),
            ),
            (
                "integration with token",
                json!({ "name": "a", "integrations": [{ "provider": "github", "accountId": "x", "token": "t" }] }),
            ),
            (
                "bad provider",
                json!({ "name": "a", "integrations": [{ "provider": "Git Hub", "accountId": "x" }] }),
            ),
            (
                "duplicate integrations",
                json!({ "name": "a", "integrations": [
                    { "provider": "github", "accountId": "x" },
                    { "provider": "github", "accountId": "x" }
                ] }),
            ),
            (
                "unknown preference",
                json!({ "name": "a", "preferences": { "nope.key": 1 } }),
            ),
            (
                "non profile preference",
                json!({ "name": "a", "preferences": { "commit.templates": [] } }),
            ),
            (
                "invalid preference value",
                json!({ "name": "a", "preferences": { "ui.avatars": "x" } }),
            ),
            (
                "sync without identity",
                json!({ "name": "a", "gitconfigSync": true }),
            ),
            (
                "sync without email",
                json!({ "name": "a", "gitconfigSync": true, "identity": { "name": "N" } }),
            ),
        ];
        for (what, input) in cases {
            let t = make();
            let r = match serde_json::from_value::<NewProfile>(input) {
                Ok(input) => code(t.create(&input)),
                Err(_) => ErrorCode::InvalidArgument,
            };
            assert_eq!(r, ErrorCode::InvalidArgument, "{what}");
            assert_eq!(t.profiles.list().len(), 1, "{what}");
        }
    }

    #[test]
    fn rejects_sync_when_no_git_config_is_available() {
        let t = make();
        let p = t.another(Arc::clone(&t.tabs));
        run(p.load(&o())).unwrap();
        assert_eq!(
            code(run(p.create(&synced("x", "N", "e@x.org"), &o()))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn limits_the_number_of_profiles() {
        let t = make();
        for i in 1..MAX_PROFILES {
            t.create(&NewProfile::named(format!("P{i}"))).unwrap();
        }
        assert_eq!(
            code(t.create(&NewProfile::named("one too many"))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn accepts_a_url_or_file_avatar_and_unicode_identity() {
        let t = make();
        let p = t
            .create(&NewProfile {
                avatar: Some(ProfileAvatar::Url {
                    url: "https://example.org/a.png".into(),
                }),
                identity: Some(identity(Some("Zoë 日本"), Some("zoe@exämple.org"), None)),
                ..NewProfile::named("Avatars")
            })
            .unwrap();
        assert_eq!(
            p.avatar,
            ProfileAvatar::Url {
                url: "https://example.org/a.png".into()
            }
        );
        t.update(
            &p.id,
            &ProfilePatch {
                avatar: Some(ProfileAvatar::File {
                    path: "/home/u/me.png".into(),
                }),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn serialises_concurrent_creates() {
        let t = make();
        let (a, b) = (NewProfile::named("A"), NewProfile::named("B"));
        let rs = join_all::<BoxFuture<'_, Result<Profile>>>(vec![
            Box::pin(t.profiles.create(&a, &CallOptions::default())),
            Box::pin(t.profiles.create(&a, &CallOptions::default())),
            Box::pin(t.profiles.create(&b, &CallOptions::default())),
        ]);
        assert_eq!(
            rs.iter().map(Result::is_ok).collect::<Vec<_>>(),
            [true, false, true]
        );
    }
}

mod update {
    use super::*;

    #[test]
    fn changes_fields_keeps_the_rest_and_bumps_updated_at() {
        let t = make();
        let p = t.create(&work()).unwrap();
        t.h.clock.advance_ms(1000);
        let u = t
            .update(
                "work",
                &ProfilePatch {
                    name: Some("Work 2".into()),
                    identity: Some(identity(Some("Ada"), Some("a@b.org"), None)),
                    ..ProfilePatch::default()
                },
            )
            .unwrap();
        assert_eq!(u.name, "Work 2");
        assert_eq!(u.integrations, p.integrations);
        assert_eq!(u.preferences, p.preferences);
        assert_eq!(u.created_at, p.created_at);
        assert_eq!(u.updated_at, p.updated_at + 1000);
        assert_eq!(t.profiles.get("work"), Some(u));
    }

    #[test]
    fn unknown_id_is_not_found_invalid_patches_change_nothing() {
        let t = make();
        let name = |n: &str| ProfilePatch {
            name: Some(n.into()),
            ..ProfilePatch::default()
        };
        assert_eq!(code(t.update("ghost", &name("x"))), ErrorCode::NotFound);
        t.create(&NewProfile::named("Work")).unwrap();
        assert_eq!(
            code(t.update("work", &name("default"))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(t.update(
                "work",
                &ProfilePatch {
                    preferences: Some(prefs(json!({ "bogus": 1 }))),
                    ..ProfilePatch::default()
                }
            )),
            ErrorCode::InvalidArgument
        );
        assert_eq!(t.profiles.get("work").unwrap().name, "Work");
    }

    #[test]
    fn may_keep_its_own_name() {
        let t = make();
        t.create(&NewProfile::named("Work")).unwrap();
        t.update(
            "work",
            &ProfilePatch {
                name: Some("WORK".into()),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn updating_the_active_profile_applies_its_preferences_immediately() {
        let t = make();
        let with = |v| ProfilePatch {
            preferences: Some(prefs(v)),
            ..ProfilePatch::default()
        };
        t.update(
            DEFAULT_PROFILE_ID,
            &with(json!({ "ui.theme": "high-contrast" })),
        )
        .unwrap();
        assert_eq!(t.theme(), "high-contrast");
        t.update(DEFAULT_PROFILE_ID, &with(json!({}))).unwrap();
        assert_eq!(t.theme(), "dark");
    }

    #[test]
    fn updating_an_inactive_profile_does_not_touch_settings_or_git_config() {
        let t = make();
        t.create(&synced("Work", "N", "n@x.org")).unwrap();
        t.update(
            "work",
            &ProfilePatch {
                preferences: Some(prefs(json!({ "ui.theme": "light" }))),
                identity: Some(identity(Some("M"), Some("m@x.org"), None)),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
        assert_eq!(t.theme(), "dark");
        assert!(t.git.log().is_empty());
    }

    #[test]
    fn syncs_the_identity_for_the_active_profile_with_sync_and_rolls_back_when_saving_fails() {
        let t = make_with(MakeOpts {
            git: Some(orig_git()),
            ..MakeOpts::default()
        });
        t.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                identity: Some(identity(Some("Sync"), Some("s@x.org"), None)),
                gitconfig_sync: Some(true),
                ..ProfilePatch::default()
            },
        )
        .unwrap();
        assert_eq!(t.git.value("user.name").as_deref(), Some("Sync"));
        t.store().fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        let r = t.update(
            DEFAULT_PROFILE_ID,
            &ProfilePatch {
                identity: Some(identity(Some("Other"), Some("o@x.org"), None)),
                ..ProfilePatch::default()
            },
        );
        assert_eq!(code(r), ErrorCode::Io);
        assert_eq!(t.git.value("user.name").as_deref(), Some("Sync"));
        assert_eq!(
            t.profiles.active().unwrap().identity.name.as_deref(),
            Some("Sync")
        );
    }

    #[test]
    fn turning_sync_on_requires_a_name_and_email() {
        let t = make();
        assert_eq!(
            code(t.update(
                DEFAULT_PROFILE_ID,
                &ProfilePatch {
                    gitconfig_sync: Some(true),
                    ..ProfilePatch::default()
                }
            )),
            ErrorCode::InvalidArgument
        );
    }
}

mod switch {
    use super::*;

    #[test]
    fn saves_the_current_tabs_restores_the_target_tabs_and_applies_preferences() {
        let t = make_with(MakeOpts {
            tabs: Some(FakeTabs::with(vec![tab("/a", 0), tab("/b", 1)])),
            ..MakeOpts::default()
        });
        t.create(&work()).unwrap();
        let r = t.switch("work").unwrap();
        assert_eq!(r.id, "work");
        assert_eq!(t.active_id().as_deref(), Some("work"));
        assert!(t.tabs.paths().is_empty());
        assert_eq!(
            tab_paths(&t.profiles.get(DEFAULT_PROFILE_ID).unwrap().tabs),
            ["/a", "/b"]
        );
        assert_eq!(t.theme(), "light");
        assert_eq!(
            t.last_event(),
            Some((ProfileChangeKind::Switched, "work".to_owned()))
        );

        *t.tabs.tabs.lock().unwrap() = vec![tab("/w1", 0)];
        t.switch(DEFAULT_PROFILE_ID).unwrap();
        assert_eq!(t.tabs.paths(), ["/a", "/b"]);
        assert_eq!(t.theme(), "dark");
        t.switch("work").unwrap();
        assert_eq!(t.tabs.paths(), ["/w1"]);
    }

    #[test]
    fn persists_tabs_across_a_restart() {
        let t = make_with(MakeOpts {
            tabs: Some(FakeTabs::with(vec![tab("/a", 0)])),
            ..MakeOpts::default()
        });
        t.create(&NewProfile::named("Work")).unwrap();
        t.switch("work").unwrap();
        let p2 = t.another(Arc::new(FakeTabs::default()));
        run(p2.load(&o())).unwrap();
        assert_eq!(p2.active().unwrap().id, "work");
        assert_eq!(tab_paths(&p2.get(DEFAULT_PROFILE_ID).unwrap().tabs), ["/a"]);
    }

    #[test]
    fn switching_to_the_active_profile_is_a_no_op() {
        let t = make();
        let writes = t.store().writes().len();
        t.switch(DEFAULT_PROFILE_ID).unwrap();
        assert_eq!(t.store().writes().len(), writes);
        assert_eq!(t.tabs.set_calls(), 0);
    }

    #[test]
    fn unknown_id_is_not_found_and_changes_nothing() {
        let t = make();
        assert_eq!(code(t.switch("ghost")), ErrorCode::NotFound);
        assert_eq!(t.tabs.set_calls(), 0);
    }

    #[test]
    fn syncs_the_identity_of_the_target_profile_to_the_global_git_config() {
        let t = make_with(MakeOpts {
            git: Some(git_with(&[
                ("user.name", "Orig"),
                ("user.email", "orig@x.org"),
                ("user.signingkey", "OLD"),
            ])),
            ..MakeOpts::default()
        });
        t.create(&synced("Work", "Ada", "ada@work.example"))
            .unwrap();
        t.switch("work").unwrap();
        assert_eq!(
            entries(&t.git),
            pairs(&[("user.name", "Ada"), ("user.email", "ada@work.example")])
        );
    }

    #[test]
    fn does_not_touch_the_git_config_for_profiles_without_sync() {
        let t = make();
        t.create(&NewProfile {
            identity: Some(identity(Some("P"), Some("p@x.org"), None)),
            ..NewProfile::named("Plain")
        })
        .unwrap();
        t.switch("plain").unwrap();
        assert!(t.git.log().is_empty());
    }

    #[test]
    fn rolls_everything_back_when_restoring_the_tabs_fails() {
        let t = make_with(MakeOpts {
            git: Some(orig_git()),
            tabs: Some(FakeTabs::with(vec![tab("/a", 0)])),
        });
        t.create(&NewProfile {
            preferences: Some(prefs(json!({ "ui.theme": "light" }))),
            ..synced("Work", "Ada", "ada@work.example")
        })
        .unwrap();
        *t.tabs.fail_set.lock().unwrap() = Some(AppError::new(
            ErrorCode::Io,
            Message::new("x", "tabs failed"),
        ));
        assert_eq!(code(t.switch("work")), ErrorCode::Io);
        assert_eq!(t.active_id().as_deref(), Some(DEFAULT_PROFILE_ID));
        assert!(t.profiles.get(DEFAULT_PROFILE_ID).unwrap().tabs.is_empty());
        assert_eq!(
            entries(&t.git),
            pairs(&[("user.name", "Orig"), ("user.email", "orig@x.org")])
        );
        assert_eq!(t.theme(), "dark");
        assert_eq!(t.tabs.paths(), ["/a"]);
        assert_eq!(
            stored(t.store(), NAME).unwrap()["activeId"],
            json!(DEFAULT_PROFILE_ID)
        );
    }

    #[test]
    fn leaves_everything_unchanged_when_the_git_config_sync_fails() {
        let t = make_with(MakeOpts {
            git: Some(orig_git()),
            tabs: Some(FakeTabs::with(vec![tab("/a", 0)])),
        });
        t.create(&synced("Work", "Ada", "ada@work.example"))
            .unwrap();
        t.git.fail_on(GitOp::Set, "user.email");
        assert_eq!(code(t.switch("work")), ErrorCode::Io);
        t.git.clear_failure();
        assert_eq!(t.active_id().as_deref(), Some(DEFAULT_PROFILE_ID));
        assert_eq!(t.tabs.set_calls(), 0);
        assert_eq!(t.git.value("user.name").as_deref(), Some("Orig"));
        assert_eq!(t.git.value("user.email").as_deref(), Some("orig@x.org"));
    }

    #[test]
    fn restores_git_config_when_saving_the_profile_document_fails() {
        let t = make_with(MakeOpts {
            git: Some(orig_git()),
            ..MakeOpts::default()
        });
        t.create(&synced("Work", "Ada", "ada@work.example"))
            .unwrap();
        t.store().fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        assert_eq!(code(t.switch("work")), ErrorCode::Io);
        assert_eq!(t.git.value("user.name").as_deref(), Some("Orig"));
        assert_eq!(t.tabs.set_calls(), 0);
    }

    #[test]
    fn is_cancellable_before_any_change() {
        let t = make();
        t.create(&synced("Work", "A", "a@x.org")).unwrap();
        assert_eq!(
            code(run(t.profiles.switch("work", &cancelled()))),
            ErrorCode::Cancelled
        );
        assert!(t.git.log().is_empty());
        assert_eq!(t.active_id().as_deref(), Some(DEFAULT_PROFILE_ID));
    }

    #[test]
    fn serialises_concurrent_switches_the_last_one_wins_and_tabs_are_never_lost() {
        let t = make_with(MakeOpts {
            tabs: Some(FakeTabs::with(vec![tab("/a", 0)])),
            ..MakeOpts::default()
        });
        t.create(&NewProfile::named("One")).unwrap();
        t.create(&NewProfile::named("Two")).unwrap();
        let rs = join_all::<BoxFuture<'_, Result<Profile>>>(vec![
            Box::pin(t.profiles.switch("one", &CallOptions::default())),
            Box::pin(t.profiles.switch("two", &CallOptions::default())),
            Box::pin(
                t.profiles
                    .switch(DEFAULT_PROFILE_ID, &CallOptions::default()),
            ),
        ]);
        assert!(rs.iter().all(Result::is_ok));
        assert_eq!(t.active_id().as_deref(), Some(DEFAULT_PROFILE_ID));
        assert_eq!(t.tabs.paths(), ["/a"]);
    }
}

mod remove {
    use super::*;

    #[test]
    fn removes_an_inactive_profile() {
        let t = make();
        t.create(&NewProfile::named("Work")).unwrap();
        run(t.profiles.remove("work", &o())).unwrap();
        assert!(t.profiles.get("work").is_none());
        assert_eq!(
            t.last_event(),
            Some((ProfileChangeKind::Removed, "work".to_owned()))
        );
    }

    #[test]
    fn refuses_the_active_profile_and_unknown_ids() {
        let t = make();
        assert_eq!(
            code(run(t.profiles.remove(DEFAULT_PROFILE_ID, &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(t.profiles.remove("ghost", &o()))),
            ErrorCode::NotFound
        );
        assert_eq!(t.profiles.list().len(), 1);
    }
}

mod external_changes_and_disposal {
    use super::*;

    #[test]
    fn reloads_when_another_process_changes_the_document_and_re_applies_preferences() {
        let t = make();
        let mut doc = stored(t.store(), NAME).unwrap();
        if let Some(Value::Array(list)) = doc.get_mut("profiles") {
            for p in list {
                p["preferences"] = json!({ "ui.theme": "light" });
            }
        }
        t.store().simulate_external_change(NAME, Some(&doc));
        run(t.profiles.reload_pending());
        assert_eq!(t.theme(), "light");
        assert_eq!(
            t.last_event().map(|e| e.0),
            Some(ProfileChangeKind::Reloaded)
        );
    }

    #[test]
    fn stops_after_dispose() {
        let t = make();
        t.profiles.dispose();
        t.profiles.dispose();
        t.store().simulate_external_change(
            NAME,
            Some(&json!({ "schemaVersion": 1, "activeId": "default", "profiles": [] })),
        );
        run(t.profiles.reload_pending());
        run(t.profiles.run(CancellationToken::new()));
        assert!(t.events().is_empty());
    }

    #[test]
    fn a_throwing_listener_does_not_break_the_operation() {
        let t = make();
        let logger = RecordingLogger::new();
        let _g = logger.install();
        let _bug = t.profiles.events().on(|_| panic!("bug"));
        assert!(t.create(&NewProfile::named("Zed")).is_ok());
        assert_eq!(logger.find("profile listener threw").len(), 1);
    }
}

mod profile_builder {
    use super::*;

    #[test]
    fn builds_a_plain_description_and_does_not_share_state_between_builds() {
        let b = ProfileBuilder::new("A")
            .integration("github", "1")
            .preference("ui.theme", json!("light"))
            .sync_git_config(true);
        let first = b.build();
        let b = b
            .integration("gitlab", "2")
            .preference("ui.avatars", json!("initials"))
            .name("B");
        let second = b.build();
        assert_eq!(first.integrations.as_ref().map(Vec::len), Some(1));
        assert_eq!(
            first.preferences.clone().map(Value::Object),
            Some(json!({ "ui.theme": "light" }))
        );
        assert_eq!(first.gitconfig_sync, Some(true));
        assert_eq!(second.name, "B");
        assert_eq!(second.integrations.as_ref().map(Vec::len), Some(2));
        assert_eq!(
            ProfileBuilder::new("X")
                .avatar(ProfileAvatar::Initials)
                .build()
                .avatar,
            Some(ProfileAvatar::Initials)
        );
        let plain = serde_json::to_value(ProfileBuilder::new("X").build()).unwrap();
        assert!(plain.get("gitconfigSync").is_none());
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn event_names_and_json_match_ts() {
        let e = ProfileEvent::Changed {
            kind: ProfileChangeKind::Created,
            id: "x".into(),
        };
        assert_eq!(e.name(), "profile.changed");
        assert_eq!(
            serde_json::to_value([
                ProfileChangeKind::Created,
                ProfileChangeKind::Updated,
                ProfileChangeKind::Switched,
                ProfileChangeKind::Removed,
                ProfileChangeKind::Reloaded,
            ])
            .unwrap(),
            json!(["created", "updated", "switched", "removed", "reloaded"])
        );
    }

    #[test]
    fn the_stored_document_matches_the_ts_shape() {
        let t = make();
        let doc = stored(t.store(), NAME).unwrap();
        let at = doc["profiles"][0]["createdAt"].clone();
        assert_eq!(
            doc,
            json!({
                "schemaVersion": 2,
                "activeId": "default",
                "profiles": [{
                    "id": "default",
                    "name": "Default",
                    "identity": {},
                    "avatar": { "kind": "initials" },
                    "integrations": [],
                    "preferences": {},
                    "tabs": [],
                    "gitconfigSync": false,
                    "createdAt": at,
                    "updatedAt": at
                }]
            })
        );
    }

    #[test]
    fn run_reloads_until_cancelled() {
        let t = make();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let store = Arc::clone(t.store());
        let profiles = Arc::clone(&t.profiles);
        let h = &t;
        run(async move {
            let driver = async {
                let mut doc = stored(&store, NAME).unwrap();
                doc["profiles"][0]["preferences"] = json!({ "ui.theme": "light" });
                store.simulate_external_change(NAME, Some(&doc));
                for _ in 0..4 {
                    futures_lite::future::yield_now().await;
                }
                assert_eq!(h.theme(), "light");
                token.cancel();
            };
            futures_lite::future::zip(profiles.run(cancel), driver).await;
        });
    }

    #[test]
    fn the_app_state_service_is_a_tabs_store() {
        fn tabs_store<X: TabsStore>() {}
        fn send_sync<X: Send + Sync>() {}
        tabs_store::<AppStateService>();
        send_sync::<ProfileService>();
        let t = make();
        assert!(format!("{:?}", t.profiles).contains("ProfileService"));
        let deps = ProfileServiceDeps {
            store: Arc::clone(t.store()) as Arc<dyn DocumentStorePort>,
            clock: Arc::clone(&t.h.clock) as Arc<dyn ClockPort>,
            tabs: Arc::clone(&t.tabs) as Arc<dyn TabsStore>,
            settings: None,
            git_config: None,
        };
        assert!(format!("{deps:?}").contains("ProfileServiceDeps"));
    }

    #[test]
    fn a_second_instance_sees_the_changes_of_the_first_after_a_reload() {
        let t = make();
        let other_settings = settings_harness(HarnessOptions {
            store: Some(Arc::clone(t.store())),
            ..HarnessOptions::default()
        });
        drop(other_settings);
        let p2 = t.another(Arc::new(FakeTabs::default()));
        run(p2.load(&o())).unwrap();
        t.create(&NewProfile::named("Work")).unwrap();
        run(p2.reload_pending());
        assert!(p2.get("work").is_some());
    }
}
