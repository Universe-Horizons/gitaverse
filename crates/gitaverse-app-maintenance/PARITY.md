# gitaverse-app-maintenance parity

Port of `packages/application/src/maintenance` (rust-port-plan.md §2, §6; TS module M-49): the `maintenance.run` command and its handler, `MaintenanceService`, the diagnostics bundle (`DiagnosticsService`, `serialize_bundle`) and its sanitiser. Status: **ported** (wave 4, 2026-10-26).

TS cases are counted per §6: a TS `it` is one case, every `it.each` row is one case, every `fc.assert` property is one case. Real-git cases run with the other tests (`cargo test -p gitaverse-app-maintenance`).

| TS test file                  | TS cases                                                  | Rust tests                                                           | Rust cases | Status                      |
| ----------------------------- | --------------------------------------------------------- | -------------------------------------------------------------------- | ---------- | --------------------------- |
| `diagnostics.test.ts`         | 15                                                        | `src/diagnostics_tests.rs`                                           | 15         | Ported                      |
| `handler.test.ts`             | 23                                                        | `tests/handler.rs`                                                   | 23         | Ported                      |
| `maintenance-service.test.ts` | 9                                                         | `tests/service.rs`                                                   | 9          | Ported                      |
| `maintenance.int.test.ts`     | 20                                                        | `tests/maintenance_int.rs` (real git)                                | 20         | Ported                      |
| `measure.test.ts`             | 5                                                         | `src/measure_tests.rs`                                               | 5          | Ported                      |
| `sanitize.prop.test.ts`       | 3 (3 properties)                                          | `src/props.rs`                                                       | 3          | Ported                      |
| `sanitize.test.ts`            | 19                                                        | `src/sanitize_tests.rs`                                              | 17         | 17 ported, 2 waived (below) |
| `tasks.prop.test.ts`          | 4 (4 properties)                                          | `src/props.rs`                                                       | 4          | Ported                      |
| `tasks.test.ts`               | 37 (11 call sites; `it.each` tables of 6, 13 and 10 rows) | `src/tasks_tests.rs` (each table is one test looping over every row) | 37         | Ported                      |
| **Total**                     | **135**                                                   |                                                                      | **133**    | 133 ported, 2 waived        |

Rust-only tests (no TS counterpart), 8:

- `src/diagnostics_tests.rs` (1): `DiagnosticSession::of` maps a session without statistics.
- `tests/handler.rs` (2): the report survives a JSON round trip (rust-coding-standards.md §13.4); the handler matches its undo guarantee row, which promises nothing (`maintenance.run` is not undoable: `gc`, `commit-graph` and LFS pruning drop unreachable data and caches; implementation-plan.md §5).
- `src/measure_tests.rs` (1): the walk stops past the entry limit (`MAX_MEASURED_ENTRIES`).
- `src/sanitize_tests.rs` (2): credential keys keep `null` and empty values; containers deeper than the kernel's redaction depth are truncated.
- `src/tasks_tests.rs` (2): the records serialise with the TS names; `describe_failure` redacts and bounds the message.

Crate totals: 115 tests (61 unit including 7 proptests, 54 integration, of which 20 real-git). Line coverage with the real-git tests, excluding test-only files: 92.8% (gate 90%, rust-coding-standards.md §13.1).

## Waived cases

Allowed reasons only (rust-coding-standards.md §6).

| TS case                                                                                        | Reason                                                                                                                                                                                      |
| ---------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sanitize.test.ts` "represents errors, bytes, dates, bigint, non-finite numbers and functions" | JavaScript-only: the Rust input is a `serde_json::Value`, which cannot hold an `Error`, `Uint8Array`, `Date`, `bigint`, `NaN`/`Infinity` or a function (`-0` is covered by "normalises -0") |
| `sanitize.test.ts` "never throws on hostile getters or proxies"                                | JavaScript-only: getters and proxies do not exist in a `serde_json::Value`                                                                                                                  |

## Waived parts of cases

| TS case                                                                                             | Waived part                                         | Reason                                                                                                                                                                                                                                                                                       |
| --------------------------------------------------------------------------------------------------- | --------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sanitize.test.ts` "handles cycles, shared references, and a **proto** key"                         | cycles and the `__proto__` prototype hazard         | JavaScript-only: a `Value` is a tree (no cycles) and has no prototype; shared values (the same subtree twice) and a `__proto__` key as plain data are ported (`handles_shared_values`)                                                                                                       |
| `diagnostics.test.ts` "reads stats given as a property or as a method (with its receiver)"          | the property-or-method distinction and the receiver | JavaScript-only: a stats source is a closure (`StatsSource`); reading from every source is ported                                                                                                                                                                                            |
| `handler.test.ts` "turns a throwing port into a failed task, not a rejection"                       | the throw                                           | JavaScript-only: a Rust port cannot throw; a port answering `Err(Internal)` becomes a failed task (`turns_an_internal_port_failure_into_a_failed_task_not_an_error`)                                                                                                                         |
| `maintenance-service.test.ts` "rejects bad selections before touching the executor"                 | the unknown task `'rm' as never` passed to `run`    | unrepresentable: `MaintenanceTask` is a closed enum; parsing `"rm"` is rejected with `InvalidArgument` instead                                                                                                                                                                               |
| `maintenance-service.test.ts` "submits a normalised maintenance.run command and unwraps the report" | `timeoutMs` reaching the executor                   | not observable through a registered handler; `op_id` is checked through `op.started`, and `MaintenanceService::run` copies `call` (cancellation, timeout, priority) into `RunOptions` unchanged (a pre-cancelled token reaching the pipeline is checked in "passes executor errors through") |

## Fixtures

| TS fixture                                                                                                                                        | Rust home                                                                                           | Status |
| ------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- | ------ |
| `maintenance/__fixtures__/unit.ts` (`FakeMaintenance`, `FakeExtras`, `steppingClock`, `appError`, `unsupportedMaintenance`, `maintenanceContext`) | `tests/support/mod.rs` (used only by this crate's tests, so not in `gitaverse-application-testing`) | Ported |

The TS `FakeExecutor` of `maintenance-service.test.ts` becomes a recording `maintenance.run` handler on the commands harness (`make_harness` of `gitaverse_application_testing::commands`), because `MaintenanceService` holds a real `CommandExecutor`.

The real-git tests open the local stack of `gitaverse-application-testing` (`open_local_stack`/`LocalStack`, root items with feature `local`), as TS `openLocalStack`, and register the maintenance handlers in its registry; the clock is `real_clock()` and the file system the stack's (TS `realClock`, `nodeFileSystem`). State comparisons use `LocalStack::state` (TS `visibleState`, without `refs/gitaverse/*`).

## Deviations from TypeScript

- **Extras port.** `MaintenanceExtrasPort` (TS `ports.ts`) lives in `gitaverse-ports` and is re-exported here, as the TS barrel does. Its optional members become methods returning `Option<BoxFuture>` (`None`: not provided). `MaintenanceService::capabilities` probes them by calling the method with a cancelled token and dropping the future unpolled. That is safe only because the trait's documented contract (in `gitaverse-ports`) says a method does no work before its future is polled and answers `Some`/`None` independently of its arguments; the cancelled token is a second guard for an implementor that starts early. No real implementor exists yet.
- **`MaintenanceService::new(executor, extras)`** takes an `Arc<CommandExecutor>` (TS `Pick<CommandExecutor, 'run'>`). `run` re-reads the handler's `Value` result as a `MaintenanceReport`; a result that is not one is `Internal` (TS casts it).
- **`MaintenanceRunOptions`** is a struct with `op_id`, `call` and the task options (TS `RunOptions & MaintenanceOptions`). The task options cannot leak into the run options by construction.
- **No `join`.** `MaintenanceHandlerDeps` and `MaintenanceServicesDeps` have no `join`: the measured directory is a `Path` joined with `Path::join`.
- **`maintenanceParamsSchema`** (zod) becomes serde (`deny_unknown_fields`, because TS uses `.strict()`) plus `validate_maintenance_params`. `parse_maintenance_params` is TS `parseParams` (`InvalidArgument` `maintenance.invalidParams` with at most 5 `issues`). Unknown task names are rejected where a string becomes a `MaintenanceTask` (`FromStr`, `maintenance.unknownTask`), because `normalize_tasks` takes the closed enum.
- **Logging.** `ctx.logger.warn('maintenance.task.failed', …)` is `tracing::warn!` with the same message and the `task` and `code` fields.
- **Diagnostics sources** are closures (`LogSnapshotSource`, `DoctorSource`, `StatsSource`, `SessionsSource`) returning `Result`. A failing source is a warning, as when the TS source throws. `DiagnosticSession::of` leaves the refresh and cache statistics empty, because the session statistics types are not serialisable; a host that wants them fills them in.
- **Sanitiser input** is a `serde_json::Value` (TS `unknown`), so the JavaScript-only value kinds and their markers do not exist (see the waived cases). String limits count UTF-16 code units, like the TS `length`, and a surrogate pair is never split.
- **Regex.** The free-text credential patterns of `redactString` use the `regex` crate with the TS patterns unchanged (`\b` is ASCII, as in JavaScript). The home-directory scrubber and `isValidPrune` are matched by hand.
- **Sanitised object key order.** `sanitize` walks a `serde_json::Map`, which is a `BTreeMap` in this workspace (`serde_json` without `preserve_order`), so object keys come out sorted, and the `max_keys` cut (100) keeps the first 100 keys in sorted order and adds `"…": "[+more keys]"`, which also sorts among them. TS keeps the insertion order (`Object.entries`) and cuts after the first 100 inserted keys. For an object with more than 100 keys the bundle keeps a different subset than TS, and key order differs for every object. The input `Value` has no insertion order to keep (it is already sorted when built), so matching TS would need `preserve_order` across the workspace; not done (no consumer depends on the order, the keys are diagnostics). (Wave 6: the workspace now enables serde_json's `preserve_order`, because GPUI turns it on and Cargo unifies features, rust-coding-standards.md §15.8; objects keep insertion order, as in TS, so this deviation no longer applies.)

## Plan rows

- `regex` (the free-text credential patterns) is a third-party dependency; the §3 row of `gitaverse-app-maintenance` in rust-port-plan.md lists it since the wave 4 integration, and `cargo xtask check-crate-graph --strict` has no warning for it.
