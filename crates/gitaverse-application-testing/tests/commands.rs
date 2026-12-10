//! Port of `commands.test.ts`: the runner of a session without a pipeline.

#![allow(
    clippy::unwrap_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use gitaverse_application_testing::{CommandSpec, no_command_runner};
use gitaverse_kernel::{CallOptions, ErrorCode};
use serde_json::json;

#[test]
fn no_command_runner_answers_every_call_with_unsupported_and_names_the_command() {
    smol::block_on(async {
        let runner = no_command_runner();
        let o = CallOptions::default();
        let run = runner.run(&CommandSpec::new("commit", json!({})), &o).await;
        let undo = runner.undo(&o).await;
        let redo = runner.redo(&o).await;
        for r in [&run, &undo, &redo] {
            assert_eq!(r.as_ref().unwrap_err().code(), ErrorCode::Unsupported);
        }
        assert!(run.unwrap_err().message().fallback.contains("commit"));
    });
}

#[test]
fn command_spec_serialises_its_type_as_the_ts_key() {
    let spec = CommandSpec::new("branch.create", json!({ "name": "x" }));
    assert_eq!(
        serde_json::to_value(&spec).unwrap(),
        json!({ "type": "branch.create", "params": { "name": "x" } })
    );
}

/// Rust addition (Architecture, ADR-0009): the fake answers the recursive tree listing from
/// its own objects, in path order, with the limit, and names the call.
#[test]
fn the_fake_lists_a_commit_tree_recursively_and_names_the_call() {
    use gitaverse_application_testing::commands::FakeGit;
    use gitaverse_domain::{Revspec, TreeEntryType};

    let git = FakeGit::new();
    git.commit_files(
        &[
            ("src/main.rs", "fn main() {}\n"),
            ("README.md", "hi\n"),
            ("a/b/c.txt", "c\n"),
        ],
        "first",
    );
    let engine = git.engine();
    let head = Revspec::parse("HEAD").unwrap();
    let o = CallOptions::default();
    let listing =
        smol::block_on(engine.blob.ls_tree_recursive(git.info(), &head, None, &o)).unwrap();
    let rows: Vec<_> = listing
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.entry_type, e.size))
        .collect();
    assert_eq!(
        rows,
        [
            ("README.md", TreeEntryType::Blob, Some(3)),
            ("a/b/c.txt", TreeEntryType::Blob, Some(2)),
            ("src/main.rs", TreeEntryType::Blob, Some(13)),
        ]
    );
    assert!(!listing.truncated);
    let cut = smol::block_on(
        engine
            .blob
            .ls_tree_recursive(git.info(), &head, Some(2), &o),
    )
    .unwrap();
    assert_eq!((cut.entries.len(), cut.truncated), (2, true));
    let gone = Revspec::parse("nope").unwrap();
    let unknown = smol::block_on(engine.blob.ls_tree_recursive(git.info(), &gone, None, &o));
    assert_eq!(unknown.unwrap_err().code(), ErrorCode::UnknownRevision);
    git.fail_next("blob.lsTreeRecursive", ErrorCode::Io);
    let failed = smol::block_on(engine.blob.ls_tree_recursive(git.info(), &head, None, &o));
    assert_eq!(failed.unwrap_err().code(), ErrorCode::Io);
    assert_eq!(git.count_calls("blob.lsTreeRecursive"), 4);
}
