//! The facade re-exports the module barrels (Rust-only: `packages/git-cli-engine/src/index.ts`
//! has no tests). Compile-time checks that the root items are the module crates' items: a
//! function item can only be reassigned the very same function, and a type annotation only
//! accepts the same type.

#![allow(
    unused_assignments,
    reason = "the reassignments are the type-identity check"
)]

use gitaverse_git_engine as engine;

#[test]
fn root_factories_are_the_module_crates_factories() {
    let mut read = engine::create_git_cli_read_engine;
    read = engine::read::create_git_cli_read_engine;
    let mut write = engine::create_git_cli_write_engine;
    write = engine::write::create_git_cli_write_engine;
    let mut blame = engine::create_git_cli_blame;
    blame = engine::blame::create_git_cli_blame;
    let mut command = engine::blame_command;
    command = engine::blame::blame_command;
    let mut remote = engine::create_git_cli_remote_engine;
    remote = engine::remote::create_git_cli_remote_engine;
    let mut classify = engine::classify_prompt;
    classify = engine::remote::classify_prompt;
    let mut rewrite = engine::create_git_cli_rewrite_engine;
    rewrite = engine::rewrite::create_git_cli_rewrite_engine;
    let mut render = engine::render_rebase_todo;
    render = engine::rewrite::render_rebase_todo;
    let mut merge_tree = engine::parse_merge_tree_output;
    merge_tree = engine::rewrite::parse_merge_tree_output;
    let mut unmerged = engine::parse_unmerged_entries;
    unmerged = engine::rewrite::parse_unmerged_entries;
    let _ = (
        read, write, blame, command, remote, classify, rewrite, render, merge_tree, unmerged,
    );
    assert_eq!(
        engine::DEFAULT_BLAME_CACHE_BYTES,
        engine::blame::DEFAULT_BLAME_CACHE_BYTES
    );
    assert_eq!(engine::DEFAULT_BLAME_CACHE_BYTES, 32 * 1024 * 1024);
}

#[test]
fn root_types_are_the_module_crates_types() {
    fn same<T>(_: Option<T>, _: Option<T>) {}
    same::<engine::GitCliBlame>(None, None::<engine::blame::GitCliBlame>);
    same::<engine::GitCliBlameDeps>(None, None::<engine::blame::GitCliBlameDeps>);
    same::<engine::BlameCli>(None, None::<engine::blame::BlameCli>);
    same::<engine::CachingBlamePort>(None, None::<engine::blame::CachingBlamePort>);
    same::<engine::GitCliReadEngine>(None, None::<engine::read::GitCliReadEngine>);
    same::<engine::GitCliReadEngineDeps>(None, None::<engine::read::GitCliReadEngineDeps>);
    same::<engine::GitCliWriteEngineDeps>(None, None::<engine::write::GitCliWriteEngineDeps>);
    same::<engine::BlameHunk>(None, None::<engine::blame::BlameHunk>);
    let hunks: Vec<engine::BlameHunk> = engine::BlamePorcelainParser::new()
        .parse_all(b"")
        .unwrap_or_default();
    assert_eq!(hunks, Vec::new());
    let opts = engine::BlameOptions::default();
    assert!(!opts.copies);
    let cache = engine::BlameCache::new(0);
    assert_eq!(cache.max_bytes(), 0);
    let _: Option<&dyn engine::BlamePort> = None;
}

#[test]
fn remote_and_rewrite_root_items_are_the_module_crates_items() {
    fn same<T>(_: Option<T>, _: Option<T>) {}
    same::<engine::RemoteEngine>(None, None::<engine::remote::RemoteEngine>);
    same::<engine::GitCliRemoteEngineDeps>(None, None::<engine::remote::GitCliRemoteEngineDeps>);
    same::<engine::PoolDisposalPolicy>(None, None::<engine::remote::PoolDisposalPolicy>);
    same::<engine::ProgressParser>(None, None::<engine::remote::ProgressParser>);
    same::<engine::AskpassBridge>(None, None::<engine::remote::AskpassBridge>);
    same::<engine::AskpassBridgeSession>(None, None::<engine::remote::AskpassBridgeSession>);
    same::<engine::AskpassBridgeDeps>(None, None::<engine::remote::AskpassBridgeDeps>);
    same::<engine::CloneOptions>(None, None::<engine::remote::CloneOptions>);
    same::<engine::ProgressEvent>(None, None::<engine::remote::ProgressEvent>);
    same::<engine::RewriteEngine>(None, None::<engine::rewrite::RewriteEngine>);
    same::<engine::GitCliRewriteEngineDeps>(None, None::<engine::rewrite::GitCliRewriteEngineDeps>);
    same::<engine::EditorBridge>(None, None::<engine::rewrite::EditorBridge>);
    same::<engine::SequenceEditorBridge>(None, None::<engine::rewrite::SequenceEditorBridge>);
    same::<engine::BridgeSession>(None, None::<engine::rewrite::BridgeSession>);
    same::<engine::RenderedRebaseTodo>(None, None::<engine::rewrite::RenderedRebaseTodo>);
    same::<engine::MergeTreeOutput>(None, None::<engine::rewrite::MergeTreeOutput>);
    same::<engine::MergeOutcome>(None, None::<engine::rewrite::MergeOutcome>);
    let _: Option<&dyn engine::RemotePort> = None;
    let _: Option<&dyn engine::MergePort> = None;
    let _: Option<&dyn engine::RebasePort> = None;
    let _: Option<&dyn engine::ConflictPort> = None;
    // TS `progressPhases`.
    assert_eq!(engine::ProgressPhase::ALL.len(), 11);
}
