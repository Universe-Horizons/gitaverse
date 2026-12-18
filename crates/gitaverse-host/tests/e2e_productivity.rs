//! Port of `__e2e__/productivity-flows.e2e.test.ts` (Round 2, 0.6 and 1.0): the productivity
//! and maintenance features through `create_core`, over both transports, on real repositories
//! and the real file system: blame, search, settings and profiles (persisted across a restart
//! of the core), workspaces and WIP, working files inside the worktree (and refusal outside),
//! the integrated terminal on a real pty (skipped when no pty can be opened here), maintenance
//! and the diagnostics bundle; and the repositories in a folder (F-195, Rust addition).

#![allow(
    clippy::print_stderr,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk, the skip notice \
              of the terminal flow"
)]

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gitaverse_api::Spawner;
use gitaverse_application::SearchKind;
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, Repo, RepoFixture, RepoFixtureBuilder, TagOptions,
    workspace_folder,
};
use gitaverse_host::methods::{
    BlameFile, DiagnosticsExport, FilesRead, FilesWrite, FoldersRepos, FoldersScan,
    MaintenanceCapabilities, MaintenanceRun, ProfilesCreate, ProfilesList, ProfilesSwitch,
    RefsList, ReposClose, SearchQuery, SearchRebuild, SettingsGet, SettingsReset, SettingsSet,
    TerminalClose, TerminalList, TerminalOpen, TerminalResize, TerminalWrite, UndoUndo, WipRepos,
    WorkspacesAddRepo, WorkspacesCreate, WorkspacesGet, WorkspacesList,
};
use gitaverse_host::test_support::temp_dir;
use gitaverse_kernel::ErrorCode;
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::{
    BootOptions, FeatureCore, TRANSPORT_KINDS, TransportKind, boot_feature_core,
};
use support::{call, code_of, eventually, eventually_within, ok, payloads, run};

const ADA: (&str, &str) = ("Ada Lovelace", "ada@example.com");
const BOB: (&str, &str) = ("Bob Builder", "bob@example.com");

/// a.txt by Ada, line 2 rewritten by Bob; a branch and a tag for search.
fn history(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "first",
        CommitOptions::with_files([("a.txt", "one\ntwo\nthree\n"), ("README.md", "readme\n")])
            .author(ADA.0, ADA.1),
    )
    .commit(
        "second",
        CommitOptions::with_files([("a.txt", "one\nTWO\nthree\n")]).author(BOB.0, BOB.1),
    )
    .branch("feature/login", BranchOptions::default())
    .tag("v1.0", TagOptions::default())
}

struct Setup {
    f: FeatureCore,
    repo: Repo,
    repo_id: String,
}

impl Setup {
    fn git(&self, args: &[&str]) -> String {
        self.repo.git(args).unwrap().stdout_text().trim().to_owned()
    }

    fn id(&self) -> Value {
        json!(self.repo_id)
    }
}

#[derive(Default)]
struct SetupOptions {
    events: Vec<&'static str>,
    app_data_dir: Option<PathBuf>,
    keep_app_data: bool,
}

async fn setup(
    iso: &IsolatedGitEnv,
    kind: TransportKind,
    spawn: &Spawner,
    o: SetupOptions,
) -> Setup {
    let repo = history(RepoFixture::in_env(iso)).build().unwrap();
    let f = boot_feature_core(
        iso,
        kind,
        spawn,
        BootOptions {
            events: o.events,
            keep_app_data: o.keep_app_data,
            app_data_dir: o.app_data_dir,
        },
        |opts| {
            // The terminal's shell: `/bin/sh` on POSIX (hermetic), the environment's on Windows.
            if cfg!(unix) {
                opts.features.shell = Some(gitaverse_ports::ShellSpec {
                    executable: "/bin/sh".into(),
                    args: Vec::new(),
                });
            }
        },
    )
    .await;
    let repo_id = f.open(repo.path()).await;
    Setup { f, repo, repo_id }
}

fn blame(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        let c = &s.f.client;
        let params = json!({ "repoId": s.id(), "rev": "HEAD", "path": "a.txt" });
        let res = ok(call::<BlameFile>(c, params.clone()).await);
        assert_eq!(res["lineCount"], 3);
        assert_eq!(res["truncated"], false);
        let mut by_line: BTreeMap<u64, Value> = BTreeMap::new();
        for h in res["hunks"].as_array().unwrap() {
            let start = h["finalStart"].as_u64().unwrap();
            for i in 0..h["lineCount"].as_u64().unwrap() {
                by_line.insert(start + i, h.clone());
            }
        }
        assert_eq!(by_line[&1]["author"]["name"], ADA.0);
        assert_eq!(by_line[&1]["author"]["email"], ADA.1);
        assert_eq!(by_line[&2]["author"]["name"], BOB.0);
        assert_eq!(by_line[&2]["oid"], s.repo.oid("second"));
        assert_eq!(by_line[&2]["summary"], "second");
        let lines: Vec<Value> = res["hunks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|h| h["lines"].as_array().cloned().unwrap_or_default())
            .collect();
        assert_eq!(lines, [json!("one"), json!("TWO"), json!("three")]);
        let again = ok(call::<BlameFile>(c, params).await);
        assert_eq!(again, res);
        let missing = call::<BlameFile>(
            c,
            json!({ "repoId": s.id(), "rev": "HEAD", "path": "nope.txt" }),
        )
        .await;
        assert_eq!(code_of(&missing), ErrorCode::NotFound);
        s.f.dispose().await;
    });
}

/// Closing a repository drops its blame entries and its search segments (the core's
/// `RegistryEvent::Closed` handler); the global command segment stays.
fn close_releases(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        let c = &s.f.client;
        let productivity = &s.f.core.deps.features.productivity;
        let params = json!({ "repoId": s.id(), "rev": "HEAD", "path": "a.txt" });
        ok(call::<BlameFile>(c, params).await);
        assert_eq!(productivity.blame.cache().len(), 1);
        ok(call::<SearchRebuild>(c, json!({ "repoId": s.id() })).await);
        let branches = || productivity.search.size_of(SearchKind::Branch);
        let files = || productivity.search.size_of(SearchKind::File);
        assert!(branches() > 0 && files() > 0);
        let commands = productivity.search.size_of(SearchKind::Command);
        ok(call::<ReposClose>(c, json!({ "repoId": s.id() })).await);
        eventually(|| productivity.blame.cache().is_empty()).await;
        eventually(|| branches() == 0 && files() == 0).await;
        assert_eq!(productivity.search.size_of(SearchKind::Command), commands);
        s.f.dispose().await;
    });
}

async fn query(s: &Setup, text: &str, kinds: Option<&[&str]>) -> Vec<Value> {
    let mut p = json!({ "text": text, "repoId": s.id() });
    if let Some(k) = kinds {
        p["kinds"] = json!(k);
    }
    ok(call::<SearchQuery>(&s.f.client, p).await)["hits"]
        .as_array()
        .unwrap()
        .clone()
}

fn search(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        ok(call::<SearchRebuild>(&s.f.client, json!({ "repoId": s.id() })).await);
        let ids = |hits: &[Value], key: &str| -> Vec<String> {
            hits.iter()
                .map(|h| h[key].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            ids(&query(&s, "login", Some(&["branch"])).await, "id"),
            ["refs/heads/feature/login"]
        );
        assert_eq!(
            ids(&query(&s, "v1", Some(&["tag"])).await, "label"),
            ["v1.0"]
        );
        assert_eq!(
            ids(&query(&s, "readme", Some(&["file"])).await, "id"),
            ["README.md"]
        );
        // The command palette lists the commands registered in the core.
        assert!(!query(&s, "cherry", Some(&["command"])).await.is_empty());

        // The real watcher refreshes the session; a rebuild then finds the new branch. An
        // FSEvents stream (macOS) goes live a moment after the watch starts, and a change before
        // that is never reported: let it start first (as `core_int` does before its commit).
        support::sleep(1000).await;
        s.git(&["branch", "hotfix/urgent"]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            ok(call::<SearchRebuild>(&s.f.client, json!({ "repoId": s.id() })).await);
            if query(&s, "urgent", Some(&["branch"]))
                .await
                .iter()
                .any(|h| h["label"] == "hotfix/urgent")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "new branch never found"
            );
            support::sleep(50).await;
        }
        s.f.dispose().await;
    });
}

fn settings_and_profiles(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let app_data_dir = temp_dir("ga-e2e-settings-");
        let first = setup(
            &iso,
            kind,
            &spawn,
            SetupOptions {
                events: vec!["settings.changed", "profile.changed"],
                app_data_dir: Some(app_data_dir.clone()),
                keep_app_data: true,
            },
        )
        .await;
        let c1 = &first.f.client;
        ok(call::<SettingsSet>(
            c1,
            json!({ "key": "ui.notificationPosition", "value": "top-left" }),
        )
        .await);
        let got = ok(call::<SettingsGet>(c1, json!({ "key": "ui.notificationPosition" })).await);
        assert_eq!(got["value"], "top-left");
        assert_eq!(got["origin"], "app");
        let bad =
            call::<SettingsSet>(c1, json!({ "key": "ui.notificationPosition", "value": 42 })).await;
        assert_eq!(code_of(&bad), ErrorCode::InvalidArgument);
        let work = ok(call::<ProfilesCreate>(
            c1,
            json!({ "name": "Work", "identity": { "name": "Ada at Work", "email": "ada@work.example" } }),
        )
        .await);
        let work_id = work["id"].clone();
        ok(call::<ProfilesSwitch>(c1, json!({ "id": work_id })).await);
        assert_eq!(
            ok(call::<ProfilesList>(c1, json!({})).await)["activeId"],
            work_id
        );
        eventually(|| support::seen(&first.f.events, "profile.changed")).await;
        first.f.dispose().await;

        // A new core on the same app data directory reads both back.
        let second = setup(
            &iso,
            kind,
            &spawn,
            SetupOptions {
                app_data_dir: Some(app_data_dir.clone()),
                keep_app_data: true,
                ..SetupOptions::default()
            },
        )
        .await;
        let c2 = &second.f.client;
        assert_eq!(
            ok(call::<SettingsGet>(c2, json!({ "key": "ui.notificationPosition" })).await)["value"],
            "top-left"
        );
        let listed = ok(call::<ProfilesList>(c2, json!({})).await);
        assert_eq!(listed["activeId"], work_id);
        let profile = listed["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == work_id)
            .unwrap()
            .clone();
        assert_eq!(
            profile["identity"],
            json!({ "name": "Ada at Work", "email": "ada@work.example" })
        );
        ok(call::<SettingsReset>(c2, json!({ "key": "ui.notificationPosition" })).await);
        assert_eq!(
            ok(call::<SettingsGet>(c2, json!({ "key": "ui.notificationPosition" })).await)["origin"],
            "default"
        );
        second.f.dispose().await;
        let _ = std::fs::remove_dir_all(&app_data_dir);
    });
}

fn workspaces(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        let other = RepoFixture::in_env(&iso)
            .commit("o", CommitOptions::with_files([("o.txt", "o\n")]))
            .build()
            .unwrap();
        let c = &s.f.client;
        let ws = ok(call::<WorkspacesCreate>(c, json!({ "name": "Team" })).await);
        for p in [s.repo.path(), other.path()] {
            ok(call::<WorkspacesAddRepo>(
                c,
                json!({ "workspaceId": ws["id"], "path": p.to_string_lossy() }),
            )
            .await);
        }
        let got = ok(call::<WorkspacesGet>(c, json!({ "id": ws["id"] })).await);
        let mut paths: Vec<String> = got["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_owned())
            .collect();
        paths.sort();
        let mut expected = vec![
            s.repo.path().to_string_lossy().into_owned(),
            other.path().to_string_lossy().into_owned(),
        ];
        expected.sort();
        assert_eq!(paths, expected);
        assert_eq!(
            ok(call::<WipRepos>(c, json!({ "workspaceId": ws["id"] })).await)["repos"],
            json!([])
        );

        std::fs::write(other.path().join("new.txt"), "untracked\n").unwrap();
        let wip = ok(call::<WipRepos>(c, json!({ "workspaceId": ws["id"] })).await);
        assert_eq!(wip["examined"], 2);
        let repos = wip["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0]["path"], json!(other.path().to_string_lossy()));
        assert_eq!(repos[0]["untracked"], 1);
        assert_eq!(repos[0]["dirty"], true);
        let listed = ok(call::<WorkspacesList>(c, json!({})).await);
        assert!(
            listed["workspaces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["name"] == "Team")
        );
        s.f.dispose().await;
    });
}

fn working_files(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        let c = &s.f.client;
        let read = ok(call::<FilesRead>(c, json!({ "repoId": s.id(), "path": "a.txt" })).await);
        assert_eq!(read["content"], "one\nTWO\nthree\n");
        assert_eq!(read["eol"], "lf");
        assert_eq!(read["binary"], false);
        let w = ok(call::<FilesWrite>(
            c,
            json!({
                "repoId": s.id(),
                "path": "a.txt",
                "content": "one\nTWO\nthree\nfour\n",
                "encoding": "utf-8",
                "eol": "lf",
                "stage": true,
                "expected": read["version"],
            }),
        )
        .await);
        assert_eq!(w["value"]["changed"], true);
        assert_eq!(w["value"]["staged"], true);
        assert_eq!(s.git(&["status", "--porcelain"]), "M  a.txt");
        ok(call::<UndoUndo>(c, json!({ "repoId": s.id() })).await);
        assert_eq!(
            std::fs::read_to_string(s.repo.path().join("a.txt")).unwrap(),
            "one\nTWO\nthree\n"
        );
        assert_eq!(s.git(&["status", "--porcelain"]), "");

        let outside = s.repo.path().join("..").join("outside-e2e.txt");
        for path in [
            "../outside-e2e.txt".to_owned(),
            outside.to_string_lossy().into_owned(),
            ".git/config".to_owned(),
            "sub/../../x".to_owned(),
        ] {
            let res = call::<FilesWrite>(
                c,
                json!({ "repoId": s.id(), "path": path, "content": "x", "encoding": "utf-8", "eol": "lf" }),
            )
            .await;
            assert_eq!(code_of(&res), ErrorCode::InvalidArgument, "{path}");
            let res = call::<FilesRead>(c, json!({ "repoId": s.id(), "path": path })).await;
            assert_eq!(code_of(&res), ErrorCode::InvalidArgument, "{path}");
        }
        assert!(!outside.exists());
        s.f.dispose().await;
    });
}

/// The bytes of a `terminal.data` payload in its JSON form (`$bin` marker, array or text).
fn data_text(payload: &Value) -> String {
    let d = &payload["data"];
    let bytes = if let Some(b64) = d.get("b64").and_then(Value::as_str) {
        gitaverse_api::wire::from_base64(b64).unwrap_or_default()
    } else if let Some(items) = d.as_array() {
        items
            .iter()
            .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
            .collect()
    } else {
        d.as_str().unwrap_or_default().as_bytes().to_vec()
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

fn terminal(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(
            &iso,
            kind,
            &spawn,
            SetupOptions {
                events: vec![
                    "terminal.opened",
                    "terminal.data",
                    "terminal.resized",
                    "terminal.closed",
                ],
                ..SetupOptions::default()
            },
        )
        .await;
        let c = &s.f.client;
        let opened =
            call::<TerminalOpen>(c, json!({ "repoId": s.id(), "cols": 80, "rows": 24 })).await;
        let t = match opened {
            Ok(t) => t,
            Err(e) => {
                // No pty can be opened on this machine (TS: node-pty has no prebuilt binary).
                eprintln!(
                    "skipped: pty unavailable: {} {}",
                    e.code.as_str(),
                    e.message.fallback
                );
                s.f.dispose().await;
                return;
            }
        };
        assert_eq!(
            t["info"]["worktree"],
            json!(s.repo.path().to_string_lossy())
        );
        assert_eq!(t["info"]["state"], "running");
        let output = || -> String {
            payloads(&s.f.events, "terminal.data")
                .iter()
                .map(data_text)
                .collect()
        };
        ok(call::<TerminalWrite>(
            c,
            json!({ "id": t["id"], "data": "printf 'e2e-%s\\n' $(basename \"$PWD\")\r" }),
        )
        .await);
        let dir_name = s
            .repo
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        eventually_within(10_000, || output().contains(&format!("e2e-{dir_name}"))).await;

        ok(call::<TerminalResize>(c, json!({ "id": t["id"], "cols": 120, "rows": 40 })).await);
        eventually(|| support::seen(&s.f.events, "terminal.resized")).await;
        assert_eq!(
            ok(call::<TerminalList>(c, json!({ "repoId": s.id() })).await)["terminals"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        ok(call::<TerminalClose>(c, json!({ "id": t["id"] })).await);
        eventually(|| support::seen(&s.f.events, "terminal.closed")).await;
        assert_eq!(
            ok(call::<TerminalList>(c, json!({ "repoId": s.id() })).await)["terminals"],
            json!([])
        );
        s.f.dispose().await;
    });
}

fn folders(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let f = boot_feature_core(
            &iso,
            kind,
            &spawn,
            BootOptions {
                events: vec!["folders.scanProgress"],
                ..BootOptions::default()
            },
            |_| {},
        )
        .await;
        let folder = workspace_folder(&iso, &iso.root().join("folder")).unwrap();
        let c = &f.client;
        let root = folder.root.to_string_lossy().into_owned();
        let scan = ok(call::<FoldersScan>(c, json!({ "path": root, "scanId": "e2e-1" })).await);
        let repos = scan["repos"].as_array().unwrap();
        let rels: Vec<&str> = repos.iter().map(|r| r["rel"].as_str().unwrap()).collect();
        let mut expected = vec![
            "archive/site.git",
            "shop/api",
            "shop/api-hotfix",
            "shop/web",
            "tools/scripts",
        ];
        if cfg!(unix) {
            expected.insert(0, "tool-link");
        }
        assert_eq!(rels, expected);
        assert_eq!(scan["depthLimited"], true);
        let kind_of = |rel: &str| {
            repos.iter().find(|r| r["rel"] == rel).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(kind_of("archive/site.git"), "bare");
        assert_eq!(kind_of("shop/api-hotfix"), "linkedWorktree");
        eventually(|| {
            let found: usize = payloads(&f.events, "folders.scanProgress")
                .iter()
                .filter(|p| p["scanId"] == "e2e-1")
                .map(|p| p["found"].as_array().unwrap().len())
                .sum();
            found == expected.len()
        })
        .await;

        let paths: Vec<&str> = repos.iter().map(|r| r["path"].as_str().unwrap()).collect();
        let summaries = ok(call::<FoldersRepos>(c, json!({ "paths": paths })).await);
        let rows = summaries["repos"].as_array().unwrap();
        let row = |rel: &str| {
            let path = folder.root.join(rel).to_string_lossy().into_owned();
            rows.iter()
                .find(|r| r["path"] == json!(path))
                .unwrap()
                .clone()
        };
        let api = row("shop/api");
        assert_eq!(api["branch"], "main");
        assert_eq!(api["changed"], 3);
        assert_eq!(api["dirty"], true);
        assert_eq!(api["lastCommit"]["summary"], "Add the orders endpoint");
        let web = row("shop/web");
        assert_eq!(web["upstream"]["ahead"], 2);
        assert_eq!(web["dirty"], false);
        assert_eq!(row("tools/scripts")["head"], "detached");
        let failures = summaries["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(
            failures[0]["path"],
            json!(folder.archive_site.to_string_lossy())
        );
        assert_eq!(rows.len(), expected.len() - 1);
        f.dispose().await;
    });
}

fn exists(p: &Path) -> bool {
    p.exists()
}

fn maintenance_and_diagnostics(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, SetupOptions::default()).await;
        let c = &s.f.client;
        let caps = ok(call::<MaintenanceCapabilities>(c, json!({ "repoId": s.id() })).await);
        let supported = caps["supported"].as_array().unwrap();
        assert!(supported.contains(&json!("gc")) && supported.contains(&json!("commit-graph")));
        let run = ok(call::<MaintenanceRun>(
            c,
            json!({ "repoId": s.id(), "tasks": ["gc", "commit-graph"], "gc": { "prune": "now" } }),
        )
        .await);
        assert_eq!(run["report"]["status"], "ok");
        let tasks: Vec<(String, String)> = run["report"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["task"].as_str().unwrap().to_owned(),
                    t["status"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            tasks,
            [
                ("gc".to_owned(), "done".to_owned()),
                ("commit-graph".to_owned(), "done".to_owned()),
            ]
        );
        let info = s.repo.git_dir().join("objects").join("info");
        assert!(exists(&info.join("commit-graph")) || exists(&info.join("commit-graphs")));
        // The repository still reads after its pools were stopped for gc.
        assert!(
            ok(call::<RefsList>(c, json!({ "repoId": s.id() })).await)
                .to_string()
                .contains("refs/heads/feature/login")
        );
        let bad = call::<MaintenanceRun>(
            c,
            json!({ "repoId": s.id(), "tasks": ["gc"], "gc": { "prune": "--now" } }),
        )
        .await;
        assert_eq!(code_of(&bad), ErrorCode::InvalidArgument);

        let diag = ok(call::<DiagnosticsExport>(c, json!({})).await);
        let text = diag["json"].as_str().unwrap();
        let bundle: Value = serde_json::from_str(text).unwrap();
        assert_eq!(bundle["app"]["name"], "gitaverse");
        assert_eq!(bundle["repositories"].as_array().unwrap().len(), 1);
        assert!(!text.contains(&*iso.home().to_string_lossy()));
        s.f.dispose().await;
    });
}

#[test]
fn productivity_blame_attributes_every_line_to_its_commit_and_author_cached_second_call_agrees() {
    for kind in TRANSPORT_KINDS {
        blame(kind);
    }
}

#[test]
fn productivity_closing_a_repository_releases_its_blame_and_search_entries() {
    for kind in TRANSPORT_KINDS {
        close_releases(kind);
    }
}

#[test]
fn productivity_search_finds_branches_tags_files_and_commands_and_follows_a_new_branch() {
    for kind in TRANSPORT_KINDS {
        search(kind);
    }
}

#[test]
fn productivity_settings_and_profiles_round_trip_and_survive_a_restart_of_the_core() {
    for kind in TRANSPORT_KINDS {
        settings_and_profiles(kind);
    }
}

#[test]
fn productivity_workspaces_group_repositories_and_report_their_work_in_progress() {
    for kind in TRANSPORT_KINDS {
        workspaces(kind);
    }
}

#[test]
fn productivity_working_files_read_and_write_inside_the_worktree_undoable_refusal_outside() {
    for kind in TRANSPORT_KINDS {
        working_files(kind);
    }
}

#[test]
fn productivity_terminal_open_a_real_pty_run_a_command_resize_close() {
    for kind in TRANSPORT_KINDS {
        terminal(kind);
    }
}

#[test]
fn productivity_maintenance_runs_gc_and_commit_graph_diagnostics_export_a_redacted_bundle() {
    for kind in TRANSPORT_KINDS {
        maintenance_and_diagnostics(kind);
    }
}

#[test]
fn productivity_folders_scan_a_folder_and_summarise_the_repositories_found() {
    for kind in TRANSPORT_KINDS {
        folders(kind);
    }
}
