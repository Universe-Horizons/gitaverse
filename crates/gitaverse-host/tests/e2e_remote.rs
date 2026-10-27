//! Port of `__e2e__/remote-flows.e2e.test.ts` (Round 2, 0.3): the remote features through
//! `create_core` as the UI drives them, over both transports, against real git and local bare
//! remotes (and a smart-HTTP server on 127.0.0.1 for credentials). Nothing touches the network or
//! the user's credential helpers.
//!
//! Flows: add remote, fetch, pull (fast-forward, merge, rebase, ff-only refusal), push;
//! force-with-lease (stale refusal, then success); clone of a local bare repository; auth
//! failure surfaced as `AuthFailed`; credentials kept in the isolated store only; cancellation
//! mid-fetch. The credential prompts go through the real askpass bridge with the test helper
//! program `gitaverse-host-test-askpass` (TS ran its helper script with Node).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gitaverse_api::{ApiCallOptions, Spawner};
use gitaverse_git_fixtures::{CommitOptions, GitCallOptions, RemoteOptions, Repo, RepoFixture};
use gitaverse_host::events::CredentialRequested;
use gitaverse_host::methods::{
    CloneRun, CredentialForgetAll, CredentialPending, CredentialRemembered, CredentialRespond,
    FetchRun, PullRun, PushRun, RefsList, RemoteAdd, RemoteList, UndoEntries, UndoRedo, UndoUndo,
};
use gitaverse_kernel::{ErrorCode, Release};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::{
    BootOptions, FeatureCore, TRANSPORT_KINDS, TransportKind, boot_feature_core,
};
use support::http_git_server::{HttpGitServer, start_http_git_server};
use support::{call, call_with, code_of, lock, ok, run, sleep};

/// `file://` URL of an absolute path (TS `pathToFileURL(path).href`).
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for c in text.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    out
}

struct Setup {
    f: FeatureCore,
    repo: Repo,
    repo_id: String,
    bare: PathBuf,
}

impl Setup {
    /// `git` in `cwd` (default the repository), trimmed stdout.
    fn git(&self, args: &[&str], cwd: Option<&Path>) -> String {
        let o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
        self.repo
            .git_with(args, &o)
            .unwrap()
            .stdout_text()
            .trim()
            .to_owned()
    }

    /// `git rev-parse --verify -q <ref>`, or an empty string.
    fn rev(&self, r: &str, cwd: Option<&Path>) -> String {
        let mut o = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
        o.expect_fail = true;
        let run = self
            .repo
            .git_with(&["rev-parse", "--verify", "-q", r], &o)
            .unwrap();
        if run.code == 0 {
            run.stdout_text().trim().to_owned()
        } else {
            String::new()
        }
    }

    fn id(&self) -> Value {
        json!(self.repo_id)
    }

    /// Commits `files` in `dir` and pushes HEAD to `branch` of its origin.
    fn commit_and_push_in(&self, dir: &Path, files: &[(&str, &str)], branch: &str) -> String {
        for (p, c) in files {
            std::fs::write(dir.join(p), c).unwrap();
            self.git(&["add", "--", p], Some(dir));
        }
        let names: Vec<&str> = files.iter().map(|(p, _)| *p).collect();
        self.git(
            &["commit", "-q", "-m", &format!("other {}", names.join(","))],
            Some(dir),
        );
        self.git(
            &["push", "-q", "origin", &format!("HEAD:{branch}")],
            Some(dir),
        );
        self.git(&["rev-parse", "HEAD"], Some(dir))
    }

    fn commit_here(&self, file: &str, content: &str) -> String {
        std::fs::write(self.repo.path().join(file), content).unwrap();
        self.git(&["add", "--", file], None);
        self.git(&["commit", "-q", "-m", &format!("mine {file}")], None);
        self.rev("HEAD", None)
    }

    /// A sibling directory of the repository.
    fn sibling(&self, suffix: &str) -> PathBuf {
        let name = self
            .repo
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        self.repo
            .path()
            .parent()
            .unwrap()
            .join(format!("{name}-{suffix}"))
    }

    /// Clones origin through the API into a sibling directory (the "other developer").
    async fn clone_other(&self, name: &str) -> PathBuf {
        let dest = self.sibling(name);
        let cloned = ok(call::<CloneRun>(
            &self.f.client,
            json!({ "url": file_url(&self.bare), "dest": dest.to_string_lossy() }),
        )
        .await);
        assert_eq!(cloned["kinds"], json!(["full"]));
        dest
    }

    async fn dispose(self) {
        self.f.dispose().await;
    }
}

async fn setup(
    iso: &IsolatedGitEnv,
    kind: TransportKind,
    spawn: &Spawner,
    events: &[&'static str],
) -> Setup {
    let repo = RepoFixture::in_env(iso)
        .commit(
            "a",
            CommitOptions::with_files([("a.txt", "a\n"), ("shared.txt", "one\n")]),
        )
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let f = boot_feature_core(
        iso,
        kind,
        spawn,
        BootOptions {
            events: events.to_vec(),
            ..BootOptions::default()
        },
        |o| {
            o.askpass_helper = Some(PathBuf::from(env!(
                "CARGO_BIN_EXE_gitaverse-host-test-askpass"
            )));
        },
    )
    .await;
    let bare = repo.remotes().get("origin").expect("origin").clone();
    // The fixture's main has no upstream yet.
    repo.git(&["push", "-q", "-u", "origin", "main"]).unwrap();
    let repo_id = f.open(repo.path()).await;
    Setup {
        f,
        repo,
        repo_id,
        bare,
    }
}

fn kind_name(kind: TransportKind) -> &'static str {
    match kind {
        TransportKind::InProcess => "in-process",
        TransportKind::Channel => "channel",
    }
}

// --- remote flows through createCore ---------------------------------------------------------------

fn flow_add_fetch_pull_push(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, &["network.progress"]).await;
        let client = &s.f.client;
        let id = s.id();

        // add a second remote and push to it with upstream creation
        let backup = s.sibling("backup.git");
        s.git(&["init", "-q", "--bare", &backup.to_string_lossy()], None);
        let added = ok(call::<RemoteAdd>(
            client,
            json!({ "repoId": id, "name": "backup", "url": file_url(&backup) }),
        )
        .await);
        assert_eq!(added["value"]["name"], "backup");
        assert!(added["journalEntryId"].is_string());
        let listed = ok(call::<RemoteList>(client, json!({ "repoId": id })).await);
        let mut names: Vec<&str> = listed["remotes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["backup", "origin"]);
        s.git(&["checkout", "-q", "-b", "side"], None);
        let pushed_side = ok(call::<PushRun>(
            client,
            json!({ "repoId": id, "setUpstream": { "remote": "backup", "branch": "side" } }),
        )
        .await);
        assert_eq!(pushed_side["value"]["upstreamSet"], true);
        assert_eq!(s.rev("refs/heads/side", Some(&backup)), s.rev("HEAD", None));
        s.git(&["checkout", "-q", "main"], None);

        // fetch what another developer pushed, then fast-forward
        let other = s.clone_other(&format!("ff-{}", kind_name(kind))).await;
        let before = s.rev("refs/remotes/origin/main", None);
        let theirs1 = s.commit_and_push_in(&other, &[("b.txt", "b\n")], "main");
        let fetched = ok(call::<FetchRun>(client, json!({ "repoId": id })).await);
        assert!(
            fetched["value"]["updates"]
                .as_array()
                .unwrap()
                .contains(&json!({
                    "ref": "refs/remotes/origin/main",
                    "kind": "updated",
                    "from": before,
                    "to": theirs1,
                })),
            "{fetched}"
        );
        assert!(fetched["journalEntryId"].is_string());
        let ff = ok(call::<PullRun>(client, json!({ "repoId": id })).await);
        assert_eq!(ff["value"]["status"], "fastForward");
        assert_eq!(ff["value"]["after"], json!(theirs1));

        // diverged: ff-only is refused and changes nothing
        let theirs2 = s.commit_and_push_in(&other, &[("c.txt", "c\n")], "main");
        let mine1 = s.commit_here("m1.txt", "m1\n");
        let refused = call::<PullRun>(client, json!({ "repoId": id, "mode": "ff-only" })).await;
        assert_eq!(code_of(&refused), ErrorCode::NonFastForward);
        assert_eq!(s.rev("HEAD", None), mine1);

        // diverged: merge (the merge port serves pull in the core)
        let merged = ok(call::<PullRun>(client, json!({ "repoId": id, "mode": "merge" })).await);
        assert_eq!(merged["value"]["strategy"], "merge");
        assert_eq!(merged["value"]["status"], "merged");
        assert_eq!(merged["value"]["before"], json!(mine1));
        let parents_line = s.git(&["rev-list", "--parents", "-n1", "HEAD"], None);
        let mut parents: Vec<&str> = parents_line.split(' ').skip(1).collect();
        parents.sort_unstable();
        let mut expected = vec![mine1.as_str(), theirs2.as_str()];
        expected.sort_unstable();
        assert_eq!(parents, expected);
        assert_eq!(
            std::fs::read_to_string(s.repo.path().join("c.txt")).unwrap(),
            "c\n"
        );

        // diverged again: rebase replays our commits on top of theirs (git drops the merge)
        let theirs3 = s.commit_and_push_in(&other, &[("d.txt", "d\n")], "main");
        let mine2 = s.commit_here("m2.txt", "m2\n");
        let rebased = ok(call::<PullRun>(client, json!({ "repoId": id, "mode": "rebase" })).await);
        assert_eq!(rebased["value"]["strategy"], "rebase");
        assert_eq!(rebased["value"]["status"], "rebased");
        assert_eq!(s.git(&["log", "-1", "--format=%s"], None), "mine m2.txt");
        assert_eq!(
            s.git(&["rev-list", "--merges", &format!("{theirs3}..HEAD")], None),
            ""
        );
        s.git(&["merge-base", "--is-ancestor", &theirs3, "HEAD"], None);
        let rebased_head = s.rev("HEAD", None);

        // the rebasing pull is undoable and redoable through the API
        ok(call::<UndoUndo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.rev("HEAD", None), mine2);
        ok(call::<UndoRedo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.rev("HEAD", None), rebased_head);

        // push the result
        let pushed = ok(call::<PushRun>(client, json!({ "repoId": id })).await);
        assert_eq!(pushed["value"]["updates"][0]["dst"], "refs/heads/main");
        assert_eq!(pushed["value"]["updates"][0]["status"], "fastForward");
        assert_eq!(s.rev("main", Some(&s.bare)), rebased_head);

        // the local steps are journaled; a push changes only the remote and is not undoable,
        // so it leaves no journal entry
        let entries = ok(call::<UndoEntries>(client, json!({ "repoId": id })).await);
        let kinds: Vec<&str> = entries["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap())
            .collect();
        for k in ["remote.add", "fetch", "pull"] {
            assert!(kinds.contains(&k), "{k} in {kinds:?}");
        }
        assert!(!kinds.contains(&"push"));
        s.dispose().await;
    });
}

fn flow_force_with_lease(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, &[]).await;
        let client = &s.f.client;
        let id = s.id();
        let other = s.clone_other(&format!("lease-{}", kind_name(kind))).await;
        let theirs = s.commit_and_push_in(&other, &[("t.txt", "t\n")], "main");
        s.commit_here("m.txt", "m\n");

        let rejected = call::<PushRun>(client, json!({ "repoId": id })).await;
        assert_eq!(code_of(&rejected), ErrorCode::NonFastForward);
        assert_eq!(
            rejected.as_ref().unwrap_err().details.get("suggestion"),
            Some(&json!("forceWithLease"))
        );

        let stale = call::<PushRun>(
            client,
            json!({ "repoId": id, "force": "lease", "expect": s.rev("refs/remotes/origin/main", None) }),
        )
        .await;
        assert_eq!(code_of(&stale), ErrorCode::StaleInfo);
        assert_eq!(s.rev("main", Some(&s.bare)), theirs);

        ok(call::<FetchRun>(client, json!({ "repoId": id })).await);
        let forced = ok(call::<PushRun>(
            client,
            json!({ "repoId": id, "force": "lease", "expect": theirs }),
        )
        .await);
        assert_eq!(forced["value"]["forced"], true);
        assert_eq!(s.rev("main", Some(&s.bare)), s.rev("HEAD", None));
        s.dispose().await;
    });
}

fn flow_clone(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, &["network.progress"]).await;
        let dest = s.sibling(&format!("clone-{}", kind_name(kind)));
        let cloned = ok(call_with::<CloneRun>(
            &s.f.client,
            json!({ "url": file_url(&s.bare), "dest": dest.to_string_lossy() }),
            &ApiCallOptions {
                correlation_id: Some(format!("clone-{}", kind_name(kind))),
                ..ApiCallOptions::default()
            },
        )
        .await);
        assert_eq!(cloned["kinds"], json!(["full"]));
        assert!(dest.join(".git").exists());
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "a\n");
        // The clone is a repository like any other: open it and read its refs.
        let id = s.f.open(&dest).await;
        let refs = ok(call::<RefsList>(&s.f.client, json!({ "repoId": id })).await);
        assert!(refs.to_string().contains("refs/remotes/origin/main"));
        // Progress reached the client (first and last events at least).
        assert!(support::seen(&s.f.events, "network.progress"));
        s.dispose().await;
    });
}

fn flow_cancel_fetch(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, &[]).await;
        let other = s.clone_other(&format!("cancel-{}", kind_name(kind))).await;
        let theirs = s.commit_and_push_in(&other, &[("x.txt", "x\n")], "main");
        s.git(
            &[
                "config",
                "remote.origin.uploadpack",
                "sleep 3; git upload-pack",
            ],
            None,
        );
        let started = Instant::now();
        let request_id = format!("f-{}", kind_name(kind));
        let pending = support::send::<FetchRun>(
            &s.f.client,
            json!({ "repoId": s.id() }),
            &ApiCallOptions {
                request_id: Some(request_id.clone()),
                ..ApiCallOptions::default()
            },
        );
        sleep(300).await;
        s.f.client.cancel(&request_id);
        assert_eq!(code_of(&pending.await), ErrorCode::Cancelled);
        assert!(started.elapsed().as_millis() < 2500);
        s.git(&["config", "--unset", "remote.origin.uploadpack"], None);
        s.git(&["fsck", "--no-progress"], None);
        ok(call::<FetchRun>(&s.f.client, json!({ "repoId": s.id() })).await);
        assert_eq!(s.rev("refs/remotes/origin/main", None), theirs);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn remote_flows_add_remote_fetch_pull_ff_merge_rebase_ff_only_push_the_local_steps_are_journaled_and_undoable()
 {
    for kind in TRANSPORT_KINDS {
        flow_add_fetch_pull_push(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn remote_flows_force_with_lease_a_stale_lease_is_refused_after_a_fetch_the_lease_push_succeeds() {
    for kind in TRANSPORT_KINDS {
        flow_force_with_lease(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn remote_flows_clones_a_local_bare_repository_and_opens_the_clone() {
    for kind in TRANSPORT_KINDS {
        flow_clone(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn remote_flows_cancelling_a_running_fetch_kills_git_the_repository_stays_valid_and_the_next_fetch_works()
 {
    for kind in TRANSPORT_KINDS {
        flow_cancel_fetch(kind);
    }
}

// --- credentials through createCore ----------------------------------------------------------------

const USER: &str = "e2e-user";
const PASSWORD: &str = "fake-e2e-password-0001";

struct OverHttp {
    s: Setup,
    _server: HttpGitServer,
    prompts: Arc<Mutex<Vec<Value>>>,
    _prompts_sub: Release,
}

async fn over_http(iso: &IsolatedGitEnv, kind: TransportKind, spawn: &Spawner) -> OverHttp {
    let s = setup(
        iso,
        kind,
        spawn,
        &["credential.requested", "credential.resolved"],
    )
    .await;
    let server = start_http_git_server(
        iso.git_program(),
        s.bare.parent().unwrap(),
        iso.env(),
        USER,
        PASSWORD,
    );
    let url = format!(
        "{}/{}",
        server.url,
        s.bare.file_name().unwrap().to_string_lossy()
    );
    s.git(&["remote", "set-url", "origin", &url], None);
    let prompts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let into = Arc::clone(&prompts);
    let sub = s.f.client.on::<CredentialRequested>(move |e| {
        lock(&into).push(serde_json::to_value(e).unwrap());
    });
    OverHttp {
        s,
        _server: server,
        prompts,
        _prompts_sub: sub,
    }
}

/// Answers every prompt with `answer` (the UI's credential dialog).
fn answer_prompts(h: &OverHttp, spawn: &Spawner, answer: Value) -> Release {
    let client = h.s.f.client.clone();
    let spawn = Arc::clone(spawn);
    h.s.f.client.on::<CredentialRequested>(move |e| {
        let client = client.clone();
        let params = json!({ "requestId": e.request_id, "answer": answer });
        spawn(Box::pin(async move {
            let _ = call::<CredentialRespond>(&client, params).await;
        }));
    })
}

fn credentials_wrong_password(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let h = over_http(&iso, kind, &spawn).await;
        let _answers = answer_prompts(
            &h,
            &spawn,
            json!({ "username": USER, "password": "fake-wrong-password-0002" }),
        );
        let res = call::<FetchRun>(&h.s.f.client, json!({ "repoId": h.s.id() })).await;
        assert_eq!(code_of(&res), ErrorCode::AuthFailed);
        assert!(!format!("{res:?}").contains("fake-wrong-password-0002"));
        assert!(
            !h.s.f
                .sink
                .records_json()
                .contains("fake-wrong-password-0002")
        );
        assert!(!lock(&h.prompts).is_empty());
        h.s.dispose().await;
    });
}

fn credentials_declined(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let h = over_http(&iso, kind, &spawn).await;
        let _answers = answer_prompts(&h, &spawn, Value::Null);
        let res = call::<FetchRun>(&h.s.f.client, json!({ "repoId": h.s.id() })).await;
        assert_eq!(code_of(&res), ErrorCode::AuthFailed);
        let pending = ok(call::<CredentialPending>(&h.s.f.client, json!({})).await);
        assert_eq!(pending["requests"], json!([]));
        h.s.dispose().await;
    });
}

/// Every file under `dir`, recursively.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_in(&p));
        } else if p.is_file() {
            out.push(p);
        }
    }
    out
}

fn credentials_remembered(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let h = over_http(&iso, kind, &spawn).await;
        let _answers = answer_prompts(
            &h,
            &spawn,
            json!({ "username": USER, "password": PASSWORD, "remember": "session" }),
        );
        let client = &h.s.f.client;
        ok(call::<FetchRun>(client, json!({ "repoId": h.s.id() })).await);
        let asked = lock(&h.prompts).len();
        assert!(asked > 0);
        ok(call::<FetchRun>(client, json!({ "repoId": h.s.id() })).await);
        assert_eq!(lock(&h.prompts).len(), asked);
        let remembered = ok(call::<CredentialRemembered>(client, json!({})).await);
        assert_eq!(remembered["keys"], json!(["host:127.0.0.1"]));

        // Isolation: the password is in no file of the isolated HOME, the app data or the repo.
        for dir in [
            iso.home().to_path_buf(),
            h.s.f.app_data_dir.clone(),
            h.s.repo.path().join(".git"),
        ] {
            for file in files_in(&dir) {
                let bytes = std::fs::read(&file).unwrap_or_default();
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains(PASSWORD), "{}", file.display());
            }
        }
        assert!(!iso.home().join(".git-credentials").exists());
        let events = serde_json::to_string(
            &lock(&h.s.f.events)
                .iter()
                .map(|e| e.payload.clone())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(!events.contains(PASSWORD));
        assert!(!h.s.f.sink.records_json().contains(PASSWORD));

        ok(call::<CredentialForgetAll>(client, json!({})).await);
        let remembered = ok(call::<CredentialRemembered>(client, json!({})).await);
        assert_eq!(remembered["keys"], json!([]));
        h.s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn credentials_a_wrong_password_is_auth_failed_and_is_never_echoed_to_the_client_or_the_logs() {
    for kind in TRANSPORT_KINDS {
        credentials_wrong_password(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn credentials_declining_the_prompt_fails_with_auth_failed() {
    for kind in TRANSPORT_KINDS {
        credentials_declined(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn credentials_remembered_credentials_stay_in_the_session_store_nothing_reaches_disk_or_the_user_helpers()
 {
    for kind in TRANSPORT_KINDS {
        credentials_remembered(kind);
    }
}
