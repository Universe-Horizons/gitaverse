//! Port of `settings/global-git-config.test.ts`.

use std::sync::Mutex;

use gitaverse_domain::ConfigEntry;
use gitaverse_kernel::ErrorCode;
use serde_json::json;

use super::*;
use crate::test_support::{FakeGitConfig, GitOp, code, o, run};

fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn identity(name: &str, email: &str, key: Option<&str>) -> SyncedIdentity {
    SyncedIdentity {
        name: name.into(),
        email: email.into(),
        signing_key: key.map(Into::into),
        gpg_format: GpgFormatChange::Keep,
    }
}

mod apply_identity_ {
    use super::*;

    #[test]
    fn sets_name_and_email_removes_a_missing_signing_key_and_returns_the_previous_values() {
        let git = FakeGitConfig::with(&[
            ("user.name", "Old"),
            ("user.email", "old@example.com"),
            ("user.signingkey", "OLDKEY"),
        ]);
        let m = run(apply_identity(
            &git,
            &identity("New", "new@example.com", None),
            &o(),
        ))
        .unwrap();
        assert_eq!(
            m,
            IdentityMemento {
                user_name: Some("Old".into()),
                user_email: Some("old@example.com".into()),
                user_signing_key: Some("OLDKEY".into()),
                gpg_format: None,
            }
        );
        assert_eq!(
            git.entries(),
            kv(&[("user.name", "New"), ("user.email", "new@example.com")])
        );
    }

    #[test]
    fn sets_the_signing_key_when_given() {
        let git = FakeGitConfig::default();
        run(apply_identity(
            &git,
            &identity("N", "e@x.org", Some("ABC123")),
            &o(),
        ))
        .unwrap();
        assert_eq!(git.value("user.signingkey").as_deref(), Some("ABC123"));
    }

    #[test]
    fn skips_writes_for_values_that_are_already_right() {
        let git = FakeGitConfig::with(&[("user.name", "N"), ("user.email", "e@x.org")]);
        run(apply_identity(&git, &identity("N", "e@x.org", None), &o())).unwrap();
        assert!(git.log().is_empty());
    }

    #[test]
    fn refuses_an_identity_without_name_or_email_before_writing() {
        let git = FakeGitConfig::default();
        assert_eq!(
            code(run(apply_identity(
                &git,
                &identity("", "e@x.org", None),
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert!(git.log().is_empty());
    }

    #[test]
    fn restores_the_previous_config_when_a_write_fails_part_way() {
        let git = FakeGitConfig::with(&[("user.name", "Old"), ("user.email", "old@example.com")]);
        git.fail_on(GitOp::Set, "user.email");
        let r = run(apply_identity(
            &git,
            &identity("New", "new@example.com", None),
            &o(),
        ));
        assert_eq!(code(r), ErrorCode::Io);
        git.clear_failure();
        assert_eq!(
            git.entries(),
            kv(&[("user.name", "Old"), ("user.email", "old@example.com")])
        );
    }

    #[test]
    fn propagates_read_failures_without_writing() {
        let git = FakeGitConfig::default();
        git.fail_on(GitOp::Get, "user.email");
        assert_eq!(
            code(run(apply_identity(
                &git,
                &identity("N", "e@x.org", None),
                &o()
            ))),
            ErrorCode::Io
        );
        assert!(git.log().is_empty());
    }
}

mod gpg_format_ {
    use super::*;

    fn with_format(key: Option<&str>, change: GpgFormatChange) -> SyncedIdentity {
        SyncedIdentity {
            gpg_format: change,
            ..identity("N", "e@x.org", key)
        }
    }

    #[test]
    fn captures_all_four_keys() {
        let git = FakeGitConfig::with(&[("gpg.format", "x509")]);
        let m = run(apply_identity(
            &git,
            &with_format(None, GpgFormatChange::Keep),
            &o(),
        ))
        .unwrap();
        assert_eq!(m.gpg_format.as_deref(), Some("x509"));
        assert_eq!(IDENTITY_CONFIG_KEYS.len(), 4);
        assert_eq!(IdentityConfigKey::GpgFormat.as_str(), "gpg.format");
    }

    #[test]
    fn keep_never_writes_gpg_format() {
        let git = FakeGitConfig::with(&[("user.name", "N"), ("user.email", "e@x.org")]);
        run(apply_identity(
            &git,
            &with_format(None, GpgFormatChange::Keep),
            &o(),
        ))
        .unwrap();
        assert!(git.log().is_empty());
        assert_eq!(git.value("gpg.format"), None);
    }

    #[test]
    fn set_ssh_writes_ssh_with_the_key_and_is_undone_by_restore() {
        let git = FakeGitConfig::default();
        let m = run(apply_identity(
            &git,
            &with_format(Some("/k/id.pub"), GpgFormatChange::SetSsh),
            &o(),
        ))
        .unwrap();
        assert_eq!(git.value("gpg.format").as_deref(), Some("ssh"));
        assert_eq!(git.value("user.signingkey").as_deref(), Some("/k/id.pub"));
        run(restore_identity(&git, &m)).unwrap();
        assert_eq!(git.entries(), kv(&[]));
    }

    #[test]
    fn clear_ssh_unsets_only_an_ssh_value() {
        for (before, after) in [("ssh", None), ("SSH", None), ("x509", Some("x509"))] {
            let git = FakeGitConfig::with(&[("gpg.format", before)]);
            run(apply_identity(
                &git,
                &with_format(Some("KEYID"), GpgFormatChange::ClearSsh),
                &o(),
            ))
            .unwrap();
            assert_eq!(git.value("gpg.format").as_deref(), after, "{before}");
        }
    }

    #[test]
    fn a_failure_on_gpg_format_restores_the_other_keys() {
        let git = FakeGitConfig::with(&[("user.name", "Old"), ("user.email", "old@x.org")]);
        git.fail_on(GitOp::Set, "gpg.format");
        let r = run(apply_identity(
            &git,
            &with_format(Some("/k/id.pub"), GpgFormatChange::SetSsh),
            &o(),
        ));
        assert_eq!(code(r), ErrorCode::Io);
        git.clear_failure();
        assert_eq!(
            git.entries(),
            kv(&[("user.name", "Old"), ("user.email", "old@x.org")])
        );
    }

    #[test]
    fn an_older_memento_or_synced_identity_without_gpg_format_deserialises() {
        let m: IdentityMemento = serde_json::from_value(json!({
            "user.name": "A", "user.email": null, "user.signingkey": null
        }))
        .unwrap();
        assert_eq!(m.gpg_format, None);
        let s: SyncedIdentity =
            serde_json::from_value(json!({"name": "A", "email": "a@x.org"})).unwrap();
        assert_eq!(s.gpg_format, GpgFormatChange::Keep);
    }

    #[test]
    fn reading_classifies_the_signing_key() {
        use crate::profiles::ProfileSigningFormat;
        let read = |pairs: &[(&str, &str)]| {
            run(read_identity(&FakeGitConfig::with(pairs), &o()))
                .unwrap()
                .0
        };
        let i = read(&[("user.signingkey", "/k/id.pub")]);
        assert_eq!(i.signing_format, Some(ProfileSigningFormat::Ssh));
        assert_eq!(i.ssh_public_key.as_deref(), Some("/k/id.pub"));
        let i = read(&[("user.signingkey", "/k/id"), ("gpg.format", "ssh")]);
        assert_eq!(i.ssh_private_key.as_deref(), Some("/k/id"));
        let i = read(&[("user.signingkey", "3AA5C34371567BD2")]);
        assert_eq!(i.signing_format, Some(ProfileSigningFormat::Openpgp));
        assert_eq!(i.signing_key.as_deref(), Some("3AA5C34371567BD2"));
        assert_eq!(read(&[("gpg.format", "ssh")]).signing_format, None);
    }
}

mod restore_identity_ {
    use super::*;

    #[test]
    fn puts_all_three_keys_back_including_unsetting_keys_that_were_absent() {
        let git = FakeGitConfig::with(&[
            ("user.name", "X"),
            ("user.email", "x@x"),
            ("user.signingkey", "K"),
        ]);
        run(restore_identity(
            &git,
            &IdentityMemento {
                user_name: Some("A".into()),
                user_email: None,
                user_signing_key: None,
                gpg_format: None,
            },
        ))
        .unwrap();
        assert_eq!(git.entries(), kv(&[("user.name", "A")]));
    }

    #[test]
    fn keeps_going_after_a_failure_and_reports_the_first_one() {
        let git = FakeGitConfig::with(&[
            ("user.name", "X"),
            ("user.email", "x@x"),
            ("user.signingkey", "K"),
        ]);
        git.fail_on(GitOp::Set, "user.name");
        let r = run(restore_identity(
            &git,
            &IdentityMemento {
                user_name: Some("A".into()),
                user_email: Some("a@a".into()),
                user_signing_key: None,
                gpg_format: None,
            },
        ));
        assert_eq!(code(r), ErrorCode::Io);
        assert_eq!(git.value("user.email").as_deref(), Some("a@a"));
        assert_eq!(git.value("user.signingkey"), None);
    }
}

/// A `ConfigPort` that lists fixed entries and records writes.
struct ListingConfig {
    entries: Vec<ConfigEntry>,
    calls: Mutex<Vec<String>>,
}

impl ConfigPort for ListingConfig {
    fn list<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        Box::pin(std::future::ready(Ok(self.entries.clone())))
    }

    fn get<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("set {} {key} {value} {scope:?}", repo.id));
        Box::pin(std::future::ready(Ok(())))
    }

    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("unset {} {key} {scope:?}", repo.id));
        Box::pin(std::future::ready(Ok(())))
    }
}

fn entry(value: &str, scope: EntryScope, origin: &str) -> ConfigEntry {
    ConfigEntry {
        key: "user.name".into(),
        value: value.into(),
        scope,
        origin: origin.into(),
    }
}

fn anchor() -> RepositoryInfo {
    serde_json::from_value(json!({
        "id": "anchor",
        "worktree": "/r",
        "gitDir": "/r/.git",
        "commonDir": "/r/.git",
        "isBare": false,
        "isShallow": false,
        "objectFormat": "sha1",
    }))
    .unwrap()
}

#[test]
fn global_git_config_from_port_reads_the_last_global_value_case_insensitively_and_writes_with_the_global_scope()
 {
    let config = Arc::new(ListingConfig {
        entries: vec![
            entry("system", EntryScope::System, "file:/etc/gitconfig"),
            entry("first", EntryScope::Global, "file:/h/.gitconfig"),
            entry("local", EntryScope::Local, "file:.git/config"),
            entry("second", EntryScope::Global, "file:/h/.config/git/config"),
        ],
        calls: Mutex::new(Vec::new()),
    });
    let git = global_git_config_from_port(Arc::clone(&config) as Arc<dyn ConfigPort>, anchor());
    assert_eq!(
        run(git.get("User.Name", &o())).unwrap().as_deref(),
        Some("second")
    );
    assert_eq!(run(git.get("user.email", &o())).unwrap(), None);
    run(git.set("user.name", "v", &o())).unwrap();
    run(git.unset("user.email", &o())).unwrap();
    assert_eq!(
        *config.calls.lock().unwrap(),
        [
            "set anchor user.name v Global",
            "unset anchor user.email Global"
        ]
    );
    assert!(format!("{git:?}").contains("anchor"));
}

mod read_identity_ {
    use super::*;

    fn read(git: &FakeGitConfig) -> ProfileIdentity {
        run(read_identity(git, &o())).unwrap().0
    }

    fn dropped(git: &FakeGitConfig) -> bool {
        run(read_identity(git, &o())).unwrap().1
    }

    #[test]
    fn reads_and_trims_the_three_keys_without_writing() {
        let git = FakeGitConfig::with(&[
            ("user.name", "  Alex Example \t"),
            ("user.email", " alex@example.com\n"),
            ("user.signingkey", " ABC123 "),
        ]);
        assert_eq!(
            read(&git),
            ProfileIdentity {
                name: Some("Alex Example".into()),
                email: Some("alex@example.com".into()),
                signing_key: Some("ABC123".into()),
                signing_format: Some(crate::profiles::ProfileSigningFormat::Openpgp),
                ..ProfileIdentity::default()
            }
        );
        assert!(git.log().is_empty());
        assert!(!dropped(&git));
    }

    #[test]
    fn unset_or_blank_keys_are_none() {
        assert_eq!(read(&FakeGitConfig::default()), ProfileIdentity::default());
        assert!(!dropped(&FakeGitConfig::default()));
        let git = FakeGitConfig::with(&[("user.name", "   "), ("user.email", "")]);
        assert_eq!(read(&git), ProfileIdentity::default());
        assert!(!dropped(&git), "a blank value is not a dropped one");
    }

    #[test]
    fn drops_each_value_that_breaks_the_identity_rules() {
        let git = FakeGitConfig::with(&[
            ("user.name", "Alex\u{7}Example"),
            ("user.email", "alex at example.com"),
            ("user.signingkey", &"k".repeat(513)),
        ]);
        assert_eq!(read(&git), ProfileIdentity::default());
        assert!(dropped(&git));
        let git = FakeGitConfig::with(&[
            ("user.name", &"n".repeat(201)),
            ("user.email", "alex@example.com"),
        ]);
        assert_eq!(
            read(&git),
            ProfileIdentity {
                email: Some("alex@example.com".into()),
                ..ProfileIdentity::default()
            }
        );
        assert!(dropped(&git));
        let git = FakeGitConfig::with(&[("user.name", "Alex"), ("user.email", "a @b.c")]);
        assert_eq!(
            read(&git),
            ProfileIdentity {
                name: Some("Alex".into()),
                ..ProfileIdentity::default()
            }
        );
        assert!(dropped(&git));
        let long_key = "K".repeat(600);
        let git = FakeGitConfig::with(&[
            ("user.name", "Alex"),
            ("user.email", "alex@example.com"),
            ("user.signingkey", &long_key),
        ]);
        assert_eq!(read(&git).signing_key, None);
        assert!(
            dropped(&git),
            "a GPG key id over 512 characters is reported"
        );
        let long_line = format!("key::ssh-rsa {}", "A".repeat(740));
        let git = FakeGitConfig::with(&[("user.signingkey", &long_line)]);
        assert_eq!(
            read(&git).ssh_public_key.as_deref(),
            Some(long_line.as_str())
        );
        assert!(!dropped(&git), "a long literal SSH key is kept");
        let huge_line = format!("key::ssh-rsa {}", "A".repeat(9000));
        let git = FakeGitConfig::with(&[("user.signingkey", &huge_line)]);
        assert_eq!(read(&git).ssh_public_key, None);
        assert!(dropped(&git), "an SSH key over 8192 characters is reported");
    }

    #[test]
    fn propagates_a_read_failure() {
        let git = FakeGitConfig::with(&[("user.name", "Alex")]);
        git.fail_on(GitOp::Get, "user.email");
        assert_eq!(code(run(read_identity(&git, &o()))), ErrorCode::Io);
    }
}
