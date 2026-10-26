# gitaverse-git-engine parity

Facade over the engine crates; port of the barrel `packages/git-cli-engine/src/index.ts` (rust-port-plan.md §2). The barrel has no tests of its own. Every test file of `packages/git-cli-engine` is tracked by the crate that ports its module:

| TS directory                          | Crate                   | Parity file                              |
| ------------------------------------- | ----------------------- | ---------------------------------------- |
| `packages/git-cli-engine/src/read`    | `gitaverse-git-read`    | `crates/gitaverse-git-read/PARITY.md`    |
| `packages/git-cli-engine/src/write`   | `gitaverse-git-write`   | `crates/gitaverse-git-write/PARITY.md`   |
| `packages/git-cli-engine/src/remote`  | `gitaverse-git-remote`  | `crates/gitaverse-git-remote/PARITY.md`  |
| `packages/git-cli-engine/src/rewrite` | `gitaverse-git-rewrite` | `crates/gitaverse-git-rewrite/PARITY.md` |
| `packages/git-cli-engine/src/blame`   | `gitaverse-git-blame`   | `crates/gitaverse-git-blame/PARITY.md`   |

`packages/git-cli-engine` may be deleted only when all five crates reach parity (rust-port-plan.md §6).

## The barrel itself

`index.ts` has no tests (0 TS cases). The facade re-exports each engine crate as a module and, at its root, the items of each TS module barrel (`export * from './<module>/index.js'`):

- read: `create_git_cli_read_engine`, `GitCliReadEngine`, `GitCliReadEngineDeps`;
- write: `create_git_cli_write_engine`, `GitCliWriteEngineDeps`, `PoolRegistry`;
- remote: `create_git_cli_remote_engine`, `RemoteEngine`, `GitCliRemoteEngineDeps`, `PoolDisposalPolicy`, `ProgressParser`, `AskpassBridge`, `AskpassBridgeSession`, `AskpassBridgeDeps`, `classify_prompt`, and the port types of `remote/types.ts` (`RemotePort`, `NetworkOperation`, `CloneOptions`, `ProgressEvent`, `ProgressPhase` (TS `progressPhases` is `ProgressPhase::ALL`) and the rest);
- rewrite: `create_git_cli_rewrite_engine`, `RewriteEngine`, `GitCliRewriteEngineDeps`, `EditorBridge`, `SequenceEditorBridge`, `BridgeSession`, `render_rebase_todo`, `RenderedRebaseTodo`, `parse_merge_tree_output`, `parse_unmerged_entries`, `MergeTreeOutput`, and the port types of `rewrite/types.ts` (`MergePort`, `RebasePort`, `CherryPickPort`, `SequencerPort`, `ConflictPort`, `MergeToolPort`, `MergeOutcome`, `RebaseTodo` and the rest);
- blame: `create_git_cli_blame`, `GitCliBlame`, `GitCliBlameDeps`, `BlameCli`, `blame_command`, `BlameCache`, `CachingBlamePort`, `DEFAULT_BLAME_CACHE_BYTES`, `BlamePorcelainParser`, and the port types `BlamePort`, `BlameHunk`, `BlameOptions`.

The port types are defined in `gitaverse-ports` (rust-port-plan.md §3) and reach the facade through the root re-exports of `gitaverse-git-remote`, `gitaverse-git-rewrite` and `gitaverse-git-blame`, so the facade's normal dependencies stay the five engine crates. Rust-only root items of the module crates (for example `remote::run_askpass_helper`, the entry point of the `gitaverse-askpass` binary, or `rewrite::expand_tool_args`) stay reachable through the module re-exports only.

| Rust test             | Cases         | Status                                                                                                                                                                                                                                                                   |
| --------------------- | ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `tests/facade.rs`     | 3             | Rust-only: compile-time checks that the root factories and types of all five barrels are the module crates' own items                                                                                                                                                    |
| `tests/facade_int.rs` | 10 (real git) | Rust-only: the shared read-engine smoke contract of `gitaverse-testing` (8 cases; TS binds it to the in-memory read model only) against the real read engine, and the write, blame, remote and rewrite root factories building working engines on git-fixtures scenarios |

Dev-dependencies: like every engine crate, `gitaverse-git-fixtures`, `gitaverse-testing` and `gitaverse-test-support` (rust-port-plan.md §3), the `test-support` features of `gitaverse-git-read` and `gitaverse-git-write` (the real-git stack and fake pool registry), and `gitaverse-kernel`, `gitaverse-domain` and `gitaverse-ports` for the test values (dev only, listed in the §3 row).
