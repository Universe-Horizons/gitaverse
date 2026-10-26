//! Port of `git-credential-store.int.test.ts`: `GitCredentialStore` against real git with a
//! fake credential helper in an isolated environment, and the `CredentialStorePort` contract
//! bound to it. POSIX only (the helper is an `sh` script), as in TS.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;

use gitaverse_adapter_credentials::{GitCredentialStore, GitCredentialStoreOptions};
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::{CredentialStorePort, GitCredential};
use gitaverse_testing::InMemoryDocumentStore;

use support::{CredentialHome, Helper, fake_env};

fn none() -> CallOptions {
    CallOptions::default()
}

fn cred(host: &str, username: &str, password: &str) -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        username: Some(username.to_owned()),
        password: Some(Secret::new(password)),
        ..GitCredential::default()
    }
}

fn password(c: Option<&GitCredential>) -> Option<&str> {
    c.and_then(|c| c.password.as_ref()).map(Secret::expose)
}

fn code_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

/// Polls every future to completion concurrently (TS `Promise.all`).
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (slot, future) in out.iter_mut().zip(futures.iter_mut()) {
            if slot.is_none() {
                match future.as_mut().poll(cx) {
                    Poll::Ready(v) => *slot = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    out.into_iter().map(Option::unwrap).collect()
}

#[test]
#[ignore = "real-git"]
fn approve_stores_through_the_helper_and_fill_reads_it_back() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        store
            .approve(&cred("example.org", "ann", "pw-int-1"), &none())
            .await
            .unwrap();
        assert_eq!(home.records(), ["https\texample.org\tann\tpw-int-1"]);
        let c = store
            .fill("https://example.org/acme/r.git", &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.protocol, "https");
        assert_eq!(c.host, "example.org");
        assert_eq!(c.username.as_deref(), Some("ann"));
        assert_eq!(password(Some(&c)), Some("pw-int-1"));
    });
}

#[test]
#[ignore = "real-git"]
fn secrets_never_reach_the_helper_command_line_argv_is_the_bare_verb() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        store
            .approve(&cred("example.org", "ann", "pw-int-2"), &none())
            .await
            .unwrap();
        store.fill("https://example.org/", &none()).await.unwrap();
        let ann = GitCredential {
            password: None,
            ..cred("example.org", "ann", "pw-int-2")
        };
        store.reject(&ann, &none()).await.unwrap();
        let calls = home.calls();
        let heads: Vec<String> = calls
            .iter()
            .map(|c| c.split('|').take(2).collect::<Vec<_>>().join("|"))
            .collect();
        assert_eq!(heads, ["store|argc=1", "get|argc=1", "erase|argc=1"]);
        assert!(!calls.join("\n").contains("pw-int-2"));
    });
}

#[test]
#[ignore = "real-git"]
fn git_never_prompts_a_host_without_credentials_gives_ok_none_quickly() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::None);
        let r = home
            .store()
            .fill("https://nothing.example.org/x", &none())
            .await;
        assert_eq!(r.unwrap(), None);
    });
}

#[test]
#[ignore = "real-git"]
fn a_helper_that_fails_on_get_surfaces_as_ok_none() {
    // git ignores helper errors on `get` and then cannot prompt: no credential.
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Failing);
        let r = home.store().fill("https://example.org/x", &none()).await;
        assert_eq!(r.unwrap(), None);
    });
}

#[test]
#[ignore = "real-git"]
fn a_helper_that_fails_on_store_makes_approve_report_success_only_if_git_does() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Failing);
        let store = home.store();
        let r = store
            .approve(&cred("example.org", "ann", "pw-int-3"), &none())
            .await;
        // git also ignores store failures; the credential is still remembered for forget_all.
        assert_eq!(code_of(&r), "ok");
        let list = store.remembered_hosts().list(&none()).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].host, "example.org");
    });
}

#[test]
#[ignore = "real-git"]
fn passwords_with_unusual_characters_round_trip_spaces_equals_quotes_unicode_hash_and_percent() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        for (i, pw) in [
            "pa ss=wo'rd\"",
            "ünï☃日本-123",
            "a#b%c$d`e\\f",
            " lead and trail ",
        ]
        .iter()
        .enumerate()
        {
            let host = format!("h{i}.example.org");
            store
                .approve(&cred(&host, "ann", pw), &none())
                .await
                .unwrap();
            let r = store
                .fill(&format!("https://{host}/x"), &none())
                .await
                .unwrap();
            assert_eq!(password(r.as_ref()), Some(*pw));
        }
    });
}

#[test]
#[ignore = "real-git"]
fn a_long_password_64_kib_round_trips() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        let pw = format!("{}tail", "x".repeat(65536));
        store
            .approve(&cred("example.org", "ann", &pw), &none())
            .await
            .unwrap();
        let r = store.fill("https://example.org/", &none()).await.unwrap();
        assert_eq!(password(r.as_ref()), Some(pw.as_str()));
    });
}

#[test]
#[ignore = "real-git"]
fn forget_all_rejects_remembered_credentials_and_erases_them_in_the_helper_untouched_hosts_stay() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        store
            .approve(&cred("a.example.org", "ann", "pw-a-int"), &none())
            .await
            .unwrap();
        store
            .approve(&cred("b.example.org", "bob", "pw-b-int"), &none())
            .await
            .unwrap();
        // Stored by another tool, not through this store: not remembered, so not forgotten.
        std::fs::write(
            home.helper_dir.join("creds.db"),
            format!(
                "{}\nhttps\tforeign.org\tzed\tpw-z-int\n",
                home.records().join("\n")
            ),
        )
        .unwrap();
        store.forget_all(&none()).await.unwrap();
        assert_eq!(home.records(), ["https\tforeign.org\tzed\tpw-z-int"]);
        assert_eq!(store.remembered_hosts().list(&none()).await.unwrap(), []);
    });
}

#[test]
#[ignore = "real-git"]
fn the_remembered_list_survives_a_restart_new_store_same_document_store() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let documents = Arc::new(InMemoryDocumentStore::new());
        let first = home.store_with(
            home.env.clone(),
            documents.clone(),
            GitCredentialStoreOptions::default(),
        );
        first
            .approve(&cred("example.org", "ann", "pw-int-4"), &none())
            .await
            .unwrap();
        let restarted = home.store_with(
            home.env.clone(),
            documents,
            GitCredentialStoreOptions::default(),
        );
        restarted.forget_all(&none()).await.unwrap();
        assert_eq!(home.records(), [] as [String; 0]);
    });
}

#[test]
#[ignore = "real-git"]
fn a_repository_local_credential_use_http_path_applies_only_when_cwd_is_the_repository() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let documents = Arc::new(InMemoryDocumentStore::new());
        let repo = home.git.home().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        home.git.run_ok(&repo, &["init", "-q"]);
        home.git
            .run_ok(&repo, &["config", "credential.useHttpPath", "true"]);
        let global = home.store_with(
            home.env.clone(),
            documents.clone(),
            GitCredentialStoreOptions::default(),
        );
        let local = home.store_with(
            home.env.clone(),
            documents,
            GitCredentialStoreOptions {
                cwd: Some(repo.clone()),
                ..GitCredentialStoreOptions::default()
            },
        );
        let c = GitCredential {
            path: Some("acme/one.git".to_owned()),
            ..cred("example.org", "ann", "pw-int-5")
        };
        global.approve(&c, &none()).await.unwrap();
        local.approve(&c, &none()).await.unwrap();
        // fields: op, argc, protocol, host, path, user, pw
        let paths: Vec<String> = home
            .calls()
            .iter()
            .map(|l| l.split('|').nth(4).unwrap_or("").to_owned())
            .collect();
        assert_eq!(paths, ["", "acme/one.git"]);
    });
}

#[test]
#[ignore = "real-git"]
fn inherited_git_config_and_git_dir_never_reach_git_an_injected_helper_is_not_run() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let marker = home.helper_dir.join("injected");
        let mut vars = home.vars.clone();
        vars.insert("GIT_CONFIG_COUNT".to_owned(), "1".to_owned());
        vars.insert(
            "GIT_CONFIG_KEY_0".to_owned(),
            "credential.helper".to_owned(),
        );
        vars.insert(
            "GIT_CONFIG_VALUE_0".to_owned(),
            format!("!f() {{ touch '{}'; }}; f", marker.display()),
        );
        vars.insert(
            "GIT_DIR".to_owned(),
            home.helper_dir.join("no-such-repo").display().to_string(),
        );
        let store = home.store_with(
            fake_env(&vars, home.git.home()),
            Arc::new(InMemoryDocumentStore::new()),
            GitCredentialStoreOptions::default(),
        );
        store
            .approve(&cred("example.org", "ann", "pw-int-6"), &none())
            .await
            .unwrap();
        assert_eq!(home.records(), ["https\texample.org\tann\tpw-int-6"]);
        assert!(!marker.exists());
    });
}

#[test]
#[ignore = "real-git"]
fn a_cancelled_fill_kills_git_and_returns_cancelled() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let token = CancellationToken::new();
        token.cancel();
        let r = home
            .store()
            .fill("https://example.org/", &CallOptions::with_cancel(token))
            .await;
        assert_eq!(code_of(&r), "Cancelled");
    });
}

#[test]
#[ignore = "real-git"]
fn a_missing_git_executable_is_not_found() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::None);
        let store = home.store_with(
            home.env.clone(),
            Arc::new(InMemoryDocumentStore::new()),
            GitCredentialStoreOptions {
                program: Some("definitely-not-git-xyz".to_owned()),
                ..GitCredentialStoreOptions::default()
            },
        );
        let r = store.fill("https://example.org/", &none()).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound);
    });
}

#[test]
#[ignore = "real-git"]
fn handles_concurrent_approvals_of_different_hosts_without_losing_remembered_entries() {
    smol::block_on(async {
        let home = CredentialHome::new(Helper::Fake);
        let store = home.store();
        let creds: Vec<GitCredential> = (0..12)
            .map(|i| {
                cred(
                    &format!("c{i}.example.org"),
                    "ann",
                    &format!("pw-c-{i}-int"),
                )
            })
            .collect();
        let opts = none();
        let results = join_all(creds.iter().map(|c| store.approve(c, &opts)).collect()).await;
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(
            store.remembered_hosts().list(&none()).await.unwrap().len(),
            12
        );
        assert_eq!(home.records().len(), 12);
    });
}

// --- the contract over real git ----------------------------------------------------------

/// A store that owns its isolated home (TS `dispose`): dropping it removes the files. The
/// home sits in a mutex only because `IsolatedGitEnv` is not `Sync`.
struct HomeStore {
    store: GitCredentialStore,
    _home: std::sync::Mutex<CredentialHome>,
}

impl CredentialStorePort for HomeStore {
    fn fill<'a>(
        &'a self,
        url: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        self.store.fill(url, opts)
    }

    fn approve<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.store.approve(credential, opts)
    }

    fn reject<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.store.reject(credential, opts)
    }

    fn forget_all<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.store.forget_all(opts)
    }
}

fn contract_store() -> Arc<dyn CredentialStorePort> {
    let home = CredentialHome::new(Helper::Fake);
    Arc::new(HomeStore {
        store: home.store(),
        _home: std::sync::Mutex::new(home),
    })
}

gitaverse_testing::credential_store_contract!(
    #[ignore = "real-git"]
    git_credential_store_over_real_git_contract,
    async || contract_store()
);
