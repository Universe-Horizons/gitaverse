# gitaverse-app-commands parity

Port of `packages/application/src/commands` (rust-port-plan.md §2, §6; TS module M-18): handlers and their registry, the executor pipeline, snapshots, backups, the undo journal and its schema, the undo guarantees and the `internal/` helpers. Status: **ported** (wave 4, 2026-10-26).

Every TS case is ported (a TS `it` is one case; there is no `it.each` in this module, and each `fc.assert` property is one proptest). Real-git cases are `#[ignore = "real-git"]` and run with `cargo test -p gitaverse-app-commands -- --include-ignored`.

| TS test file                | TS cases        | Rust tests                                                                                                                                                                                                                                        | Rust cases | Status |
| --------------------------- | --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- | ------ |
| `backup.test.ts`            | 10              | `tests/backup.rs`                                                                                                                                                                                                                                 | 10         | Ported |
| `commands.int.test.ts`      | 9               | `tests/commands_int.rs` (real git)                                                                                                                                                                                                                | 9          | Ported |
| `executor.test.ts`          | 28              | `tests/executor.rs`                                                                                                                                                                                                                               | 28         | Ported |
| `internal/internal.test.ts` | 14 (1 property) | `tests/internal.rs` (registry, `commandEngine`, `readRefs`, 4 `transition`): 7; unit tests in `src/internal/refs_blob.rs` (3, one proptest), `src/internal/support.rs` (`stableHash`, 1), `src/internal/identity.rs` (2), `src/guarantees.rs` (1) | 14         | Ported |
| `journal-schema.test.ts`    | 11              | `src/journal_schema_tests.rs`                                                                                                                                                                                                                     | 11         | Ported |
| `journal.test.ts`           | 35              | `tests/journal.rs`                                                                                                                                                                                                                                | 35         | Ported |
| `snapshot-store.test.ts`    | 21              | `tests/snapshot_store.rs`                                                                                                                                                                                                                         | 21         | Ported |
| `undo.prop.test.ts`         | 2 (1 property)  | `tests/undo_model.rs`                                                                                                                                                                                                                             | 2          | Ported |
| **Total**                   | **130**         |                                                                                                                                                                                                                                                   | **130**    |        |

Rust-only tests (no TS counterpart), 19:

- `src/internal/engine_tests.rs` (4): every method of every Null write port answers `Unsupported` with `{ port, method }` (TS builds the Null object with a `Proxy` and samples one method).
- `src/journal_schema_tests.rs` (2): lines round-trip in the TS key order; entries breaking the zod rules beyond structure are dropped.
- `src/types.rs` (5): enums and records serialise as the TS JSON, event names, `allowDuringOperation` rules, recorded messages.
- `src/snapshot_store.rs` (2): `meta.json` key order, the `previous:` link parser.
- `src/journal.rs` (2): entries without CAS data are not undoable; step touches.
- `src/internal/identity.rs` (2): valid ids are one document-name segment; `worktree_key` per UTF-16 unit and length cap.
- `src/internal/support.rs` (2): base-36 as `Number.toString(36)`; `stable_hash` equals the TS values.

Crate totals: 149 tests (37 unit, 112 integration, of which 9 real-git). Line coverage with the real-git tests, excluding test-only files: 95.9% (gate 90%, rust-coding-standards.md §13.1).

## Waived parts of cases

Allowed reasons only (rust-coding-standards.md §6); the rest of each case is ported.

| TS case                                                                                       | Waived part                                            | Reason                                                                                 |
| --------------------------------------------------------------------------------------------- | ------------------------------------------------------ | -------------------------------------------------------------------------------------- |
| `internal.test.ts` "keeps real ports and fills missing write ports with Unsupported"          | the Null object is not thenable and has no symbol keys | JavaScript-only (Proxy semantics)                                                      |
| `backup.test.ts` "expands directories but skips nested repositories, links and invalid names" | the injected `../escape` entry                         | unrepresentable: a `RepoRelativePath` cannot hold it, so nothing can be skipped for it |

## Fixtures

| TS fixture                        | Rust home                                                                                                                                          | Status |
| --------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| `__fixtures__/fake-git.ts`        | `gitaverse_application_testing::commands` (`FakeGit`, `FAKE_ROOT`, `FAKE_GIT_DIR`)                                                                 | Ported |
| `__fixtures__/file-store.ts`      | `gitaverse_application_testing::commands::file_document_store` (the production `JsonFileDocumentStore` of `gitaverse-adapter-os`, durable appends) | Ported |
| `__fixtures__/handlers.ts`        | `tests/support/mod.rs` (`probe()`, `Probe`)                                                                                                        | Ported |
| `__fixtures__/harness.ts`         | `gitaverse_application_testing::commands` (`make_harness`, `Harness`, `HarnessOptions`, `open_fake_session`)                                       | Ported |
| `__fixtures__/sample-handlers.ts` | `gitaverse_application_testing::commands` (`sample_handlers` and one item per handler)                                                             | Ported |

`gitaverse_application_testing::commands` also holds `real_git_engine` and `open_real_session`, written as stand-ins for the root `realGitEngineFactory` and `createTestSession` before application-testing ported them. `commands_int.rs` now uses the root `create_test_session` and `real_git_engine_factory`, as TS does; the stand-ins stay for the modules whose tests still use them (maintenance).

## Public items beyond the TS barrel

- `command_engine` (TS `internal/support.ts` `commandEngine`): needed by `gitaverse-application-testing` (the harness) and by handlers of the modules above.
- `undo_support` module: the CAS state helpers of the default undo (`internal/state.ts`), the refs blob codec, identity helpers, `stable_hash` and the journal line schema (`journal-schema.ts`). Needed by `gitaverse-app-rewrite` (its undo tests use `JournalLine`, `read_identity`, `worktree_key`) and by this crate's integration tests `tests/internal.rs` and `tests/journal.rs`, which use `gitaverse-application-testing` and therefore cannot be unit tests (§13.1). rust-coding-standards.md §13.1 lists only `command_engine` and `sha256_hex` beyond the barrels and asks for root items, not a module; the module keeps generic names (`transition`, `read_refs`, `JournalLine`) out of the facade root. Reported to the integrate stage, which decides between listing the module in §13.1 and flattening it (flattening also changes `gitaverse-app-rewrite`).
- `RefsMode` and `RefsContent` are root items because barrel types use them (`RepoSnapshot::refs_mode`, TS `refsMode: 'all' | 'list'`; the result of `SnapshotStore::refs_of`, TS `RefsContent`).

## Deviations from TypeScript

- **Handlers** are a typed `CommandHandler` trait (associated `Params`/`Output`) stored erased as `AnyCommandHandler` in the registry, keyed by the TS command type string; params and results cross as `serde_json::Value` (§13.4). zod `schema` becomes `parse_params` (serde) + `validate` (`InvalidArgument` with `ParamIssue`s). The TS declaration-merged `CommandParams`/`CommandResults` maps have no Rust counterpart; `COMMAND_KINDS` lists the known types and the set stays open.
- **Cancellation**: `AbortSignal` becomes `CancellationToken`; `internal/abort.ts` (`abortedResult`, `neverAborts`) maps to the token's cancellation error (`Cancelled`/`Timeout`) and to a fresh `CancellationToken` for queued-only handlers once they run. `UndoJournal::undo/redo/prune/load` and the `SnapshotStore` methods take `&CallOptions` last.
- **Logging**: `CommandContext.logger` is replaced by `tracing` (redacted fields); output and progress stay callbacks.
- **Messages** stored in journals and snapshots are `RecordedMessage` (owned key, params, fallback), because kernel `Message` keys are `&'static str`.
- **Events**: `OpEvents` is the `OpEvent` enum on an `EventBus`, `name()` returning the TS event names.
- **Refresh failures**: TS spies make `forceRefresh`/`recordFingerprint` reject. The Rust refresh scheduler cannot fail those calls (it reports its own read failures as `refresh.failed`), so the two executor cases make the forced refresh's status reload fail instead and check the same outcome (command succeeds, entry journaled, `refresh.failed` carries the code). The "throwing `refresh.failed` listener" half belongs to the session's tests, since the session emits that event.
- **Lock priority**: the TS case spies on `lock.write({ priority, touches })`; the Rust lock takes the priority in `CallOptions` and does not expose it, so the case passes `Priority::Interactive` and checks the touches in `WriteStart` only.
- **Spies**: `vi.spyOn` on stores, the file system and ports becomes wrapper types in `tests/support/` and `FakeGit::fail_nth`/`on_call`.
- **Journal fixtures**: `journal.test.ts` and `journal-schema.test.ts` import `journalFixtures` from `@gitaverse/application-testing`. `tests/journal.rs` uses the ported `journal_fixtures`; `src/journal_schema_tests.rs` is a unit test, which cannot use application-testing (§13.1), so it keeps an inline copy of the fixtures.
- **`commands.int.test.ts`**: the session comes, as in TS, from `create_test_session` over `real_git_engine_factory` (real git CLI engine, fake clock for the registry, lock and refresh, fake watcher) and the pipeline uses `RealClock` and `RealFileSystem` of `gitaverse_git_fixtures::real_os`; TS shares one isolated git environment per file, Rust makes one per test (tests run in parallel); the journal store lives in the environment's temporary root instead of `mkdtemp`.
- **Undo property test**: `fc.assert` with `FC_NUM_RUNS ?? 100` becomes a proptest `TestRunner` with `PROPTEST_CASES` (default 100) over `gitaverse_testing::arb::arb_model_command`.

## Dependencies

kernel, domain, ports, app-session, futures-lite, serde, serde_json, tracing; dev: application-testing (feature `commands`), testing, git-fixtures, proptest, smol. Narrower than the scaffold's §3 row: `async-lock` is not used (no lock is held across an `.await`), and the dev-dependencies `git-engine`, `adapter-os` and `test-support` are not used (the real-git tests reach git through `gitaverse-application-testing`). The rust-port-plan.md §3 row was rewritten to match by the wave 4 integration.
