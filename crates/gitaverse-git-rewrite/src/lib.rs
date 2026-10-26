//! Gitaverse rewrite engine (layer L4): the git CLI implementation of `ConflictPort`,
//! `MergePort`, `RebasePort`, `CherryPickPort`, `SequencerPort` and `MergeToolPort`, the
//! sequence-editor bridge and the todo renderer.
//!
//! Port of `packages/git-cli-engine/src/rewrite` (module M-29), see
//! `docs/management/rust-port-plan.md` (wave 2, engine split). The port traits and records are
//! in `gitaverse-ports`. Builds on `gitaverse-git-write`'s `internal` helpers (TS
//! `rewrite/internal/context.ts` re-exports them from `write/internal/context.ts`) and on
//! `gitaverse-git-read`'s [`ObjectPool`](gitaverse_git_read::ObjectPool) for stage contents;
//! its tests reuse the `test-support` helpers of `gitaverse-git-read` (scripted pool) and
//! `gitaverse-git-write` (fake repository, argv prefix). Deviations from TypeScript are listed
//! in this crate's `PARITY.md`.
//!
//! | TypeScript (`rewrite/index.ts`) | Rust |
//! |---|---|
//! | `createGitCliRewriteEngine(deps)` → `RewriteEngine` | [`create_git_cli_rewrite_engine`] → [`RewriteEngine`] |
//! | `GitCliRewriteEngineDeps` (`logger` included) | [`GitCliRewriteEngineDeps`] (no logger: `tracing`) |
//! | `EditorBridge`, `SequenceEditorBridge`, `BridgeSession` | [`EditorBridge`], [`SequenceEditorBridge`], [`BridgeSession`] |
//! | `renderRebaseTodo`, `RenderedRebaseTodo` | [`render_rebase_todo`], [`RenderedRebaseTodo`] |
//! | `parseMergeTreeOutput`, `parseUnmergedEntries`, `MergeTreeOutput` | [`parse_merge_tree_output`], [`parse_unmerged_entries`], [`MergeTreeOutput`] |
//! | the port types of `rewrite/types.ts` | `gitaverse_ports` (`ConflictPort`, `MergePort`, …) |
//!
//! Notes carried over from the TypeScript module (see `rewrite/index.ts`):
//!
//! 1. Outcomes instead of errors: a command that stops part-way (conflicts, `edit`, `break`,
//!    failed `exec`, an emptied pick, a `pre-merge-commit` hook refusal) returns `Ok` with a
//!    stopped outcome carrying the reason, the operation, the conflicts and HEAD; refusals
//!    that change nothing stay errors. The state is read after git exits, without the caller's
//!    cancellation. When git rejects a rendered todo it keeps the rebase open for
//!    `--edit-todo`; the engine aborts that rebase and returns `InvalidArgument`. A merge
//!    message cannot go through stdin (`git merge -F -` reads a file named `-` in git 2.43):
//!    it is written to a temporary file under `<gitDir>/gitaverse/` (removed afterwards) and
//!    passed with `--cleanup=whitespace`, so it never appears in argv.
//! 2. `ConflictPort::take_side` also resolves the paths (index stage 0 from the chosen side via
//!    `update-index --index-info`, worktree from the index, deletions removed). Submodule
//!    checkouts are not touched, and a deletion never reaches through a symbolic link outside
//!    the worktree.
//! 3. External merge tools: `git mergetool` is not on the git-exec subcommand allowlist (it
//!    runs configured shell strings), so `MergeToolPort::launch` writes the stages itself and
//!    runs a `MergeToolCommand` (executable + argument template with
//!    `$BASE $LOCAL $REMOTE $MERGED`, no shell) through the optional `deps.spawner` with the
//!    installation's filtered environment.
//! 4. Editor bridges: no editor ever opens. `GIT_EDITOR`/`GIT_SEQUENCE_EDITOR` are explicit
//!    extras (`:` when nothing must be supplied). For an interactive rebase, a generated POSIX
//!    sh script under `<gitDir>/gitaverse/rebase-bridge/` copies the rendered todo and supplies
//!    `reword`/squash/`merge -c` messages keyed by the commit on the last line of
//!    `rebase-merge/done`, so later `--continue` calls (other processes) still get them; the
//!    files are removed when the rebase ends or aborts. Messages are protected from git's
//!    comment stripping by choosing a `core.commentChar` that starts none of their lines.
//! 5. Long-running commands (merge, rebase, cherry-pick, continue/skip/abort) have no
//!    execution timeout (hooks and `exec` items may run long); like every write they are
//!    cancellable only while queued. A process killed mid-way leaves git's state files, which
//!    `state`, `continue_operation` and `abort` read like any other in-progress operation.

mod bridge;
mod cherry_pick;
mod conflicts;
mod context;
mod engine;
mod merge;
mod mergetool;
mod parse;
mod paths;
mod rebase;
mod sequencer;
mod todo;

#[cfg(test)]
mod test_util;

#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod bridge_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod conflicts_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod merge_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod mergetool_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod parse_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod props;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod rebase_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod sequencer_tests;
#[cfg(test)]
#[allow(
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "plain emptiness assertions; the TS one-letter stacks and ids are kept"
)]
mod todo_tests;

pub use bridge::{
    BridgeSession, EditorBridge, NO_EDITOR_ENV, SequenceEditorBridge, no_editor_env, sh_path,
    sh_quote,
};
pub use cherry_pick::CHERRY_PICK_ARGV_LIMIT;
pub use context::GitCliRewriteEngineDeps;
pub use engine::{RewriteEngine, create_git_cli_rewrite_engine};
pub use mergetool::{MERGE_TOOL_MAX_BYTES, MergeToolFiles, expand_tool_args, stage_file_name};
pub use parse::{MergeTreeOutput, parse_merge_tree_output, parse_unmerged_entries};
pub use todo::{RenderedRebaseTodo, render_rebase_todo};

// The port types of the TS barrel (`rewrite/index.ts` exports them from `types.ts`); they are
// defined in `gitaverse-ports` (rust-port-plan.md §3) and re-exported here, as
// `gitaverse-git-blame` does for the blame port.
pub use gitaverse_ports::{
    AutostashOutcome, CherryPickOptions, CherryPickPort, ConflictEntry, ConflictEntryType,
    ConflictPort, ConflictSide, ConflictStages, FastForwardMode, FixupMessage, MergeMessage,
    MergeOptions, MergeOutcome, MergePort, MergePreview, MergeToolCommand, MergeToolPort,
    MergeToolResult, RebaseCommitAction, RebaseCommitItem, RebaseMerges, RebasePort, RebaseRange,
    RebaseStartOptions, RebaseTodo, RebaseTodoItem, SequenceOutcome, SequencerPort, SequencerState,
    StageContent, StageInfo, StageReadOptions, StopReason, StoppedOutcome,
};
