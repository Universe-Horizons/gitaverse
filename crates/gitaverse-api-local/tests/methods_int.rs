//! Port of `src/methods.int.test.ts`: every method family of the local group on real temporary
//! repositories: the call changes the repository as git sees it, `undo.undo` restores the
//! previous state and `undo.redo` the new one.
//!
//! TS makes temporary directories with `mkdtemp(tmpdir())`; here they are directories under
//! the rig's isolated environment root (removed with it).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

mod support;

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_api::{ApiCallOptions, ErrorDto, Payload, Spawner, decode_payload};
use gitaverse_api_local::{
    CommandResultDto, CommandsListResult, CommitPreviewTrailersResult, CommitTemplateResult,
    HooksViewDto, InitCreateResult, InitTemplatesResult, StashListResult, SubmoduleListResult,
    UndoEntriesResult, WorktreeChangesResult, WorktreeListResult, WorktreeLossDto,
};
use gitaverse_application::CommitTemplateSource;
use gitaverse_git_fixtures::{BranchOptions, CommitOptions, RepoFixture, RepoFixtureBuilder};
use gitaverse_kernel::ErrorCode;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use support::rig::{LocalRig, TransportKind, boot_local};
use support::{must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn base(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("README.md", "hello\n"),
            ("a.txt", "a\n"),
            ("src/x.ts", "x\n"),
            ("b.txt", "b\n"),
        ]),
    )
    .commit("b", CommitOptions::with_files([("a.txt", "a2\n")]))
}

async fn boot(spawn: &Spawner) -> LocalRig {
    boot_local(spawn, TransportKind::InProcess, base).await
}

async fn boot_with(
    spawn: &Spawner,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> LocalRig {
    boot_local(spawn, TransportKind::InProcess, |b| build(base(b))).await
}

fn with_repo(rig: &LocalRig, params: Value) -> Value {
    let mut p = params.as_object().cloned().unwrap_or_default();
    p.insert("repoId".to_owned(), Value::String(rig.repo_id.clone()));
    Value::Object(p)
}

/// Calls `method` with `params` (plain JSON, as a TS client sends it) and decodes the result.
async fn call<T: DeserializeOwned + Clone + Send + Sync + 'static>(
    rig: &LocalRig,
    method: &str,
    params: Value,
) -> Result<T, ErrorDto> {
    rig.client
        .call_payload(method, Payload::Json(params), &o())
        .await
        .map(|p| decode_payload::<T>(p).expect("a result of the method's type"))
}

/// A repository method (`repoId` added).
async fn repo_call<T: DeserializeOwned + Clone + Send + Sync + 'static>(
    rig: &LocalRig,
    method: &str,
    params: Value,
) -> Result<T, ErrorDto> {
    call(rig, method, with_repo(rig, params)).await
}

async fn cmd(rig: &LocalRig, method: &str, params: Value) -> Result<CommandResultDto, ErrorDto> {
    repo_call(rig, method, params).await
}

fn git(rig: &LocalRig, args: &[&str]) -> String {
    rig.stack.git(args).trim().to_owned()
}

fn read(rig: &LocalRig, rel: &str) -> String {
    rig.stack.read(rel)
}

fn write(rig: &LocalRig, rel: &str, text: &str) {
    rig.stack.write(rel, text);
}

static TEMP: AtomicUsize = AtomicUsize::new(0);

/// A fresh directory under the rig's environment root (outside the repository).
fn temp_dir(rig: &LocalRig) -> PathBuf {
    let dir = rig.env.root().join(format!(
        "gitaverse-api-local-{}",
        TEMP.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// How [`round_trip`] checks a command.
struct Trip {
    /// The command changes the observable state.
    changes: bool,
    /// Stop after the undo.
    leave_undone: bool,
}

const CHANGES: Trip = Trip {
    changes: true,
    leave_undone: false,
};

const SAME_STATE: Trip = Trip {
    changes: false,
    leave_undone: false,
};

async fn nothing() {}

/// Runs `call`, checks the state changed, undoes (state equals the one before) and redoes
/// (state equals the one after); `check` runs after the call and after the redo.
async fn round_trip<C, CF>(
    rig: &LocalRig,
    call: impl Future<Output = Result<CommandResultDto, ErrorDto>>,
    trip: Trip,
    check: C,
) -> CommandResultDto
where
    C: Fn() -> CF,
    CF: Future<Output = ()>,
{
    let before = rig.stack.state();
    let result = must(call.await);
    let after = rig.stack.state();
    if trip.changes {
        assert_ne!(after, before, "the command changed nothing");
    }
    assert!(result.journal_entry_id.is_some(), "not journaled");
    check().await;
    must(cmd(rig, "undo.undo", json!({})).await);
    assert_eq!(
        rig.stack.state(),
        before,
        "undo did not restore the state before"
    );
    if trip.leave_undone {
        return result;
    }
    must(cmd(rig, "undo.redo", json!({})).await);
    assert_eq!(
        rig.stack.state(),
        after,
        "redo did not restore the state after"
    );
    check().await;
    result
}

// branch.*

#[test]
fn creates_renames_checks_out_and_deletes_branches_each_undoable() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let created = round_trip(
            &rig,
            cmd(
                &rig,
                "branch.create",
                json!({ "name": "feature/x", "startPoint": "HEAD~1" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        assert_eq!(
            created.value.get("ref").and_then(|v| v.as_str()),
            Some("refs/heads/feature/x")
        );
        assert_eq!(
            git(&rig, &["rev-parse", "feature/x"]),
            git(&rig, &["rev-parse", "HEAD~1"])
        );
        round_trip(
            &rig,
            cmd(
                &rig,
                "branch.rename",
                json!({ "from": "feature/x", "to": "feature/y" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        round_trip(
            &rig,
            cmd(
                &rig,
                "branch.checkout",
                json!({ "target": "feature/y", "policy": "refuse" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        assert_eq!(git(&rig, &["branch", "--show-current"]), "feature/y");
        round_trip(
            &rig,
            cmd(&rig, "branch.checkout", json!({ "target": "main" })),
            CHANGES,
            nothing,
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "branch.delete", json!({ "names": ["feature/y"] })),
            CHANGES,
            nothing,
        )
        .await;
        rig.dispose().await;
    });
}

#[test]
fn set_upstream_sets_and_unsets_the_tracking_branch() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.stack
            .git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        rig.stack.git(&[
            "config",
            "remote.origin.url",
            "https://example.invalid/r.git",
        ]);
        rig.stack.git(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        let check = || async {
            assert_eq!(
                git(&rig, &["config", "--get", "branch.main.remote"]),
                "origin"
            );
        };
        round_trip(
            &rig,
            cmd(
                &rig,
                "branch.setUpstream",
                json!({ "branch": "main", "upstream": "origin/main" }),
            ),
            SAME_STATE,
            check,
        )
        .await;
        rig.dispose().await;
    });
}

#[test]
fn refuses_a_checkout_over_local_changes_with_the_refuse_policy_typed_error() {
    run(|spawn| async move {
        let rig = boot_with(&spawn, |b| b.branch("other", BranchOptions::at("a"))).await;
        write(&rig, "a.txt", "dirty\n");
        let e = cmd(
            &rig,
            "branch.checkout",
            json!({ "target": "other", "policy": "refuse" }),
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::UnstagedChanges);
        rig.dispose().await;
    });
}

#[test]
fn invalid_names_are_rejected_by_the_handler_as_invalid_argument() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = cmd(&rig, "branch.create", json!({ "name": "bad name..x" }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

// tag.*

#[test]
fn creates_lightweight_and_annotated_moves_renames_and_deletes_tags() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for (method, params) in [
            ("tag.create", json!({ "name": "v1", "target": "HEAD~1" })),
            (
                "tag.create",
                json!({ "name": "v2", "message": "Release 2\n\nNotes." }),
            ),
            ("tag.move", json!({ "name": "v1", "target": "HEAD" })),
            ("tag.rename", json!({ "from": "v1", "to": "v1.0" })),
            ("tag.delete", json!({ "names": ["v1.0", "v2"] })),
        ] {
            round_trip(&rig, cmd(&rig, method, params), CHANGES, nothing).await;
        }
        rig.dispose().await;
    });
}

// stash.*

async fn stash_messages(rig: &LocalRig) -> Vec<String> {
    must(repo_call::<StashListResult>(rig, "stash.list", json!({})).await)
        .stashes
        .into_iter()
        .map(|s| s.message)
        .collect()
}

#[test]
fn pushes_lists_applies_pops_renames_and_drops() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        write(&rig, "a.txt", "wip\n");
        let pushed = round_trip(
            &rig,
            cmd(&rig, "stash.push", json!({ "message": "wip" })),
            CHANGES,
            nothing,
        )
        .await;
        let oid = pushed
            .value
            .get("oid")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_owned();
        assert!(oid.len() == 40 && oid.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(read(&rig, "a.txt"), "a2\n");

        write(&rig, "b.txt", "second change\n");
        must(cmd(&rig, "stash.push", json!({ "message": "second" })).await);
        let listed =
            must(repo_call::<StashListResult>(&rig, "stash.list", json!({})).await).stashes;
        let messages: Vec<&str> = listed.iter().map(|s| s.message.as_str()).collect();
        assert_eq!(messages, ["On main: second", "On main: wip"]);
        let indices: Vec<u32> = listed.iter().map(|s| s.index).collect();
        assert_eq!(indices, [0, 1]);

        round_trip(
            &rig,
            cmd(&rig, "stash.apply", json!({ "index": 1 })),
            CHANGES,
            nothing,
        )
        .await;
        // A rename keeps the stash commit (only the reflog message changes, which the
        // observable state does not include), so check the message instead.
        let check = || async {
            assert_eq!(stash_messages(&rig).await, ["renamed", "On main: wip"]);
        };
        round_trip(
            &rig,
            cmd(
                &rig,
                "stash.rename",
                json!({ "index": 0, "message": "renamed" }),
            ),
            SAME_STATE,
            check,
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "stash.pop", json!({ "index": 0 })),
            CHANGES,
            nothing,
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "stash.drop", json!({ "indices": [0] })),
            CHANGES,
            nothing,
        )
        .await;
        rig.dispose().await;
    });
}

#[test]
fn apply_paths_restores_single_files_from_an_entry() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        write(&rig, "a.txt", "stashed a\n");
        write(&rig, "b.txt", "stashed b\n");
        must(cmd(&rig, "stash.push", json!({})).await);
        round_trip(
            &rig,
            cmd(
                &rig,
                "stash.applyPaths",
                json!({ "index": 0, "paths": ["b.txt"] }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        assert_eq!(read(&rig, "b.txt"), "stashed b\n");
        assert_eq!(read(&rig, "a.txt"), "a2\n");
        rig.dispose().await;
    });
}

#[test]
fn a_missing_entry_is_not_found() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = cmd(&rig, "stash.apply", json!({ "index": 3 }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        rig.dispose().await;
    });
}

// history.*

#[test]
fn resets_in_every_mode_and_reverts_a_commit() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for mode in ["soft", "mixed", "hard"] {
            round_trip(
                &rig,
                cmd(
                    &rig,
                    "history.reset",
                    json!({ "target": "HEAD~1", "mode": mode }),
                ),
                Trip {
                    changes: true,
                    leave_undone: true,
                },
                nothing,
            )
            .await;
        }
        let b = rig.stack.repo.oid("b").to_owned();
        round_trip(
            &rig,
            cmd(&rig, "history.revert", json!({ "oids": [b] })),
            CHANGES,
            nothing,
        )
        .await;
        assert!(git(&rig, &["log", "-1", "--format=%s"]).contains("Revert"));
        rig.dispose().await;
    });
}

#[test]
fn revert_with_a_bad_object_id_is_rejected_at_the_boundary_with_the_field_path() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = cmd(&rig, "history.revert", json!({ "oids": ["nope"] }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert!(
            serde_json::to_string(&e.details)
                .unwrap()
                .contains("oids[0]")
        );
        rig.dispose().await;
    });
}

// staging.*

fn forty_lines() -> Vec<String> {
    (0..40).map(|i| format!("line {i}")).collect()
}

#[test]
fn stage_hunks_unstage_clean_and_restore() {
    run(|spawn| async move {
        let rig = boot_with(&spawn, |b| {
            b.commit(
                "lines",
                CommitOptions::with_files([(
                    "long.txt",
                    format!("{}\n", forty_lines().join("\n")),
                )]),
            )
        })
        .await;
        let mut lines = forty_lines();
        lines[2] = "CHANGED 2".to_owned();
        lines[35] = "CHANGED 35".to_owned();
        write(&rig, "long.txt", &format!("{}\n", lines.join("\n")));

        let selection = json!({ "path": "long.txt", "hunks": [{ "index": 0 }] });
        round_trip(
            &rig,
            cmd(
                &rig,
                "staging.stageHunks",
                json!({ "selection": selection, "context": 3 }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        assert_eq!(
            git(&rig, &["diff", "--cached", "--numstat"]),
            "1\t1\tlong.txt"
        );
        must(
            cmd(
                &rig,
                "staging.stageHunks",
                json!({ "selection": selection }),
            )
            .await,
        );
        round_trip(
            &rig,
            cmd(
                &rig,
                "staging.unstageHunks",
                json!({ "selection": selection }),
            ),
            CHANGES,
            nothing,
        )
        .await;

        write(&rig, "junk.tmp", "junk\n");
        let check = || async {
            assert!(!rig.stack.exists("junk.tmp"));
        };
        round_trip(
            &rig,
            cmd(&rig, "staging.clean", json!({})),
            SAME_STATE,
            check,
        )
        .await;
        assert!(!rig.stack.exists("junk.tmp"));

        let a = rig.stack.repo.oid("a").to_owned();
        round_trip(
            &rig,
            cmd(
                &rig,
                "staging.restore",
                json!({ "oid": a, "paths": ["a.txt"] }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        rig.dispose().await;
    });
}

#[test]
fn apply_patch_and_revert_hunk() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let patch = [
            "diff --git a/README.md b/README.md",
            "--- a/README.md",
            "+++ b/README.md",
            "@@ -1 +1,2 @@",
            " hello",
            "+patched",
            "",
        ]
        .join("\n");
        round_trip(
            &rig,
            cmd(
                &rig,
                "staging.applyPatch",
                json!({ "patch": patch, "index": true }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        let b = rig.stack.repo.oid("b").to_owned();
        round_trip(
            &rig,
            cmd(
                &rig,
                "staging.revertHunk",
                json!({ "oid": b, "selection": { "path": "a.txt", "hunks": [{ "index": 0 }] } }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        rig.dispose().await;
    });
}

#[test]
fn accepts_absolute_paths_inside_the_worktree_and_refuses_paths_outside() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        write(&rig, "README.md", "edited\n");
        let abs = rig.stack.abs_str("README.md");
        must(cmd(&rig, "staging.stage", json!({ "paths": [abs] })).await);
        assert_eq!(git(&rig, &["diff", "--cached", "--name-only"]), "README.md");
        let e = cmd(&rig, "staging.stage", json!({ "paths": ["/etc/passwd"] }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

// commit.*

#[test]
fn amend_message_rewords_preview_trailers_and_template_answer() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        round_trip(
            &rig,
            cmd(
                &rig,
                "commit.amendMessage",
                json!({ "message": "Reworded" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        let t = must(repo_call::<CommitTemplateResult>(&rig, "commit.template", json!({})).await);
        assert_eq!(
            t,
            CommitTemplateResult {
                text: String::new(),
                source: CommitTemplateSource::None,
            }
        );
        let preview = must(
            call::<CommitPreviewTrailersResult>(
                &rig,
                "commit.previewTrailers",
                json!({ "message": "Subject", "coAuthors": [{ "name": "Ada", "email": "ada@example.com" }] }),
            )
            .await,
        );
        assert!(
            preview
                .message
                .contains("Co-authored-by: Ada <ada@example.com>")
        );
        rig.dispose().await;
    });
}

#[test]
fn reports_nothing_to_commit() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = cmd(&rig, "commit.create", json!({ "message": "nothing" }))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NothingToCommit);
        rig.dispose().await;
    });
}

#[test]
fn reads_the_commit_template_without_comment_lines() {
    run(|spawn| async move {
        let rig = boot_with(&spawn, |b| b.config("commit.template", ".gitmessage")).await;
        write(&rig, ".gitmessage", "Subject here\n# a comment\nbody\n");
        let t = must(repo_call::<CommitTemplateResult>(&rig, "commit.template", json!({})).await);
        assert_eq!(t.source, CommitTemplateSource::Repo);
        assert_eq!(t.text, "Subject here\nbody");
        rig.dispose().await;
    });
}

// worktree.*

#[test]
fn adds_lists_locks_unlocks_and_removes_a_worktree() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let path = temp_dir(&rig)
            .join("wt with space")
            .to_string_lossy()
            .into_owned();
        round_trip(
            &rig,
            cmd(
                &rig,
                "worktree.add",
                json!({ "path": path, "newBranch": "wt-branch" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        let listed =
            must(repo_call::<WorktreeListResult>(&rig, "worktree.list", json!({})).await).worktrees;
        assert!(listed.iter().any(|w| {
            w.branch.as_deref() == Some("refs/heads/wt-branch") || w.path.ends_with("wt with space")
        }));
        let locked_state = || async {
            must(repo_call::<WorktreeListResult>(&rig, "worktree.list", json!({})).await)
                .worktrees
                .into_iter()
                .find(|w| w.path.ends_with("wt with space"))
                .and_then(|w| w.locked)
        };
        round_trip(
            &rig,
            cmd(
                &rig,
                "worktree.lock",
                json!({ "path": path, "reason": "busy" }),
            ),
            SAME_STATE,
            || async {
                assert_eq!(
                    locked_state().await.and_then(|l| l.reason).as_deref(),
                    Some("busy")
                );
            },
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "worktree.unlock", json!({ "path": path })),
            SAME_STATE,
            || async {
                assert!(locked_state().await.is_none());
            },
        )
        .await;
        std::fs::write(std::path::Path::new(&path).join("new.txt"), "x\n").unwrap();
        let at = json!({ "path": path });
        let changes: WorktreeChangesResult =
            must(repo_call(&rig, "worktree.changes", at.clone()).await);
        assert_eq!(changes.changed, 1);
        let loss: WorktreeLossDto = must(repo_call(&rig, "worktree.loss", at).await);
        assert_eq!(loss.untracked, ["new.txt"]);
        assert_eq!(loss.branch.as_deref(), Some("refs/heads/wt-branch"));
        assert!(!loss.missing && loss.staged.is_empty() && loss.nested.is_empty());
        must(
            cmd(
                &rig,
                "worktree.remove",
                json!({ "path": path, "force": true }),
            )
            .await,
        );
        let after = must(repo_call::<WorktreeListResult>(&rig, "worktree.list", json!({})).await);
        assert_eq!(after.worktrees.len(), 1);
        must(cmd(&rig, "worktree.prune", json!({ "paths": [path] })).await);
        rig.dispose().await;
    });
}

// submodule.*

#[test]
fn adds_lists_and_removes_a_submodule() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let lib = RepoFixture::in_env(&rig.env)
            .commit("lib", CommitOptions::with_files([("lib.txt", "lib\n")]))
            .build()
            .unwrap();
        let url = lib.path().to_string_lossy().into_owned();
        round_trip(
            &rig,
            cmd(
                &rig,
                "submodule.add",
                json!({ "url": url, "path": "vendor/lib" }),
            ),
            CHANGES,
            nothing,
        )
        .await;
        let listed =
            must(repo_call::<SubmoduleListResult>(&rig, "submodule.list", json!({})).await)
                .submodules;
        let paths: Vec<&str> = listed.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["vendor/lib"]);
        must(cmd(&rig, "commit.create", json!({ "message": "add lib" })).await);
        must(cmd(&rig, "submodule.update", json!({ "paths": ["vendor/lib"] })).await);
        round_trip(
            &rig,
            cmd(&rig, "submodule.remove", json!({ "path": "vendor/lib" })),
            CHANGES,
            nothing,
        )
        .await;
        rig.dispose().await;
    });
}

// ignore.*, hooks.*

#[test]
fn ignore_add_and_stop_tracking() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let added = round_trip(
            &rig,
            cmd(
                &rig,
                "ignore.add",
                json!({ "pattern": "*.log", "file": "root" }),
            ),
            SAME_STATE,
            || async {
                assert!(read(&rig, ".gitignore").contains("*.log"));
            },
        )
        .await;
        assert_eq!(
            added.value.get("file").and_then(|v| v.as_str()),
            Some(".gitignore")
        );
        round_trip(
            &rig,
            cmd(&rig, "ignore.add", json!({ "pattern": "secret.txt" })),
            SAME_STATE,
            nothing,
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "ignore.stopTracking", json!({ "paths": ["b.txt"] })),
            CHANGES,
            nothing,
        )
        .await;
        assert!(rig.stack.exists("b.txt"));
        rig.dispose().await;
    });
}

#[test]
fn hooks_list_set_enabled_and_set_path() {
    run(|spawn| async move {
        let rig = boot_with(&spawn, |b| b.hook("pre-commit", "exit 0", 0)).await;
        let hooks =
            || async { must(repo_call::<HooksViewDto>(&rig, "hooks.list", json!({})).await) };
        let enabled = || async {
            hooks()
                .await
                .hooks
                .into_iter()
                .find(|h| h.name == "pre-commit")
                .map(|h| h.enabled)
        };
        assert_eq!(enabled().await, Some(true));
        round_trip(
            &rig,
            cmd(
                &rig,
                "hooks.setEnabled",
                json!({ "name": "pre-commit", "enabled": false }),
            ),
            SAME_STATE,
            || async {
                assert_eq!(enabled().await, Some(false));
            },
        )
        .await;
        round_trip(
            &rig,
            cmd(&rig, "hooks.setPath", json!({ "path": ".githooks" })),
            SAME_STATE,
            || async {
                assert!(hooks().await.configured.is_some());
            },
        )
        .await;
        rig.dispose().await;
    });
}

// init.*

#[test]
fn init_templates_lists_the_catalogue_init_create_creates_a_repository_with_templates() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let templates = must(call::<InitTemplatesResult>(&rig, "init.templates", json!({})).await);
        assert!(templates.gitignore.contains(&"Node".to_owned()));
        assert!(templates.licences.contains(&"MIT".to_owned()));
        let target = temp_dir(&rig).join("new repo");
        let target_str = target.to_string_lossy().into_owned();
        let created = must(
            call::<InitCreateResult>(
                &rig,
                "init.create",
                json!({
                    "path": target_str,
                    "initialBranch": "trunk",
                    "gitignoreTemplates": ["Node"],
                    "licence": { "id": "MIT", "holder": "Ada" },
                    "readme": true,
                }),
            )
            .await,
        );
        assert_eq!(created.info.worktree.as_deref(), Some(target_str.as_str()));
        let mut files = created.created.clone();
        files.sort();
        assert_eq!(files, [".gitignore", "LICENSE", "README.md"]);
        assert!(
            std::fs::read_to_string(target.join("LICENSE"))
                .unwrap()
                .contains("Ada")
        );
        assert!(
            std::fs::read_to_string(target.join(".git").join("HEAD"))
                .unwrap()
                .contains("refs/heads/trunk")
        );
        rig.dispose().await;
    });
}

// commands.*

#[test]
fn commands_run_runs_any_kind_commands_list_describes_the_registered_handlers() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        write(&rig, "README.md", "via run\n");
        let r = must(
            cmd(
                &rig,
                "commands.run",
                json!({ "spec": { "type": "stage", "params": { "paths": ["README.md"] } } }),
            )
            .await,
        );
        assert!(r.journal_entry_id.is_some());
        assert_eq!(git(&rig, &["diff", "--cached", "--name-only"]), "README.md");
        let list =
            must(call::<CommandsListResult>(&rig, "commands.list", json!({})).await).commands;
        let stage = list.iter().find(|c| c.command_type == "stage").unwrap();
        assert_eq!(
            serde_json::to_value(stage).unwrap(),
            json!({ "type": "stage", "kind": "local", "undoable": true, "cancellable": "queued-only" })
        );
        assert!(list.iter().any(|c| c.command_type == "signing.configure"));
        rig.dispose().await;
    });
}

#[test]
fn commands_run_rejects_bad_params_with_the_field_path_and_unknown_kinds() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let bad = cmd(
            &rig,
            "commands.run",
            json!({ "spec": { "type": "branch.create", "params": { "name": 42 } } }),
        )
        .await
        .unwrap_err();
        assert_eq!(bad.code, ErrorCode::InvalidArgument);
        assert!(
            serde_json::to_string(&bad.details)
                .unwrap()
                .contains("spec.params.name")
        );
        let unknown = cmd(
            &rig,
            "commands.run",
            json!({ "spec": { "type": "format.disk", "params": {} } }),
        )
        .await;
        assert!(unknown.is_err());
        rig.dispose().await;
    });
}

#[test]
fn undo_prune_keeps_the_newest_entries_undo_on_an_empty_journal_is_not_found() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let empty = cmd(&rig, "undo.undo", json!({})).await.unwrap_err();
        assert_eq!(empty.code, ErrorCode::NotFound);
        for name in ["t1", "t2", "t3"] {
            must(cmd(&rig, "tag.create", json!({ "name": name })).await);
        }
        must(repo_call::<()>(&rig, "undo.prune", json!({ "count": 1 })).await);
        let entries =
            must(repo_call::<UndoEntriesResult>(&rig, "undo.entries", json!({})).await).entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].params.get("name").and_then(|v| v.as_str()),
            Some("t3")
        );
        rig.dispose().await;
    });
}
