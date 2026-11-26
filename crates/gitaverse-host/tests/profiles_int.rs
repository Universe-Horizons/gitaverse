//! The profiles' access to the global git config (F-141) against real git, in the isolated
//! environment (its temporary `HOME` holds the pinned global config; the developer's own config
//! is never read or written): `HostGlobalGitConfig` get/set/unset, its key allowlist, and a
//! booted core seeding the default profile from the fixture identity.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::Spawner;
use gitaverse_application::{
    DEFAULT_PROFILE_ID, GlobalGitConfig, ProfileIdentity, ProfilePatch, ProfileSigningFormat,
};
use gitaverse_host::HostGlobalGitConfig;
use gitaverse_host::test_support::{RealCore, boot_real_core};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use support::features::parts;
use support::run;

const FIXTURE_NAME: &str = "Fixture User";
const FIXTURE_EMAIL: &str = "fixture@example.com";

async fn boot(iso: &IsolatedGitEnv, spawn: &Spawner) -> RealCore {
    boot_real_core(parts(iso), Arc::clone(spawn), |_| {}).await
}

async fn dispose(rc: RealCore) {
    rc.core.dispose().await;
    let _ = std::fs::remove_dir_all(&rc.app_data_dir);
}

fn config_of(rc: &RealCore) -> HostGlobalGitConfig {
    HostGlobalGitConfig::new(
        rc.core.deps.installation.clone(),
        Arc::clone(&rc.core.deps.runner),
    )
}

/// `git config --global --get key` in the isolated environment, outside the code under test.
fn global(iso: &IsolatedGitEnv, key: &str) -> Option<String> {
    let r = iso.run(iso.root(), &["config", "--global", "--get", key]);
    (r.code == 0).then(|| r.stdout_text())
}

#[test]
fn get_set_and_unset_round_trip_in_the_global_config() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let rc = boot(&iso, &spawn).await;
        let git = config_of(&rc);
        let o = CallOptions::default();
        assert_eq!(
            git.get("user.name", &o).await.unwrap().as_deref(),
            Some(FIXTURE_NAME)
        );
        assert_eq!(git.get("user.signingkey", &o).await.unwrap(), None);

        git.set("user.name", "Alex Example", &o).await.unwrap();
        git.set("user.signingkey", "ABC 123", &o).await.unwrap();
        assert_eq!(global(&iso, "user.name").as_deref(), Some("Alex Example"));
        assert_eq!(
            git.get("user.signingkey", &o).await.unwrap().as_deref(),
            Some("ABC 123")
        );

        git.unset("user.signingkey", &o).await.unwrap();
        assert_eq!(global(&iso, "user.signingkey"), None);
        // Unsetting a key that is not set succeeds.
        git.unset("user.signingkey", &o).await.unwrap();
        dispose(rc).await;
    });
}

#[test]
fn set_replaces_a_key_that_the_global_config_holds_more_than_once() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let rc = boot(&iso, &spawn).await;
        let git = config_of(&rc);
        let o = CallOptions::default();
        let added = iso.run(
            iso.root(),
            &["config", "--global", "--add", "user.name", "Second Fixture"],
        );
        assert_eq!(added.code, 0);
        // The last value wins on read, as in git.
        assert_eq!(
            git.get("user.name", &o).await.unwrap().as_deref(),
            Some("Second Fixture")
        );

        git.set("user.name", "Alex Example", &o).await.unwrap();
        let all = iso.run(
            iso.root(),
            &["config", "--global", "--get-all", "user.name"],
        );
        assert_eq!(all.code, 0);
        assert_eq!(all.stdout_text(), "Alex Example");
        dispose(rc).await;
    });
}

#[test]
fn only_the_identity_keys_can_be_written() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let rc = boot(&iso, &spawn).await;
        let git = config_of(&rc);
        let o = CallOptions::default();
        for key in ["core.editor", "credential.helper", "user"] {
            assert_eq!(
                git.set(key, "x", &o).await.unwrap_err().code(),
                ErrorCode::InvalidArgument,
                "{key}"
            );
            assert_eq!(
                git.unset(key, &o).await.unwrap_err().code(),
                ErrorCode::InvalidArgument,
                "{key}"
            );
        }
        assert_eq!(
            git.set("user.name", "a\0b", &o).await.unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(global(&iso, "core.editor").as_deref(), Some("true"));
        assert_eq!(global(&iso, "user.name").as_deref(), Some(FIXTURE_NAME));
        dispose(rc).await;
    });
}

#[test]
fn a_booted_core_seeds_the_default_profile_from_the_global_identity() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let rc = boot(&iso, &spawn).await;
        let profiles = &rc.core.deps.features.productivity.profiles;
        let p = profiles.active().unwrap();
        assert_eq!(p.id, DEFAULT_PROFILE_ID);
        assert_eq!(p.name, FIXTURE_NAME);
        assert_eq!(
            p.identity,
            ProfileIdentity {
                name: Some(FIXTURE_NAME.to_owned()),
                email: Some(FIXTURE_EMAIL.to_owned()),
                signing_key: None,
                ..ProfileIdentity::default()
            }
        );
        assert!(p.gitconfig_sync);
        // Seeding writes nothing: the global config is as it was.
        assert_eq!(global(&iso, "user.name").as_deref(), Some(FIXTURE_NAME));

        // The sync now works through the host's git config.
        profiles
            .update(
                DEFAULT_PROFILE_ID,
                &ProfilePatch {
                    identity: Some(ProfileIdentity {
                        name: Some("Alex Example".to_owned()),
                        email: Some("alex@example.com".to_owned()),
                        signing_key: None,
                        ..ProfileIdentity::default()
                    }),
                    ..ProfilePatch::default()
                },
                &CallOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(global(&iso, "user.name").as_deref(), Some("Alex Example"));
        assert_eq!(
            global(&iso, "user.email").as_deref(),
            Some("alex@example.com")
        );

        // Signing with an SSH key also writes gpg.format; switching to GPG clears it.
        let ssh = ProfileIdentity {
            name: Some("Alex Example".to_owned()),
            email: Some("alex@example.com".to_owned()),
            signing_format: Some(ProfileSigningFormat::Ssh),
            ssh_private_key: Some("/home/alex/.ssh/id_ed25519".to_owned()),
            ssh_public_key: Some("/home/alex/.ssh/id_ed25519.pub".to_owned()),
            ..ProfileIdentity::default()
        };
        let o = CallOptions::default();
        let patch = |identity: ProfileIdentity| ProfilePatch {
            identity: Some(identity),
            ..ProfilePatch::default()
        };
        profiles
            .update(DEFAULT_PROFILE_ID, &patch(ssh.clone()), &o)
            .await
            .unwrap();
        assert_eq!(
            global(&iso, "user.signingkey").as_deref(),
            Some("/home/alex/.ssh/id_ed25519.pub")
        );
        assert_eq!(global(&iso, "gpg.format").as_deref(), Some("ssh"));
        let gpg = ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Openpgp),
            signing_key: Some("3AA5C34371567BD2".to_owned()),
            ..ssh
        };
        profiles
            .update(DEFAULT_PROFILE_ID, &patch(gpg), &o)
            .await
            .unwrap();
        assert_eq!(global(&iso, "gpg.format"), None);
        assert_eq!(
            global(&iso, "user.signingkey").as_deref(),
            Some("3AA5C34371567BD2")
        );
        dispose(rc).await;
    });
}
