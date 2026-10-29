//! Rust-only real-git checks of `RepoService::run`: every `RepoOp` reaches the core with the
//! parameters the window means (TS covered these through `AppReal.test.tsx` on a fake bridge and
//! the Electron app by hand), plus the diff notes of binary, too-large and unborn cases.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use gitaverse_git_fixtures::{IsolatedGitEnv, ScenarioName};
use gitaverse_ui_model::{
    CredentialAnswer, DiffTarget, FileStatus, HeadState, HunkSelection, PathSet, PullStrategy,
    RepoOp, RepoSnapshot, ResetMode, SetUpstream, StageState,
};
use gitaverse_ui_repo::{MAX_UNTRACKED_BYTES, RepoService};
use support::{boot, o, ok, path_of, run, scenario, write};

fn head_msg(s: &RepoSnapshot) -> &str {
    let head = head_oid(s);
    s.commits
        .iter()
        .find(|c| c.id == head)
        .map_or("", |c| c.msg.as_str())
}

fn head_oid(s: &RepoSnapshot) -> String {
    s.branches
        .iter()
        .find(|b| b.current)
        .map(|b| b.at.clone())
        .expect("a checked-out branch")
}

async fn op(s: &RepoService, repo_id: &str, op: RepoOp) -> RepoSnapshot {
    ok(s.run(repo_id, &op, &o()).await).snapshot
}

async fn hunks(s: &RepoService, repo_id: &str, target: &DiffTarget, path: &str) -> usize {
    match s.diff(repo_id, target, path, false, &o()).await {
        Ok(d) if d.note.is_none() => d.hunks.len(),
        _ => 0,
    }
}

fn numbered(changed: &[usize]) -> String {
    (1..=30)
        .map(|i| {
            if changed.contains(&i) {
                format!("line {i} changed\n")
            } else {
                format!("line {i}\n")
            }
        })
        .collect()
}

fn whole(hunk: usize) -> Vec<HunkSelection> {
    vec![HunkSelection { hunk, lines: None }]
}

#[test]
fn staging_operations_reach_the_core_by_file_and_by_hunk() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = b.service.as_ref();
        let id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        write(&repo, "notes.txt", &numbered(&[]));
        op(
            s,
            &id,
            RepoOp::Stage {
                paths: PathSet::All,
            },
        )
        .await;
        let snap = op(
            s,
            &id,
            RepoOp::Commit {
                message: "Add notes".to_owned(),
                amend: false,
                no_verify: false,
            },
        )
        .await;
        assert_eq!(head_msg(&snap), "Add notes");

        // Two separate hunks: line 2 and line 25.
        write(&repo, "notes.txt", &numbered(&[2, 25]));
        let path = "notes.txt";
        let unstaged = DiffTarget::Unstaged;
        let staged = DiffTarget::Staged;
        assert_eq!(hunks(s, &id, &unstaged, path).await, 2);

        let snap = op(
            s,
            &id,
            RepoOp::StageHunks {
                path: path.to_owned(),
                hunks: whole(0),
            },
        )
        .await;
        assert!(
            snap.wip
                .iter()
                .any(|f| f.p == path && f.st == StageState::Partial)
        );
        assert_eq!(hunks(s, &id, &staged, path).await, 1);
        assert_eq!(hunks(s, &id, &unstaged, path).await, 1);

        op(
            s,
            &id,
            RepoOp::UnstageHunks {
                path: path.to_owned(),
                hunks: whole(0),
            },
        )
        .await;
        assert_eq!(hunks(s, &id, &staged, path).await, 0);
        assert_eq!(hunks(s, &id, &unstaged, path).await, 2);

        // An empty line list selects the whole hunk.
        op(
            s,
            &id,
            RepoOp::StageHunks {
                path: path.to_owned(),
                hunks: vec![HunkSelection {
                    hunk: 1,
                    lines: Some(Vec::new()),
                }],
            },
        )
        .await;
        assert_eq!(hunks(s, &id, &staged, path).await, 1);

        let snap = op(
            s,
            &id,
            RepoOp::Unstage {
                paths: PathSet::Paths(vec![path.to_owned()]),
            },
        )
        .await;
        assert!(snap.wip.iter().all(|f| f.st == StageState::Unstaged));

        op(
            s,
            &id,
            RepoOp::DiscardHunks {
                path: path.to_owned(),
                hunks: whole(0),
            },
        )
        .await;
        assert_eq!(hunks(s, &id, &unstaged, path).await, 1);
        assert_eq!(
            std::fs::read_to_string(repo.path().join(path)).unwrap(),
            numbered(&[25])
        );

        write(&repo, "scratch.txt", "throw away\n");
        let snap = op(
            s,
            &id,
            RepoOp::Discard {
                paths: vec![path.to_owned(), "scratch.txt".to_owned()],
            },
        )
        .await;
        assert_eq!(snap.wip, []);
        assert!(!repo.path().join("scratch.txt").exists());

        // Amend keeps one commit and changes its message.
        let before = snap.commits.len();
        let snap = op(
            s,
            &id,
            RepoOp::Commit {
                message: "Add the notes".to_owned(),
                amend: true,
                no_verify: true,
            },
        )
        .await;
        assert_eq!(snap.commits.len(), before);
        assert_eq!(head_msg(&snap), "Add the notes");
        b.dispose().await;
    });
}

#[test]
fn branch_tag_stash_and_history_operations_reach_the_core() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = b.service.as_ref();
        let id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        let c = repo.oid("c").to_owned();

        let snap = op(
            s,
            &id,
            RepoOp::CreateTag {
                name: "v1".to_owned(),
                at: c.clone(),
            },
        )
        .await;
        assert!(snap.tags.iter().any(|t| t.name == "v1" && t.at == c));

        let snap = op(
            s,
            &id,
            RepoOp::CreateBranch {
                name: "topic".to_owned(),
                at: repo.oid("a").to_owned(),
                checkout: false,
            },
        )
        .await;
        assert_eq!(snap.head_name, "main");
        assert!(snap.branches.iter().any(|b| b.name == "topic"));

        let snap = op(
            s,
            &id,
            RepoOp::Checkout {
                target: repo.oid("b").to_owned(),
                policy: None,
                detach: Some(true),
            },
        )
        .await;
        assert_eq!(snap.head_state, HeadState::Detached);
        op(
            s,
            &id,
            RepoOp::Checkout {
                target: "main".to_owned(),
                policy: Some(gitaverse_ui_model::CheckoutPolicy::Autostash),
                detach: None,
            },
        )
        .await;
        let snap = op(
            s,
            &id,
            RepoOp::DeleteBranch {
                name: "topic".to_owned(),
                force: true,
            },
        )
        .await;
        assert!(snap.branches.iter().all(|b| b.name != "topic"));

        // Stash, apply (the stash stays), drop.
        write(&repo, "README.md", "stashed change\n");
        let snap = op(
            s,
            &id,
            RepoOp::StashPush {
                message: Some("wip".to_owned()),
            },
        )
        .await;
        assert_eq!(snap.wip, []);
        assert_eq!(snap.stashes.len(), 1);
        let snap = op(s, &id, RepoOp::StashApply { index: 0 }).await;
        assert_eq!(snap.wip.len(), 1);
        assert_eq!(snap.stashes.len(), 1);
        op(
            s,
            &id,
            RepoOp::Discard {
                paths: vec!["README.md".to_owned()],
            },
        )
        .await;
        let snap = op(s, &id, RepoOp::StashDrop { index: 0 }).await;
        assert_eq!(snap.stashes, []);

        // A commit on a side branch, cherry-picked onto main, then reverted.
        op(
            s,
            &id,
            RepoOp::CreateBranch {
                name: "side".to_owned(),
                at: c.clone(),
                checkout: true,
            },
        )
        .await;
        write(&repo, "side.txt", "side work\n");
        op(
            s,
            &id,
            RepoOp::Stage {
                paths: PathSet::All,
            },
        )
        .await;
        let snap = op(
            s,
            &id,
            RepoOp::Commit {
                message: "Side work".to_owned(),
                amend: false,
                no_verify: false,
            },
        )
        .await;
        assert_eq!(snap.head_name, "side");
        let side = head_oid(&snap);
        op(
            s,
            &id,
            RepoOp::Checkout {
                target: "main".to_owned(),
                policy: None,
                detach: None,
            },
        )
        .await;
        let snap = op(s, &id, RepoOp::CherryPick { oid: side.clone() }).await;
        assert_eq!(snap.head_name, "main");
        let picked = head_oid(&snap);
        assert_ne!(picked, c);
        assert!(repo.path().join("side.txt").exists());
        let snap = op(
            s,
            &id,
            RepoOp::Revert {
                oid: picked.clone(),
            },
        )
        .await;
        assert_ne!(head_oid(&snap), picked);
        assert!(!repo.path().join("side.txt").exists());

        // Reset: soft keeps the changes staged, mixed unstaged, hard drops them.
        let snap = op(
            s,
            &id,
            RepoOp::Reset {
                oid: picked.clone(),
                mode: ResetMode::Soft,
            },
        )
        .await;
        assert_eq!(head_oid(&snap), picked);
        assert!(snap.wip.iter().any(|f| f.st == StageState::Staged));
        let snap = op(
            s,
            &id,
            RepoOp::Reset {
                oid: picked.clone(),
                mode: ResetMode::Mixed,
            },
        )
        .await;
        assert!(snap.wip.iter().all(|f| f.st == StageState::Unstaged));
        let snap = op(
            s,
            &id,
            RepoOp::Reset {
                oid: c.clone(),
                mode: ResetMode::Hard,
            },
        )
        .await;
        assert_eq!(head_oid(&snap), c);
        assert_eq!(snap.wip, []);

        // main (at c) rebased onto side moves up to side's commit.
        let snap = op(
            s,
            &id,
            RepoOp::Rebase {
                onto: "side".to_owned(),
            },
        )
        .await;
        assert_eq!(head_oid(&snap), side);

        // Nothing is in progress: the sequencer refuses Continue and Skip.
        assert!(s.run(&id, &RepoOp::Continue, &o()).await.is_err());
        assert!(s.run(&id, &RepoOp::Skip, &o()).await.is_err());

        // An answer to a prompt nobody asked is dropped (logged at debug level).
        s.respond_credential("no-such-request", &CredentialAnswer::Decline, &o())
            .await;
        s.respond_credential(
            "no-such-request",
            &CredentialAnswer::HostKey { accept: false },
            &o(),
        )
        .await;

        // Closing ends the session: the next call fails, a second close is harmless.
        s.close(&id, &o()).await;
        assert!(s.snapshot(&id, None, &o()).await.is_err());
        s.close(&id, &o()).await;
        b.dispose().await;
    });
}

#[test]
fn remote_operations_reach_the_core() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::TrackedBranch);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = b.service.as_ref();
        let id = ok(s.open(&path_of(&repo), &o()).await).repo_id;
        let c = repo.oid("c").to_owned();

        let snap = op(s, &id, RepoOp::Fetch).await;
        assert!(snap.remotes.iter().any(|r| r.remote == "origin"));
        for mode in [
            PullStrategy::Auto,
            PullStrategy::FfOnly,
            PullStrategy::Rebase,
        ] {
            let snap = op(s, &id, RepoOp::Pull { mode }).await;
            assert_eq!(head_oid(&snap), c);
        }

        // main is one commit ahead of origin/main: push it.
        let snap = op(
            s,
            &id,
            RepoOp::Push {
                force: false,
                set_upstream: None,
            },
        )
        .await;
        let origin = snap.remotes.iter().find(|r| r.remote == "origin").unwrap();
        assert!(
            origin
                .branches
                .iter()
                .any(|b| b.name == "origin/main" && b.at == c),
            "{:?}",
            origin.branches
        );

        // A new branch pushed to a new upstream.
        op(
            s,
            &id,
            RepoOp::CreateBranch {
                name: "topic".to_owned(),
                at: c.clone(),
                checkout: true,
            },
        )
        .await;
        let snap = op(
            s,
            &id,
            RepoOp::Push {
                force: false,
                set_upstream: Some(SetUpstream {
                    remote: "origin".to_owned(),
                    branch: "topic".to_owned(),
                }),
            },
        )
        .await;
        let topic = snap.branches.iter().find(|b| b.name == "topic").unwrap();
        assert_eq!(topic.upstream.as_deref(), Some("origin/topic"));

        // Rewritten history goes up with force-with-lease.
        op(
            s,
            &id,
            RepoOp::Reset {
                oid: repo.oid("b").to_owned(),
                mode: ResetMode::Hard,
            },
        )
        .await;
        let snap = op(
            s,
            &id,
            RepoOp::Push {
                force: true,
                set_upstream: None,
            },
        )
        .await;
        let origin = snap.remotes.iter().find(|r| r.remote == "origin").unwrap();
        assert!(
            origin
                .branches
                .iter()
                .any(|b| b.name == "origin/topic" && b.at == repo.oid("b")),
            "{:?}",
            origin.branches
        );
        b.dispose().await;
    });
}

#[test]
fn binary_large_renamed_and_unborn_cases() {
    let iso = IsolatedGitEnv::new();
    let binary = scenario(&iso, ScenarioName::Binary);
    let renames = scenario(&iso, ScenarioName::Renames);
    let empty = scenario(&iso, ScenarioName::Empty);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let s = b.service.as_ref();

        let id = ok(s.open(&path_of(&binary), &o()).await).repo_id;
        let commit = DiffTarget::Commit {
            oid: binary.oid("b").to_owned(),
        };
        let d = ok(s.diff(&id, &commit, "image.png", false, &o()).await);
        assert!(d.binary);
        assert_eq!(d.note.as_deref(), Some("Binary file"));
        // Untracked files: binary content, too large to show, and a directory.
        write(&binary, "blob.bin", "\0\0\0binary\0");
        let d = ok(s
            .diff(&id, &DiffTarget::Unstaged, "blob.bin", false, &o())
            .await);
        assert_eq!((d.binary, d.note.as_deref()), (true, Some("Binary file")));
        let big = "x".repeat(usize::try_from(MAX_UNTRACKED_BYTES).unwrap() + 10);
        write(&binary, "big.txt", &big);
        let d = ok(s
            .diff(&id, &DiffTarget::Unstaged, "big.txt", false, &o())
            .await);
        assert_eq!(d.note.as_deref(), Some("File too large to show"));
        std::fs::create_dir(binary.path().join("folder")).unwrap();
        let d = ok(s
            .diff(&id, &DiffTarget::Unstaged, "folder", false, &o())
            .await);
        assert!(d.note.is_some());
        assert!(d.hunks.is_empty());

        let id = ok(s.open(&path_of(&renames), &o()).await).repo_id;
        let details = ok(s.details(&id, renames.oid("b"), &o()).await);
        assert!(
            details
                .files
                .iter()
                .any(|f| f.s == FileStatus::Renamed && f.p == "new-name.txt"),
            "{:?}",
            details.files
        );

        let snap = ok(s.open(&path_of(&empty), &o()).await);
        assert_eq!(snap.head_state, HeadState::Unborn);
        assert_eq!(snap.commits, []);
        assert!(snap.complete);
        b.dispose().await;
    });
}
