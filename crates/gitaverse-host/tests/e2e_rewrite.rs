//! Port of `__e2e__/rewrite-flows.e2e.test.ts` (Round 2, 0.4): merge, rebase, cherry-pick and
//! conflict resolution through `create_core` as the UI drives them, over both transports, on
//! real repositories.
//!
//! The conflict editor flow is the UI's: read the conflicted working file (`files.read`), parse
//! it with the conflict model (`gitaverse-patch`), resolve chunks on the client, send the
//! assembled text (`conflicts.resolve`) and continue. Every operation is undone through
//! `undo.undo`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "real-git end-to-end tests: assertions, fixture repositories on disk"
)]

mod support;

use std::collections::BTreeMap;

use gitaverse_api::Spawner;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, Repo, RepoFixture, RepoFixtureBuilder,
};
use gitaverse_host::methods::{
    CherryPickRun, ConflictsParse, ConflictsResolve, FilesRead, MergeRun, OperationAbort,
    OperationContinue, OperationState, RebasePlan, RebaseRun, RebaseTodo, UndoRedo, UndoUndo,
};
use gitaverse_patch::{
    BothOrder, ParseConflictsOptions, Resolve, assemble_result, parse_conflicts,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use serde_json::{Value, json};
use support::features::{
    BootOptions, FeatureCore, TRANSPORT_KINDS, TransportKind, boot_feature_core,
};
use support::{call, eventually, lock, ok, run};

struct Setup {
    f: FeatureCore,
    repo: Repo,
    repo_id: String,
}

impl Setup {
    fn git(&self, args: &[&str]) -> String {
        self.repo.git(args).unwrap().stdout_text().trim().to_owned()
    }

    /// Branch tips and HEAD (what undo must restore), without the core's own refs.
    fn tips(&self) -> BTreeMap<String, String> {
        let s = self.repo.state().unwrap();
        let mut out = BTreeMap::new();
        out.insert("HEAD".to_owned(), self.git(&["rev-parse", "HEAD"]));
        for (k, v) in s.refs {
            if k.starts_with("refs/heads/") {
                out.insert(k, v);
            }
        }
        out
    }

    fn id(&self) -> Value {
        json!(self.repo_id)
    }

    fn subjects(&self, range: &str) -> Vec<String> {
        self.git(&["log", "--reverse", "--format=%s", range])
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.repo.path().join(rel)).unwrap()
    }
}

async fn setup(
    iso: &IsolatedGitEnv,
    kind: TransportKind,
    spawn: &Spawner,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Setup {
    let repo = build(RepoFixture::in_env(iso)).build().unwrap();
    let f = boot_feature_core(
        iso,
        kind,
        spawn,
        BootOptions {
            events: vec!["operation.changed"],
            ..BootOptions::default()
        },
        |_| {},
    )
    .await;
    let repo_id = f.open(repo.path()).await;
    Setup { f, repo, repo_id }
}

/// main: base, m1; topic (from base): t1..t4 on separate files.
fn topic(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "base",
        CommitOptions::with_files([("README.md", "readme\n")]),
    )
    .branch("topic", BranchOptions::checkout())
    .commit("t1", CommitOptions::with_files([("t1.txt", "one\n")]))
    .commit("t2", CommitOptions::with_files([("t2.txt", "two\n")]))
    .commit("t3", CommitOptions::with_files([("t3.txt", "three\n")]))
    .commit("t4", CommitOptions::with_files([("t4.txt", "four\n")]))
    .checkout("main", CheckoutOptions::default())
    .commit("m1", CommitOptions::with_files([("m1.txt", "main\n")]))
}

/// topic and main change the same lines of shared.txt (two conflict chunks).
fn clashing(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "base",
        CommitOptions::with_files([
            ("shared.txt", "a\nk1\nk2\nk3\nk4\nk5\nb\n"),
            ("clean.txt", "c\n"),
        ]),
    )
    .branch("topic", BranchOptions::checkout())
    .commit(
        "t1",
        CommitOptions::with_files([("shared.txt", "A-topic\nk1\nk2\nk3\nk4\nk5\nB-topic\n")]),
    )
    .checkout("main", CheckoutOptions::default())
    .commit(
        "m1",
        CommitOptions::with_files([("shared.txt", "A-main\nk1\nk2\nk3\nk4\nk5\nB-main\n")]),
    )
}

fn is_oid_line(line: &str, parents: usize) -> bool {
    let parts: Vec<&str> = line.split(' ').collect();
    parts.len() == parents + 1
        && parts
            .iter()
            .all(|p| p.len() == 40 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn clean_merge(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, topic).await;
        let before = s.tips();
        let run = ok(call::<MergeRun>(
            &s.f.client,
            json!({ "repoId": s.id(), "source": "topic", "ff": "no" }),
        )
        .await);
        assert_ne!(run["value"]["status"], "stopped");
        assert!(is_oid_line(
            &s.git(&["rev-list", "--parents", "-n1", "HEAD"]),
            2
        ));
        let merged = s.tips();
        ok(call::<UndoUndo>(&s.f.client, json!({ "repoId": s.id() })).await);
        assert_eq!(s.tips(), before);
        ok(call::<UndoRedo>(&s.f.client, json!({ "repoId": s.id() })).await);
        assert_eq!(s.tips(), merged);
        s.f.dispose().await;
    });
}

fn conflicting_merge(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, clashing).await;
        let before = s.tips();
        let client = &s.f.client;
        let id = s.id();

        let run = ok(call::<MergeRun>(client, json!({ "repoId": id, "source": "topic" })).await);
        assert_eq!(run["value"]["status"], "stopped");
        assert_eq!(run["value"]["reason"], "conflicts");
        assert_eq!(run["value"]["operation"], "merge");
        let banner = ok(call::<OperationState>(client, json!({ "repoId": id })).await);
        assert_eq!(banner["kind"], "merge");
        let paths: Vec<&str> = banner["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, ["shared.txt"]);
        // The banner also arrives as an event (the UI's in-progress bar).
        eventually(|| {
            lock(&s.f.events)
                .iter()
                .any(|e| e.payload["banner"]["kind"] == "merge")
        })
        .await;

        // The server's parsed view and the client's own parse of the working file agree.
        let parsed =
            ok(call::<ConflictsParse>(client, json!({ "repoId": id, "path": "shared.txt" })).await);
        let conflicts = parsed["segments"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["kind"] == "conflict")
            .count();
        assert_eq!(conflicts, 2);
        let file =
            ok(call::<FilesRead>(client, json!({ "repoId": id, "path": "shared.txt" })).await);
        let model = parse_conflicts(
            file["content"].as_str().unwrap(),
            None,
            ParseConflictsOptions::default(),
        )
        .unwrap();
        assert_eq!(model.chunk_count(), 2);

        // Resolve on the client: first chunk both sides (ours first), second chunk theirs.
        let both = Resolve::take_both(&model, BothOrder::OursFirst, 0).unwrap();
        let theirs = Resolve::take_theirs(&both, 1).unwrap();
        let text = assemble_result(&theirs).unwrap();
        assert_eq!(text, "A-main\nA-topic\nk1\nk2\nk3\nk4\nk5\nB-topic\n");

        // Continue is refused while a path is still conflicted.
        let early =
            call::<OperationContinue>(client, json!({ "repoId": id, "expect": "merge" })).await;
        assert!(early.is_err());
        let resolved = ok(call::<ConflictsResolve>(
            client,
            json!({
                "repoId": id,
                "path": "shared.txt",
                "resolution": { "kind": "text", "text": text },
            }),
        )
        .await);
        assert_eq!(
            resolved["value"],
            json!({ "paths": ["shared.txt"], "remaining": 0 })
        );
        let done =
            ok(call::<OperationContinue>(client, json!({ "repoId": id, "expect": "merge" })).await);
        assert_eq!(done["value"]["status"], "completed");
        assert_eq!(s.read("shared.txt"), text);
        let line = s.git(&["rev-list", "--parents", "-n1", "HEAD"]);
        assert!(is_oid_line(&line, 2), "{line}");
        assert_eq!(
            ok(call::<OperationState>(client, json!({ "repoId": id })).await)["kind"],
            "none"
        );

        ok(call::<UndoUndo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.tips(), before);
        assert_eq!(s.git(&["status", "--porcelain"]), "");
        s.f.dispose().await;
    });
}

fn interactive_rebase(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, |b| {
            topic(b).checkout("topic", CheckoutOptions::default())
        })
        .await;
        let before = s.tips();
        let client = &s.f.client;
        let id = s.id();
        let [t1, t2, t3, t4] = ["t1", "t2", "t3", "t4"].map(|l| s.repo.oid(l).to_owned());

        let plan = ok(call::<RebasePlan>(
            client,
            json!({ "repoId": id, "range": { "upstream": "main" } }),
        )
        .await);
        let listed: Vec<String> = plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                e["oid"]
                    .as_str()
                    .or_else(|| e["action"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(listed, [t1.clone(), t2.clone(), t3.clone(), t4.clone()]);
        let entries = json!([
            { "action": "reword", "oid": t3, "message": "three, reworded" },
            { "action": "pick", "oid": t1 },
            { "action": "squash", "oid": t2, "message": "one and two" },
            { "action": "drop", "oid": t4 },
        ]);
        let todo = ok(call::<RebaseTodo>(client, json!({ "entries": entries })).await);
        assert_eq!(todo["plain"], false);

        let run = ok(call::<RebaseRun>(
            client,
            json!({ "repoId": id, "plan": entries, "range": { "upstream": "main" } }),
        )
        .await);
        assert_eq!(run["value"]["status"], "completed");
        assert_eq!(
            s.subjects("main..topic"),
            ["three, reworded", "one and two"]
        );
        let tree = s.git(&["ls-tree", "--name-only", "topic"]);
        let files: Vec<&str> = tree.split('\n').collect();
        for f in ["m1.txt", "t1.txt", "t2.txt", "t3.txt"] {
            assert!(files.contains(&f), "{f}");
        }
        assert!(!tree.contains("t4.txt"));

        ok(call::<UndoUndo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.tips(), before);
        s.f.dispose().await;
    });
}

fn stopped_rebase_aborted(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, |b| {
            clashing(b)
                .checkout("topic", CheckoutOptions::default())
                .commit("t2", CommitOptions::with_files([("other.txt", "other\n")]))
        })
        .await;
        let before = s.tips();
        let client = &s.f.client;
        let id = s.id();
        let plan = ok(call::<RebasePlan>(
            client,
            json!({ "repoId": id, "range": { "upstream": "main" } }),
        )
        .await);
        let t2 = s.repo.oid("t2").to_owned();
        let entries: Vec<Value> = plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                if e["oid"] == json!(t2) {
                    let mut e = e.clone();
                    e["action"] = json!("reword");
                    e["message"] = json!("never applied");
                    e
                } else {
                    e.clone()
                }
            })
            .collect();
        let run = ok(call::<RebaseRun>(
            client,
            json!({ "repoId": id, "plan": entries, "range": { "upstream": "main" } }),
        )
        .await);
        assert_eq!(run["value"]["status"], "stopped");
        assert_eq!(run["value"]["reason"], "conflicts");
        assert_eq!(
            ok(call::<OperationState>(client, json!({ "repoId": id })).await)["kind"],
            "rebase"
        );

        ok(call::<OperationAbort>(client, json!({ "repoId": id, "expect": "rebase" })).await);
        assert_eq!(
            ok(call::<OperationState>(client, json!({ "repoId": id })).await)["kind"],
            "none"
        );
        assert_eq!(s.tips(), before);
        assert_eq!(s.git(&["status", "--porcelain"]), "");
        s.f.dispose().await;
    });
}

fn plain_rebase_and_cherry_pick(kind: TransportKind) {
    run(|spawn| async move {
        let iso = IsolatedGitEnv::new();
        let s = setup(&iso, kind, &spawn, |b| {
            topic(b).checkout("topic", CheckoutOptions::default())
        })
        .await;
        let client = &s.f.client;
        let id = s.id();
        let before = s.tips();
        ok(call::<RebaseRun>(
            client,
            json!({ "repoId": id, "range": { "upstream": "main" } }),
        )
        .await);
        assert_eq!(
            s.git(&["merge-base", "main", "topic"]),
            s.git(&["rev-parse", "main"])
        );
        ok(call::<UndoUndo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.tips(), before);

        s.git(&["checkout", "-q", "main"]);
        let on_main = s.tips();
        let picked = ok(call::<CherryPickRun>(
            client,
            json!({ "repoId": id, "oids": [s.repo.oid("t2")] }),
        )
        .await);
        assert_eq!(picked["value"]["status"], "completed");
        assert_eq!(s.git(&["log", "-1", "--format=%s"]), "t2");
        assert_eq!(s.read("t2.txt"), "two\n");
        ok(call::<UndoUndo>(client, json!({ "repoId": id })).await);
        assert_eq!(s.tips(), on_main);
        s.f.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn rewrite_flows_a_clean_merge_creates_a_merge_commit_undo_and_redo_through_the_api() {
    for kind in TRANSPORT_KINDS {
        clean_merge(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn rewrite_flows_a_conflicting_merge_conflict_model_read_resolve_continue_undo() {
    for kind in TRANSPORT_KINDS {
        conflicting_merge(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn rewrite_flows_interactive_rebase_plan_reorder_squash_reword_and_drop_undo_restores_the_branch() {
    for kind in TRANSPORT_KINDS {
        interactive_rebase(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn rewrite_flows_an_interactive_rebase_that_stops_on_a_conflict_is_aborted_back_to_where_it_started()
 {
    for kind in TRANSPORT_KINDS {
        stopped_rebase_aborted(kind);
    }
}

#[test]
#[ignore = "real-git"]
fn rewrite_flows_a_plain_rebase_and_a_cherry_pick_each_undone() {
    for kind in TRANSPORT_KINDS {
        plain_rebase_and_cherry_pick(kind);
    }
}
