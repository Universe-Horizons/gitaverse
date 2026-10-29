//! Port of `__e2e__/ui-flows.e2e.test.ts`: the core as the future UI drives it. `create_core`
//! with the real git CLI engines, real files and real watchers, the read, app-state and local
//! method groups, and clients over each transport (in process, and the channel transport that
//! replaces the TS `MessagePort` of a worker or utility process).
//!
//! One session per transport walks a repository with branches and a merge through reading
//! (graph, log, refs, status, diffs), staging files and single hunks, commits (amend included),
//! branches, tags, stashes, reset and revert, and undo/redo of each, collecting the events a UI
//! listens to. The error paths (not a repository, `index.lock`, checkout of a dirty tree) and
//! cancellation (of reads, of a queued command by token and by `commands.cancel`) follow.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::{ApiCallOptions, ApiClient, Spawner};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, MergeOptions, ObservableState, RemoteOptions,
    Repo, RepoFixture, RepoFixtureBuilder, ScenarioName, TagOptions,
};
use gitaverse_host::methods::{
    BranchCheckout, BranchCreate, BranchDelete, BranchRename, CommandsCancel, CommitCreate,
    CommitDetails, CommitsSearch, DiffFile, DiffSummary, GraphOpen, HistoryReset, HistoryRevert,
    RefsList, ReposOpen, StagingDiscard, StagingStage, StagingStageHunks, StashList, StashPop,
    StashPush, StatusGet, TagCreate, TagDelete, TagMove, TagRename, UndoEntries, UndoRedo,
    UndoUndo,
};
use gitaverse_host::test_support::{RealCore, boot_real_core};
use gitaverse_kernel::{CancellationToken, ErrorCode, Release};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::{TRANSPORT_KINDS, TransportKind, attach_client, parts};
use support::{
    Events, call, code_of, eventually, graph_rows, label_names, ok, record, run, send, sleep,
    status_triples,
};

/// Events a UI subscribes to.
const UI_EVENTS: [&str; 6] = [
    "repo.changed",
    "graph.replaced",
    "op.started",
    "op.output",
    "op.finished",
    "journal.changed",
];

struct Ui {
    repo: Repo,
    rc: RealCore,
    client: ApiClient,
    repo_id: String,
    events: Events,
    _subscription: Release,
    _attachment: Release,
}

impl Ui {
    /// The repository as git sees it, without the core's own refs (`refs/gitaverse/*`).
    fn state(&self) -> ObservableState {
        let mut s = self.repo.state().unwrap();
        s.refs.retain(|k, _| !k.starts_with("refs/gitaverse/"));
        s
    }

    fn text(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.repo.path().join(rel)).ok()
    }

    fn write(&self, rel: &str, content: &str) {
        std::fs::write(self.repo.path().join(rel), content).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        self.repo.git(args).unwrap().stdout_text().trim().to_owned()
    }

    async fn call<M: gitaverse_api::Method>(&self, params: Value) -> Value {
        ok(call::<M>(&self.client, params).await)
    }

    fn id(&self) -> Value {
        json!(self.repo_id)
    }

    fn events_named(&self, name: &str) -> Vec<Value> {
        support::payloads(&self.events, name)
    }

    async fn dispose(self) {
        self.client.dispose();
        self.rc.core.dispose().await;
        let _ = std::fs::remove_dir_all(&self.rc.app_data_dir);
    }
}

/// How many `repo.changed` events with the worktree area were recorded.
fn worktree_changes(events: &Events) -> usize {
    support::payloads(events, "repo.changed")
        .iter()
        .filter(|p| {
            p["areas"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "worktree"))
        })
        .count()
}

async fn open(
    iso: &IsolatedGitEnv,
    builder: RepoFixtureBuilder,
    kind: TransportKind,
    spawn: &Spawner,
) -> Ui {
    let repo = builder.build().unwrap();
    let rc = boot_real_core(parts(iso), Arc::clone(spawn), |_| {}).await;
    let (client, attachment) = attach_client(&rc.core, kind);
    let (events, subscription) = record(&client, &UI_EVENTS);
    let opened =
        ok(call::<ReposOpen>(&client, json!({ "path": repo.path().to_string_lossy() })).await);
    // The worktree watch arms after the open and then refreshes the worktree once: wait for
    // that refresh, so the first external change is seen by the watch and not mistaken for it.
    eventually(|| worktree_changes(&events) > 0).await;
    Ui {
        repo_id: opened["repoId"].as_str().unwrap().to_owned(),
        repo,
        rc,
        client,
        events,
        _subscription: subscription,
        _attachment: attachment,
    }
}

/// Twelve numbered lines: edits to line 1 and line 12 make two hunks with default context.
fn twelve() -> String {
    (1..=12).fold(String::new(), |mut s, i| {
        s.push_str("line ");
        s.push_str(&i.to_string());
        s.push('\n');
        s
    })
}

/// History with a feature branch merged into main (no fast-forward) and an annotated tag.
fn merged_history(iso: &IsolatedGitEnv) -> RepoFixtureBuilder {
    RepoFixture::in_env(iso)
        .commit(
            "a",
            CommitOptions::with_files([
                ("README.md", "hello\n".to_owned()),
                ("notes.txt", twelve()),
            ]),
        )
        .commit(
            "b",
            CommitOptions::with_files([("src/app.ts", "export const v = 1;\n")]),
        )
        .branch(
            "feature",
            BranchOptions {
                at: Some("b".to_owned()),
                checkout: true,
            },
        )
        .commit(
            "f1",
            CommitOptions::with_files([("feature.txt", "feature work\n")]),
        )
        .checkout("main", CheckoutOptions::default())
        .commit(
            "c",
            CommitOptions::with_files([("docs/guide.md", "# Guide\n")]),
        )
        .merge(["feature"], MergeOptions::label("m").no_ff())
        .tag(
            "v1",
            TagOptions {
                message: Some("release one".to_owned()),
                ..TagOptions::default()
            },
        )
}

fn names_of(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_owned())
        .collect()
}

fn ui_session(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(&iso, merged_history(&iso), kind, &spawn).await;
        let id = ui.id();
        let repo = &ui.repo;

        // --- read: graph with the merge, log, refs ------------------------------------------
        let handle = ui
            .call::<GraphOpen>(json!({ "repoId": id, "order": "topo" }))
            .await;
        assert_eq!(handle["complete"], true);
        let rows = graph_rows(&ui.client, handle["id"].as_str().unwrap(), 0, 50).await;
        assert_eq!(rows.len(), 5);
        let top = &rows[0];
        assert_eq!(top["oid"], repo.oid("m"));
        assert_eq!(top["isMerge"], true);
        let top_labels = label_names(top);
        assert!(top_labels.iter().any(|n| n == "main") && top_labels.iter().any(|n| n == "v1"));
        assert!(rows.iter().any(|r| r["lane"].as_u64().unwrap() > 0));
        assert!(
            top["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "merge")
        );
        let feature = rows.iter().find(|r| r["oid"] == repo.oid("f1")).unwrap();
        assert!(label_names(feature).iter().any(|n| n == "feature"));

        let log = ui
            .call::<CommitsSearch>(json!({ "repoId": id, "query": { "refs": "all" } }))
            .await;
        let oids: Vec<&str> = log["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["oid"].as_str().unwrap())
            .collect();
        for l in ["a", "b", "c", "f1", "m"] {
            assert!(oids.contains(&repo.oid(l)), "{l}");
        }
        let details = ui
            .call::<CommitDetails>(json!({ "repoId": id, "oid": repo.oid("m") }))
            .await;
        assert_eq!(details["commit"]["parents"].as_array().unwrap().len(), 2);

        let refs = ui.call::<RefsList>(json!({ "repoId": id })).await;
        let mut local = names_of(&refs, "local");
        local.sort();
        assert_eq!(local, ["refs/heads/feature", "refs/heads/main"]);
        assert_eq!(names_of(&refs, "tags"), ["refs/tags/v1"]);
        assert_eq!(
            ui.call::<StatusGet>(json!({ "repoId": id })).await["entries"],
            json!([])
        );

        // --- an external edit: repo.changed, status, diffs ----------------------------------
        let edited = twelve()
            .replacen("line 1\n", "line one\n", 1)
            .replace("line 12\n", "line twelve\n");
        let seen = worktree_changes(&ui.events);
        ui.write("notes.txt", &edited);
        ui.write("new file.txt", "brand new\n");
        eventually(|| worktree_changes(&ui.events) > seen).await;
        let dirty = ui.call::<StatusGet>(json!({ "repoId": id })).await;
        assert_eq!(
            status_triples(&dirty),
            [
                ("notes.txt".into(), ".".into(), "M".into()),
                ("new file.txt".into(), "?".into(), "?".into()),
            ]
        );
        let worktree_diff = ui
            .call::<DiffFile>(
                json!({ "repoId": id, "spec": { "kind": "worktree" }, "path": "notes.txt" }),
            )
            .await;
        assert_eq!(worktree_diff["hunks"].as_array().unwrap().len(), 2);
        let summary = ui
            .call::<DiffSummary>(json!({ "repoId": id, "spec": { "kind": "worktree" } }))
            .await;
        assert!(
            summary["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"] == "notes.txt")
        );

        // --- stage one hunk, then a whole file --------------------------------------------------
        let before_staging = ui.state();
        ui.call::<StagingStageHunks>(json!({
            "repoId": id,
            "selection": { "path": "notes.txt", "hunks": [{ "index": 0 }] },
        }))
        .await;
        let staged = ui
            .call::<DiffFile>(
                json!({ "repoId": id, "spec": { "kind": "index" }, "path": "notes.txt" }),
            )
            .await;
        let hunks = staged["hunks"].as_array().unwrap();
        assert_eq!(hunks.len(), 1);
        assert!(
            hunks[0]["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l["kind"] == "add" && l["text"] == "line one")
        );
        let rest = ui
            .call::<DiffFile>(
                json!({ "repoId": id, "spec": { "kind": "worktree" }, "path": "notes.txt" }),
            )
            .await;
        assert_eq!(rest["hunks"].as_array().unwrap().len(), 1);
        assert!(ui.git(&["show", ":notes.txt"]).contains("line one"));
        assert!(!ui.git(&["show", ":notes.txt"]).contains("line twelve"));

        ui.call::<StagingStage>(json!({ "repoId": id, "paths": ["new file.txt"] }))
            .await;
        let after_staging = ui.state();
        let status = ui.call::<StatusGet>(json!({ "repoId": id })).await;
        assert_eq!(
            status_triples(&status),
            [
                ("new file.txt".into(), "A".into(), ".".into()),
                ("notes.txt".into(), "M".into(), "M".into()),
            ]
        );

        // --- commit, then amend -----------------------------------------------------------------
        let committed = ui
            .call::<CommitCreate>(json!({ "repoId": id, "message": "Stage part of the notes" }))
            .await;
        let first = committed["value"].as_str().unwrap().to_owned();
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), first);
        assert_eq!(ui.git(&["rev-parse", "HEAD^"]), repo.oid("m"));
        let after_commit = ui.state();

        ui.call::<StagingStage>(json!({ "repoId": id, "paths": ["notes.txt"] }))
            .await;
        let before_amend = ui.state();
        let amended = ui
            .call::<CommitCreate>(
                json!({ "repoId": id, "message": "All of the notes", "amend": true }),
            )
            .await;
        let second = amended["value"].as_str().unwrap().to_owned();
        assert_ne!(second, first);
        assert_eq!(ui.git(&["rev-parse", "HEAD^"]), repo.oid("m"));
        assert_eq!(ui.git(&["log", "-1", "--format=%s"]), "All of the notes");
        assert!(ui.git(&["show", "HEAD:notes.txt"]).contains("line twelve"));
        assert_eq!(
            ui.call::<StatusGet>(json!({ "repoId": id })).await["entries"],
            json!([])
        );
        let after_amend = ui.state();

        // The graph follows the commits (a new handle replaces the open one).
        eventually(|| support::seen(&ui.events, "graph.replaced")).await;

        // --- undo the amend, the commit and the staging; redo all of it ---------------------
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before_amend);
        assert_eq!(ui.state().head.oid.as_deref(), Some(first.as_str()));
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), after_commit);
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), after_staging);
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before_staging);
        assert_eq!(ui.text("notes.txt").as_deref(), Some(edited.as_str()));
        for _ in 0..5 {
            ui.call::<UndoRedo>(json!({ "repoId": id })).await;
        }
        assert_eq!(ui.state(), after_amend);
        let journal = ui.call::<UndoEntries>(json!({ "repoId": id })).await;
        let types: Vec<&str> = journal["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["stageHunks", "stage", "commit", "stage", "commit"]);
        assert!(
            journal["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["status"] == "done")
        );

        // --- branches ---------------------------------------------------------------------------
        ui.call::<BranchCreate>(json!({ "repoId": id, "name": "topic", "startPoint": "feature" }))
            .await;
        ui.call::<BranchCheckout>(json!({ "repoId": id, "target": "topic" }))
            .await;
        assert_eq!(ui.git(&["symbolic-ref", "HEAD"]), "refs/heads/topic");
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("f1"));
        ui.call::<BranchRename>(json!({ "repoId": id, "from": "topic", "to": "topic-renamed" }))
            .await;
        assert_eq!(
            ui.git(&["symbolic-ref", "HEAD"]),
            "refs/heads/topic-renamed"
        );
        ui.call::<BranchCheckout>(json!({ "repoId": id, "target": "main" }))
            .await;
        let before_delete = ui.state();
        ui.call::<BranchDelete>(json!({ "repoId": id, "names": ["topic-renamed"] }))
            .await;
        let names = names_of(&ui.call::<RefsList>(json!({ "repoId": id })).await, "local");
        assert!(!names.iter().any(|n| n == "refs/heads/topic-renamed"));
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before_delete);
        ui.call::<UndoRedo>(json!({ "repoId": id })).await;
        let mut names = names_of(&ui.call::<RefsList>(json!({ "repoId": id })).await, "local");
        names.sort();
        assert_eq!(names, ["refs/heads/feature", "refs/heads/main"]);

        // --- tags: lightweight, annotated, rename, move, delete -----------------------------
        ui.call::<TagCreate>(json!({ "repoId": id, "name": "light", "target": repo.oid("c") }))
            .await;
        ui.call::<TagCreate>(json!({ "repoId": id, "name": "v2", "message": "release two" }))
            .await;
        assert_eq!(ui.git(&["cat-file", "-t", "refs/tags/v2"]), "tag");
        assert_eq!(ui.git(&["rev-parse", "light^{commit}"]), repo.oid("c"));
        ui.call::<TagRename>(json!({ "repoId": id, "from": "light", "to": "lighter" }))
            .await;
        ui.call::<TagMove>(json!({ "repoId": id, "name": "lighter", "target": repo.oid("a") }))
            .await;
        assert_eq!(ui.git(&["rev-parse", "lighter^{commit}"]), repo.oid("a"));
        ui.call::<TagDelete>(json!({ "repoId": id, "names": ["lighter", "v2"] }))
            .await;
        assert_eq!(
            names_of(&ui.call::<RefsList>(json!({ "repoId": id })).await, "tags"),
            ["refs/tags/v1"]
        );
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        let mut tags = names_of(&ui.call::<RefsList>(json!({ "repoId": id })).await, "tags");
        tags.sort();
        assert_eq!(tags, ["refs/tags/lighter", "refs/tags/v1", "refs/tags/v2"]);
        ui.call::<UndoRedo>(json!({ "repoId": id })).await;

        // --- stash push and pop -----------------------------------------------------------------
        ui.write("README.md", "stashed change\n");
        ui.write("scratch.txt", "untracked\n");
        let before_stash = ui.state();
        ui.call::<StashPush>(
            json!({ "repoId": id, "message": "wip readme", "includeUntracked": true }),
        )
        .await;
        assert_eq!(ui.text("README.md").as_deref(), Some("hello\n"));
        assert_eq!(
            ui.call::<StatusGet>(json!({ "repoId": id })).await["entries"],
            json!([])
        );
        let stashes = ui.call::<StashList>(json!({ "repoId": id })).await;
        let list = stashes["stashes"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0]["message"].as_str().unwrap().contains("wip readme"));
        ui.call::<StashPop>(json!({ "repoId": id, "index": 0 }))
            .await;
        assert_eq!(ui.text("README.md").as_deref(), Some("stashed change\n"));
        assert_eq!(ui.text("scratch.txt").as_deref(), Some("untracked\n"));
        assert_eq!(
            ui.call::<StashList>(json!({ "repoId": id })).await["stashes"],
            json!([])
        );
        assert_eq!(ui.state(), before_stash);
        // Undo the pop (the stash comes back), then undo the push (the changes come back).
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(
            ui.call::<StashList>(json!({ "repoId": id })).await["stashes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.text("README.md").as_deref(), Some("stashed change\n"));
        ui.call::<StagingDiscard>(json!({
            "repoId": id,
            "target": { "kind": "paths", "paths": "all" },
            "untracked": true,
        }))
        .await;
        assert_eq!(
            ui.call::<StatusGet>(json!({ "repoId": id })).await["entries"],
            json!([])
        );

        // --- reset (hard) and revert --------------------------------------------------------
        let tip = ui.git(&["rev-parse", "HEAD"]);
        let before_reset = ui.state();
        ui.call::<HistoryReset>(json!({ "repoId": id, "target": repo.oid("c"), "mode": "hard" }))
            .await;
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("c"));
        assert!(ui.text("feature.txt").is_none());
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before_reset);
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), tip);

        let reverted = ui
            .call::<HistoryRevert>(json!({ "repoId": id, "oids": [repo.oid("c")] }))
            .await;
        assert!(reverted["journalEntryId"].is_string());
        assert_eq!(ui.git(&["rev-parse", "HEAD^"]), tip);
        assert!(ui.text("docs/guide.md").is_none());
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before_reset);
        ui.call::<UndoRedo>(json!({ "repoId": id })).await;
        assert_eq!(ui.git(&["rev-parse", "HEAD^"]), tip);

        // --- events a UI renders ----------------------------------------------------------------
        eventually(|| {
            ui.events_named("repo.changed")
                .iter()
                .any(|p| p["cause"] == "command")
        })
        .await;
        for name in [
            "op.started",
            "op.finished",
            "journal.changed",
            "repo.changed",
        ] {
            assert!(support::seen(&ui.events, name), "{name}");
        }
        assert_eq!(
            ui.events_named("op.finished").len(),
            ui.events_named("op.started").len()
        );
        assert!(
            ui.events_named("repo.changed")
                .iter()
                .all(|p| p["repoId"] == id)
        );
        ui.dispose().await;
    });
}

#[test]
fn a_ui_session_reads_stages_commits_branches_tags_stashes_resets_reverts_undoes_and_redoes() {
    for kind in TRANSPORT_KINDS {
        ui_session(kind);
    }
}

#[test]
fn soft_and_mixed_resets_the_pushed_commit_warning_and_checking_out_a_tag_detached_each_undone() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        // a and b are pushed to origin; c and d are local only. Tag v1 points at b.
        let builder = RepoFixture::in_env(&iso)
            .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
            .commit("b", CommitOptions::with_files([("b.txt", "b\n")]))
            .remote("origin", RemoteOptions::default())
            .tag(
                "v1",
                TagOptions {
                    at: Some("b".to_owned()),
                    ..TagOptions::default()
                },
            )
            .commit("c", CommitOptions::with_files([("c.txt", "c\n")]))
            .commit("d", CommitOptions::with_files([("d.txt", "d\n")]));
        let ui = open(&iso, builder, TransportKind::InProcess, &spawn).await;
        let id = ui.id();
        let repo = &ui.repo;
        let start = ui.state();

        // Soft reset over a local-only commit: no warning, d's change stays staged.
        let soft = ui
            .call::<HistoryReset>(json!({ "repoId": id, "target": repo.oid("c"), "mode": "soft" }))
            .await;
        assert_eq!(soft["warnings"], json!([]));
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("c"));
        let status = ui.call::<StatusGet>(json!({ "repoId": id })).await;
        let pairs: Vec<(String, String)> = status_triples(&status)
            .into_iter()
            .map(|(p, i, _)| (p, i))
            .collect();
        assert_eq!(pairs, [("d.txt".to_owned(), "A".to_owned())]);
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), start);

        // Mixed reset below the pushed b, with unpublished commits on top: HEAD itself is not
        // published, so the warning comes from the dropped-commit listing (a log range).
        let mixed = ui
            .call::<HistoryReset>(json!({ "repoId": id, "target": repo.oid("a"), "mode": "mixed" }))
            .await;
        let codes: Vec<&str> = mixed["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["code"].as_str().unwrap())
            .collect();
        assert_eq!(codes, ["reset.dropsPublished"]);
        assert!(
            mixed["warnings"][0]["details"]["commits"]
                .to_string()
                .contains(repo.oid("b"))
        );
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("a"));
        let status = ui.call::<StatusGet>(json!({ "repoId": id })).await;
        assert_eq!(
            status_triples(&status),
            [
                ("b.txt".into(), "?".into(), "?".into()),
                ("c.txt".into(), "?".into(), "?".into()),
                ("d.txt".into(), "?".into(), "?".into()),
            ]
        );
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), start);

        // Checking out a tag detaches HEAD at its commit; undo returns to main.
        let detached = ui
            .call::<BranchCheckout>(json!({ "repoId": id, "target": "v1" }))
            .await;
        assert_eq!(detached["value"]["head"]["kind"], "detached");
        assert_eq!(detached["value"]["head"]["oid"], repo.oid("b"));
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("b"));
        assert!(ui.state().head.ref_name.is_none());
        assert!(ui.text("d.txt").is_none());
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), start);
        ui.call::<UndoRedo>(json!({ "repoId": id })).await;
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), repo.oid("b"));
        ui.dispose().await;
    });
}

// --- error paths -----------------------------------------------------------------------------------

#[test]
fn opening_a_directory_that_is_not_a_repository_answers_not_a_repository() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(
            &iso,
            ScenarioName::Basic.apply(RepoFixture::in_env(&iso)),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let plain = iso.home().join("not a repo");
        std::fs::create_dir_all(&plain).unwrap();
        let r = call::<ReposOpen>(&ui.client, json!({ "path": plain.to_string_lossy() })).await;
        assert_eq!(code_of(&r), ErrorCode::NotARepository);
        let r = call::<StatusGet>(&ui.client, json!({ "repoId": "unknown" })).await;
        assert!(matches!(
            code_of(&r),
            ErrorCode::NotFound | ErrorCode::InvalidArgument
        ));
        ui.dispose().await;
    });
}

#[test]
fn a_present_index_lock_makes_writes_fail_with_index_locked_and_change_nothing() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(
            &iso,
            ScenarioName::IndexLocked
                .apply(RepoFixture::in_env(&iso))
                .files([("README.md", "edited\n")]),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let before = ui.state();
        let staged =
            call::<StagingStage>(&ui.client, json!({ "repoId": ui.id(), "paths": "all" })).await;
        assert_eq!(code_of(&staged), ErrorCode::IndexLocked);
        let committed = call::<CommitCreate>(
            &ui.client,
            json!({ "repoId": ui.id(), "message": "x", "allowEmpty": true }),
        )
        .await;
        assert_eq!(code_of(&committed), ErrorCode::IndexLocked);
        assert_eq!(ui.state(), before);
        assert_eq!(
            ui.call::<UndoEntries>(json!({ "repoId": ui.id() })).await["entries"],
            json!([])
        );
        // Reads still work while the index is locked.
        assert_eq!(
            ui.call::<StatusGet>(json!({ "repoId": ui.id() })).await["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        ui.dispose().await;
    });
}

#[test]
fn checkout_a_clean_tree_switches_a_dirty_tree_is_refused_unless_autostashed() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(
            &iso,
            ScenarioName::Basic
                .apply(RepoFixture::in_env(&iso))
                .files([("untracked note.txt", "keep me\n")]),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let id = ui.id();
        // Untracked files do not block the checkout and survive it.
        ui.call::<BranchCheckout>(json!({ "repoId": id, "target": "feature" }))
            .await;
        assert_eq!(ui.git(&["symbolic-ref", "HEAD"]), "refs/heads/feature");
        assert_eq!(ui.text("untracked note.txt").as_deref(), Some("keep me\n"));

        // A tracked change: the default policy refuses and nothing moves.
        ui.write("README.md", "local edit\n");
        let before = ui.state();
        let refused =
            call::<BranchCheckout>(&ui.client, json!({ "repoId": id, "target": "main" })).await;
        assert_eq!(code_of(&refused), ErrorCode::UnstagedChanges);
        assert_eq!(ui.state(), before);
        let types: Vec<String> = ui.call::<UndoEntries>(json!({ "repoId": id })).await["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(types, ["branch.checkout"]);

        // Autostash carries the change across; undo returns to the branch with the change.
        ui.call::<BranchCheckout>(json!({ "repoId": id, "target": "main", "policy": "autostash" }))
            .await;
        assert_eq!(ui.git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
        assert_eq!(ui.text("README.md").as_deref(), Some("local edit\n"));
        ui.call::<UndoUndo>(json!({ "repoId": id })).await;
        assert_eq!(ui.state(), before);
        ui.dispose().await;
    });
}

#[test]
fn a_declined_commit_hook_answers_hook_rejected_and_leaves_head_where_it_was() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(
            &iso,
            ScenarioName::HooksReject
                .apply(RepoFixture::in_env(&iso))
                .files([("README.md", "v2\n")]),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let head = ui.git(&["rev-parse", "HEAD"]);
        ui.call::<StagingStage>(json!({ "repoId": ui.id(), "paths": "all" }))
            .await;
        let r =
            call::<CommitCreate>(&ui.client, json!({ "repoId": ui.id(), "message": "no" })).await;
        let e = r.unwrap_err();
        assert_eq!(e.code, ErrorCode::HookRejected);
        assert!(
            serde_json::to_string(&e.details)
                .unwrap()
                .contains("rejected by hook")
        );
        assert_eq!(ui.git(&["rev-parse", "HEAD"]), head);
        ui.dispose().await;
    });
}

// --- cancellation ------------------------------------------------------------------------------------

#[test]
fn an_aborted_read_answers_cancelled_the_connection_stays_usable() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let ui = open(
            &iso,
            ScenarioName::Basic.apply(RepoFixture::in_env(&iso)),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let token = CancellationToken::new();
        let pending = send::<CommitsSearch>(
            &ui.client,
            json!({ "repoId": ui.id(), "query": { "refs": "all" } }),
            &ApiCallOptions {
                cancel: Some(token.clone()),
                ..ApiCallOptions::default()
            },
        );
        token.cancel();
        assert_eq!(code_of(&pending.await), ErrorCode::Cancelled);
        let refs = ui.call::<RefsList>(json!({ "repoId": ui.id() })).await;
        assert_eq!(refs["local"].as_array().unwrap().len(), 2);
        ui.dispose().await;
    });
}

#[test]
fn commands_queued_behind_a_running_one_are_cancelled_by_signal_and_by_commands_cancel() {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        // A slow pre-commit hook keeps the write lock busy while the other commands queue.
        let builder = RepoFixture::in_env(&iso)
            .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
            .hook("pre-commit", "sleep 2", 0)
            .files([("README.md", "v2\n"), ("other.txt", "other\n")])
            .exec(["add", "--", "README.md"]);
        let ui = open(&iso, builder, TransportKind::InProcess, &spawn).await;
        let id = ui.id();
        let commit = send::<CommitCreate>(
            &ui.client,
            json!({ "repoId": id, "message": "slow" }),
            &ApiCallOptions::default(),
        );
        // The request is on its way; the server runs it while the test waits.
        eventually(|| support::seen(&ui.events, "op.started")).await;

        let token = CancellationToken::new();
        let by_signal = send::<BranchCreate>(
            &ui.client,
            json!({ "repoId": id, "name": "never-by-signal" }),
            &ApiCallOptions {
                cancel: Some(token.clone()),
                ..ApiCallOptions::default()
            },
        );
        let by_cancel = send::<StagingStage>(
            &ui.client,
            json!({ "repoId": id, "paths": ["other.txt"] }),
            &ApiCallOptions {
                correlation_id: Some("queued-stage".to_owned()),
                ..ApiCallOptions::default()
            },
        );
        token.cancel();
        // Let the second request reach the server before it is cancelled by id.
        sleep(100).await;
        ui.call::<CommandsCancel>(json!({ "opId": "queued-stage" }))
            .await;

        assert_eq!(code_of(&by_signal.await), ErrorCode::Cancelled);
        assert_eq!(code_of(&by_cancel.await), ErrorCode::Cancelled);
        let done = ok(support::json_of(commit.await));
        assert_eq!(
            ui.git(&["rev-parse", "HEAD"]),
            done["value"].as_str().unwrap()
        );
        assert_eq!(ui.git(&["branch", "--list", "never-by-signal"]), "");
        // other.txt was never staged.
        let status = ui.call::<StatusGet>(json!({ "repoId": id })).await;
        let pairs: Vec<(String, String)> = status_triples(&status)
            .into_iter()
            .map(|(p, i, _)| (p, i))
            .collect();
        assert_eq!(pairs, [("other.txt".to_owned(), "?".to_owned())]);
        let types: Vec<String> = ui.call::<UndoEntries>(json!({ "repoId": id })).await["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(types, ["commit"]);
        ui.dispose().await;
    });
}
