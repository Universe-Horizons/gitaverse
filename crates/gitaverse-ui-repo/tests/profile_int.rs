//! The active profile through the real core and real git (F-141), in the isolated environment
//! (its temporary `HOME` holds the pinned global config with the fixture identity; the
//! developer's own config is never read or written): the profile view, saving with the git
//! config sync, git's precedence for a repository with its own email, the field of a refused
//! save, and the bridge's `profile.changed` forwarding.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_ui_model::{
    BridgeEvent, GitBridge, GitIdentity, ProfileEdit, ProfileField, RepoIdentityOverride, RepoOp,
};
use gitaverse_ui_repo::{NoWindow, RepoBridge, make_author};
use support::{boot, eventually, o, ok, path_of, run, scenario, write};

const FIXTURE_NAME: &str = "Fixture User";
const FIXTURE_EMAIL: &str = "fixture@example.com";

fn fixture_identity() -> GitIdentity {
    GitIdentity {
        name: Some(FIXTURE_NAME.to_owned()),
        email: Some(FIXTURE_EMAIL.to_owned()),
        signing_key: None,
    }
}

fn alex(sync: bool) -> ProfileEdit {
    ProfileEdit {
        display_name: " Alex Example ".to_owned(),
        git_name: "Alex Example".to_owned(),
        git_email: "alex@example.com".to_owned(),
        signing_key: String::new(),
        gitconfig_sync: sync,
    }
}

/// `git <args>` in `repo`, outside the code under test.
fn git(iso: &IsolatedGitEnv, repo: &Repo, args: &[&str]) -> String {
    iso.run_ok(repo.path(), args).stdout_text()
}

fn last_author(iso: &IsolatedGitEnv, repo: &Repo) -> String {
    git(iso, repo, &["log", "-1", "--format=%an <%ae>|%cn <%ce>"])
}

#[test]
fn the_profile_shows_the_seeded_fixture_identity_with_initials_and_colour() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let v = ok(b.service.profile(&o()).await);
        assert_eq!(v.id, "default");
        assert_eq!(v.display_name, FIXTURE_NAME);
        assert_eq!(v.initials, "FU");
        assert_eq!(v.color, make_author(FIXTURE_NAME, FIXTURE_EMAIL).color);
        assert_eq!(v.identity, fixture_identity());
        assert!(v.gitconfig_sync);
        assert!(v.identity_complete());
        assert_eq!(v.global, fixture_identity());
        b.dispose().await;
    });
}

#[test]
fn a_synced_save_writes_the_global_config_and_the_next_commit_uses_it() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let v = ok(b.service.profile(&o()).await);
        let saved = b
            .service
            .save_profile(&v.id, &alex(true), &o())
            .await
            .unwrap();
        assert_eq!(saved.display_name, "Alex Example");
        assert_eq!(saved.initials, "AE");
        assert_eq!(
            saved.color,
            make_author("Alex Example", "alex@example.com").color
        );
        let alex_identity = GitIdentity {
            name: Some("Alex Example".to_owned()),
            email: Some("alex@example.com".to_owned()),
            signing_key: None,
        };
        assert_eq!(saved.identity, alex_identity);
        assert_eq!(saved.global, alex_identity);
        assert_eq!(
            iso.run_ok(iso.root(), &["config", "--global", "user.email"])
                .stdout_text(),
            "alex@example.com"
        );

        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        write(&repo, "README.md", "edited\n");
        let id = snap.repo_id.clone();
        let stage = RepoOp::Stage {
            paths: gitaverse_ui_model::PathSet::All,
        };
        let service = &b.service;
        eventually(|| {
            let id = id.clone();
            async move { !ok(service.status_snapshot(&id, &o()).await).wip.is_empty() }
        })
        .await;
        ok(b.service.run(&id, &stage, &o()).await);
        let commit = RepoOp::Commit {
            message: "As Alex".to_owned(),
            amend: false,
            no_verify: false,
        };
        ok(b.service.run(&id, &commit, &o()).await);
        assert_eq!(
            last_author(&iso, &repo),
            "Alex Example <alex@example.com>|Alex Example <alex@example.com>"
        );
        b.dispose().await;
    });
}

#[test]
fn a_repository_with_its_own_email_keeps_it_after_a_synced_save() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    git(&iso, &repo, &["config", "user.email", "alex@repo.example"]);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let v = ok(b.service.profile(&o()).await);
        b.service
            .save_profile(&v.id, &alex(true), &o())
            .await
            .unwrap();
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        assert_eq!(
            ok(b.service.repo_identity_override(&snap.repo_id, &o()).await),
            Some(RepoIdentityOverride {
                name: None,
                email: Some("alex@repo.example".to_owned()),
            })
        );
        // git's precedence: the repository's email, the global (profile) name.
        let id = snap.repo_id.clone();
        write(&repo, "README.md", "edited\n");
        let service = &b.service;
        eventually(|| {
            let id = id.clone();
            async move { !ok(service.status_snapshot(&id, &o()).await).wip.is_empty() }
        })
        .await;
        let stage = RepoOp::Stage {
            paths: gitaverse_ui_model::PathSet::All,
        };
        ok(b.service.run(&id, &stage, &o()).await);
        let commit = RepoOp::Commit {
            message: "In a repository with its own email".to_owned(),
            amend: false,
            no_verify: false,
        };
        ok(b.service.run(&id, &commit, &o()).await);
        assert_eq!(
            last_author(&iso, &repo),
            "Alex Example <alex@repo.example>|Alex Example <alex@repo.example>"
        );
        b.dispose().await;
    });
}

#[test]
fn a_repository_without_its_own_identity_has_no_override() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        assert_eq!(
            ok(b.service.repo_identity_override(&snap.repo_id, &o()).await),
            None
        );
        b.dispose().await;
    });
}

#[test]
fn an_invalid_email_is_refused_at_the_email_field_and_nothing_changes() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let v = ok(b.service.profile(&o()).await);
        let edit = ProfileEdit {
            git_email: "alex at example.com".to_owned(),
            ..alex(true)
        };
        let e = b
            .service
            .save_profile(&v.id, &edit, &o())
            .await
            .unwrap_err();
        assert_eq!(e.field, Some(ProfileField::GitEmail));
        assert_eq!(
            e.message,
            "The profile identity is not valid: email: not an email address"
        );
        assert_eq!(
            iso.run_ok(iso.root(), &["config", "--global", "user.email"])
                .stdout_text(),
            FIXTURE_EMAIL
        );
        assert_eq!(ok(b.service.profile(&o()).await), v);
        b.dispose().await;
    });
}

#[test]
fn turning_the_sync_off_leaves_the_global_config_alone() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let v = ok(b.service.profile(&o()).await);
        let saved = b
            .service
            .save_profile(&v.id, &alex(false), &o())
            .await
            .unwrap();
        assert!(!saved.gitconfig_sync);
        assert_eq!(saved.global, fixture_identity());
        b.dispose().await;
    });
}

#[test]
fn the_bridge_forwards_profile_changes() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let bridge = RepoBridge::for_core(&b.rc.core, Arc::new(NoWindow));
        let seen = Arc::new(Mutex::new(0_usize));
        let count = Arc::clone(&seen);
        let _sub = bridge.subscribe(Box::new(move |e| {
            if *e == BridgeEvent::ProfileChanged {
                *count.lock().unwrap() += 1;
            }
        }));
        let v = ok(bridge.profile(o()).await);
        assert_eq!(v.display_name, FIXTURE_NAME);
        let saved = bridge
            .save_profile(v.id.clone(), alex(false), o())
            .await
            .unwrap();
        assert_eq!(saved.display_name, "Alex Example");
        let seen = &seen;
        eventually(|| async move { *seen.lock().unwrap() > 0 }).await;
        b.dispose().await;
    });
}
