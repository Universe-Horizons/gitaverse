# gitaverse-application-testing parity

Port of `packages/application-testing/src` (rust-port-plan.md §2, §6; TS module M-16): the root items of the TS barrel (`index.ts`), plus the shared `__fixtures__` of the application modules in the feature modules `commands`, `queries`, `local` and `remote` (ported and tracked by those modules' porters; see each module crate's `PARITY.md`).

## Test parity

TS cases count every `it`, every `it.each` row and every `fc.assert` property (§6). Real-git tests are `#[ignore = "real-git"]`; `node_fs.rs` uses a temporary directory but no git, so it runs by default.

| TS test file                    | TS cases                                                                                        | Rust tests                             | Rust cases                                         | Status                                      |
| ------------------------------- | ----------------------------------------------------------------------------------------------- | -------------------------------------- | -------------------------------------------------- | ------------------------------------------- |
| `commands.test.ts`              | 1                                                                                               | `tests/commands.rs`                    | 1 (+1 extra)                                       | Ported                                      |
| `journal-fixtures.test.ts`      | 27 (5 `it.each` fixture rows, 6 `it`, 1 + 13 `it.each` error rows + 1 error `it`, 1 round trip) | `tests/journal_fixtures.rs`            | 27                                                 | Ported                                      |
| `journal-fixtures.prop.test.ts` | 3                                                                                               | `tests/journal_fixtures.rs` (proptest) | 3                                                  | Ported                                      |
| `model-state.test.ts`           | 6                                                                                               | `tests/model_state.rs`                 | 6                                                  | Ported                                      |
| `node-fs.int.test.ts`           | 5                                                                                               | `tests/node_fs.rs`                     | 5                                                  | Ported (the symlink case is `#[cfg(unix)]`) |
| `recorder.test.ts`              | 6                                                                                               | `tests/recorder.rs`                    | 6                                                  | Ported; 2 adapted (below)                   |
| `scenario.int.test.ts`          | 31 (11 `it`, 20 `it.each` scenario rows)                                                        | `tests/scenario_int.rs`                | 31 (`opens_every_named_scenario` runs the 20 rows) | Ported, `real-git`                          |
| `test-session.int.test.ts`      | 2                                                                                               | `tests/test_session_int.rs`            | 2                                                  | Ported, `real-git`                          |
| `test-session.test.ts`          | 26                                                                                              | `tests/test_session.rs`                | 26 (+1 extra)                                      | Ported                                      |
| **Total**                       | **107**                                                                                         |                                        | **107 (+ extras)**                                 |                                             |

Adapted cases (TS-only mechanics replaced by their Rust analogue, not waived):

- `recordEngine` "works on class-based ports whose getters read private state": the TS `Proxy` must read members on the real instance. Rust wraps each port in a recording struct; the test checks that a wrapped port forwards to the same instance and that absent write ports stay absent.
- `recordEngine` "records a call that throws synchronously, then rethrows": Rust ports return `Result`; the test checks that a failing call is recorded and its error returned.

Extra Rust tests (no TS counterpart): `CommandSpec` serialises `type` (`tests/commands.rs`); a common-dir path classifies as a git-dir change (`tests/test_session.rs`); `real_clock` and `visible_state` (`tests/local_stack.rs`); the real engine factory, remote engine, rewrite engine and blame (`tests/real_engines_int.rs`, `real-git`); `PipelineRunner` (`tests/pipeline_runner.rs`, `required-features = ["commands"]`); every read and write port method recorded under its TS name and forwarded (`tests/recorder_ports.rs`, `required-features = ["local"]`, for the scripted write stubs).

Rust tests: 95 by default (`cargo test -p gitaverse-application-testing -- --include-ignored`), 98 with `--all-features`; 17 of them are `real-git`. The test targets `pipeline_runner` and `recorder_ports` have `required-features` and are skipped silently by a per-crate run without the features: run this crate's tests with `--all-features` (a workspace run enables the features through the module crates and includes them). Line coverage of the root modules (the feature modules are exercised by the module crates' tests): 91.8%.

## Layout and features

- Root (no feature; depends on `gitaverse-app-session` only among the application crates): `create_test_session`, `scenario`, the recorder, journal fixtures, model state, `node_file_system`, `read_model_of_repo`, `real_git_engine_factory`, `real_remote_engine`, `real_rewrite_engine`, `real_blame`, `real_clock`, `visible_state`, `RepoBuilder`.
- Feature `commands`: also `PipelineRunner` (the pipeline as a scenario `CommandRunner`).
- Feature `local`: also `open_local_stack` and `LocalStack` at the root (defined in the `local` module, whose `open_local_stack` now takes any `RepoBuilder`).
- The `queries` module re-exports the root recorder (`Recorder`, `RecordedCall`, `Hook`, `record_engine`), which moved to the root; `local::visible_state` re-exports the root item.

## Deviations from TypeScript

- `TestSession` is a struct owning the registry's `Arc<RepositorySession>` (`Deref` to it) next to the fakes, not the session object with added properties. The scenario helpers (`run`, `undo`, `redo`, `state`) are methods of every `TestSession`; `scenario().open()` returns a `TestSession`.
- Setup defects return `Err` instead of rejecting: `InvalidArgument` for `engine`/`engine_factory` without `repo`, the engine's code for a failed discovery or open, the repository's error when the initial state cannot be read (the registry is disposed first). The fallback text starts with `createTestSession:` as the TS message does. `TestSession::state` and `TestSession::dispose` panic where TS rejects mid-test.
- `repo` is a `SessionRepo` trait object (path, state, optional fixture `Repo`): TS passes structural stand-ins.
- `TestSessionOptions::write` is a `PartialEngine` of which only the write members are used (TS `Partial<WriteEngine>`).
- Background refresh work runs on the registry's `BackgroundTasks`; `emit_change` drives them while the debounce elapses (TS microtasks run by themselves). Real-file-system settling polls on the shared `real_clock`.
- The logger is not installed as the thread's default subscriber (that would make the session `!Send`); tests call `s.logger.install()`.
- Recorded calls leave out the repository and the call options (kept apart: `priority`, `timeout`, `cancel`), so TS `args[1]` is Rust `args[0]`. Read port arguments are JSON; write port arguments are their `Debug` text (the write option types are not all serialisable). Recorded events are typed (`RecordedEvents<SessionEvent>`). Read ports accept `Hook`s that may answer in place of the engine (used by the queries fixtures).
- `subscribe_all` filters one event bus by event name (a Rust bus carries one event enum).
- `CommandResult` is `serde_json::Value`; `CommandRunnerFactory` receives the finished `&TestSession`.
- Journal lines: `JournalLine` has separate `Undone`/`Redone` variants; `at` is an `f64`; absent `params`/`result` stay absent. Blank lines are what JavaScript `trim()` blanks (Unicode white space and U+FEFF).
- `node_file_system` is `gitaverse-adapter-os`'s `OsFileSystem` (TS kept a small `node:fs` port because `adapter-node` was not allowed); the OS error name is the `errno` detail (TS `osCode`).
- `real_git_engine_factory` returns `Result` (TS throws) and runs on `gitaverse-adapter-os` (`OsFileSystem`, `OsProcessSpawner`, `SystemClock`, `OsEnv` over the source environment). `RealGitEngineFactory::open_engines` and `pool_factory` are additions. The Rust executor has no logger parameter; `logger` is kept for API parity.
- `real_remote_engine` does not build an askpass bridge (the Rust bridge needs the `gitaverse-askpass` helper program this crate cannot locate): `RealRemoteEngineOptions::askpass` takes a ready `AskpassStarterPort`, and `start_askpass` answers `Unsupported` without one. `stall_timeout` is a `StallTimeout`.
- `real_rewrite_engine`'s `spawner: true` uses the factory's `OsProcessSpawner`.
- `real_clock` is one process-wide `SystemClock` (its timer thread lives for the process).
- `RepoBuilder::build_repo` (not `build`, which would shadow `RepoFixtureBuilder::build`); `RepoSource` wraps a build closure; `ScenarioRepo` is a scenario name or a source.
- `scenario().with_real_git` tests use `real_git_engine_factory` instead of the TS test's hand-written CLI factory (which stood in for the real engine before it existed).
- Disposing a scenario session removes the repository directory and drops the scenario's `IsolatedGitEnv`; the fixture `Repo` itself is dropped with the session (its `Drop` removes whatever is left).
- `commands::FakeGit` builds its read model (config, diff, graph, history) with the fake's own repository id (`FAKE_REPO_ID`, `fake-repo`) and root (`FAKE_ROOT`). TS builds it with the scenario default `scenario-repo`, so every read through the model answered `NotARepository` (`readModel.otherRepo`) for the fake's session; a fix shared with TS (reported for a TS fix). Guarded by `the_fake_session_answers_config_reads_for_its_own_repository` in `gitaverse-app-signing`'s `tests/configure.rs`.

## Follow-ups

- The module fixtures `commands::open_real_session`/`real_git_engine`, `queries::session_of`/`real_session` and `local::model_session`/`open_local_stack` predate the root items and duplicate parts of them; they can move onto `create_test_session` and `real_git_engine_factory`. `remote::real_remote_engine(repo, stall_timeout)` already is a shorthand for the root `real_remote_engine` over a `real_git_engine_factory`.

## Rust addition

The recorder records `StatusPort::ignored_paths` (`status.ignoredPaths`, with the paths) and forwards it.

The recorder records `BlobPort::ls_tree_recursive` (`blob.lsTreeRecursive`, with the revision and the limit) and forwards it; the `FakeGit` engine answers it from its own objects (`flatten` of the commit's tree, in path order, with the limit) and names the call `blob.lsTreeRecursive`, so `fail_next` can fail it (Architecture, ADR-0009). Tests: `the_recursive_tree_listing_is_recorded_and_forwarded` (`tests/recorder_ports.rs`), `the_fake_lists_a_commit_tree_recursively_and_names_the_call` (`tests/commands.rs`).

The recorder records `StatusPort::unwatched_changes` and `StatusPort::submodule_paths` and forwards them (F-066).
