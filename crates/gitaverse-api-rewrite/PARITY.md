# gitaverse-api-rewrite parity

Port of `packages/api-rewrite` (rust-port-plan.md §2, §6; TS module M-32): the `rewrite` method group (merge, rebase, interactive plans, cherry-pick, the in-progress banner with Continue / Skip / Abort, conflicts), its parameter and DTO types, the DTO mappers, the banner bridge and the command-kind map. Status: **ported** (wave 5, 2026-10-27). Rules: rust-coding-standards.md §14.

## Test parity

TS cases count every `it`/`test` call, every `it.each`/`describe.each` row and every `fc.assert` property (rust-port-plan.md §6). Rust tests are what `cargo test -p gitaverse-api-rewrite --all-features -- --list --include-ignored` reports; in brackets the tests marked `#[ignore = "real-git"]`. An `it.each` table is one Rust test that loops over the rows (each row on a fresh rig where TS used one).

| TS test file               | TS cases                                         | Rust tests                              | Status                                                                                                                                                                                    |
| -------------------------- | ------------------------------------------------ | --------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `api-rewrite.type.test.ts` | 6                                                | `tests/api_rewrite.rs`: 4               | 4 ported (the command-kind map, the Gitflow kinds, the served names, and "the real services satisfy the structural dependency" as a compile-time assertion); 2 waived (type-level, below) |
| `dto.test.ts`              | 14                                               | `tests/dto.rs`: 15                      | 14 ported + 1 Rust addition (the banner DTO's JSON round trip)                                                                                                                            |
| `methods.test.ts`          | 57 (33 call sites; `it.each` of 3 and 23 rows)   | `tests/methods.rs`: 34                  | Ported (2 adapted, below) + 1 Rust addition: every method of the group refuses non-objects                                                                                                |
| `rewrite.int.test.ts`      | 34 (6 flows × 2 transports + 22)                 | `tests/rewrite_int.rs`: 34 (34)         | Ported (real git; the flows run over the in-process and channel transports)                                                                                                               |
| `schemas.prop.test.ts`     | 5                                                | `tests/schemas_prop.rs`: 5 (`proptest`) | Ported                                                                                                                                                                                    |
| `schemas.test.ts`          | 40 (24 call sites; `it.each` of 8, 2 and 9 rows) | `tests/schemas.rs`: 24                  | Ported (1 extra assertion: a strict `break` entry)                                                                                                                                        |
| (none)                     |                                                  | `tests/bridge.rs`: 2                    | Rust additions: `bridge_banner` on its own (run loop, release, restart rules)                                                                                                             |

In all: 156 TS cases (154 ported, 2 waived); 118 Rust tests (34 real-git), all in `tests/`. Line coverage (`cargo llvm-cov`, real-git tests included): 97.1% (gate 85%).

### Waived

- `api-rewrite.type.test.ts` "method tables derive from the schemas" and "the core tables are the union of the read and rewrite tables": `expectTypeOf` checks of `RewriteMethods`/`RewriteCoreMethods`. The tables are the marker types of `methods` and `events` (§14.2), whose `Params`/`Result` the compiler checks; `RewriteCoreMethods` has no Rust type.

### Adapted

- `methods.test.ts`: the fake services record each call's options with every field (absent options `null`, flags `false`), so TS `not.toHaveProperty('x')` is `x` being `null` or `false`. "launchTool omits trustExitCode when absent": the service's `MergeToolCommand` has a plain flag, so an absent `trustExitCode` reaches it as `false`. Calls of the `it.each` "on a repository that is not open" rows go through `call_payload` with the TS JSON parameters.
- `dto.test.ts` and `schemas.test.ts`: TS checked a DTO against its zod result schema; here the DTO is written to JSON and read back into its wire type unchanged, and event-schema cases deserialize the payload type. A zod `safeParse` of parameters is `decode_params` of the JSON value (serde plus `Validate`), as the server does.

## Fixtures

| TS fixture                      | Rust home                                                                                                                                                                           | Status |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| `__fixtures__/fake-services.ts` | `tests/support/fake_services.rs` (`FakeRewriteServices` implements `RewriteApiServices`; `hold` returns a `Resolver`, `fail_next` takes an `ErrorCode`)                             | Ported |
| `__fixtures__/unit-rig.ts`      | `tests/support/unit_rig.rs`                                                                                                                                                         | Ported |
| `__fixtures__/rig.ts`           | `tests/support/rig.rs` (`open_local_stack` plus `real_rewrite_engine` with the process spawner; `TransportKind`: in process and channel; the rig owns its isolated git environment) | Ported |

## Deviations from TypeScript

1. **Services are one trait.** TS `RewriteApiServices` was a structural `Pick` of six services (`merge`, `squashMerge`, `rebase`, `cherryPick`, `conflicts`, `operationState`); Rust has one flat trait, [`RewriteApiServices`], implemented by the application's `RewriteServices`. Method names: `merge`, `fast_forward`, `analyze`, `squash`, `suggested_message`, `rebase_plan`, `rebase_run`, `rebase`, `reword`, `drop_commits`, `cherry_pick`, `cherry_pick_plan`, `cherry_pick_run_plan`, `conflicts_list`, `conflict_stages`, `conflict_parse`, `take_side`, `resolve`, `mark_resolved`, `launch_tool`, `operation_state` (TS `get`), `watch_banner`, `continue_operation`, `skip`, `abort`. `sessions` is the [`RewriteSessions`] trait (`get`, `list`, `events`), implemented by every `ReadRegistry`, so the host passes its `RepositoryRegistry`.
2. **No logger in `RewriteDeps`.** TS logged a failing `sink.emit`; a Rust `EventSink::emit` cannot fail, and a panicking banner listener is caught and logged by the application's `BannerWatch` (`banner listener threw`).
3. **The banner bridge runs its watches.** TS `OperationStateService.watch` read in the background; the Rust `BannerWatch` must be driven (`run(cancel)`, libraries never spawn). The group's start hook subscribes and creates the watches; the group hands one future, `BannerBridge::run`, to the server as a group task (`MethodGroupBuilder::task`), which drives every watch on the host's spawner and stops on dispose. `bridge_banner(services, sessions, sink)` returns a `BannerBridge` (`run`, `release`) instead of a `Release`. The host does not spawn these watches itself.
4. **Schemas are types.** `rewriteSchemas` (zod) is the parameter types (serde plus `Validate`, `<Marker>Params`) and the DTO types at the crate root; the TS check that each `spec.params` is the schema of its name is the check that each marker's `NAME` is the served name. Results are typed and not validated at run time (§14.4).
5. **Optional members refuse `null`.** zod `.optional()` refuses an explicit `null`; serde reads `null` as `None`. Every optional parameter member here uses a `present` deserializer, so `{ "ff": null }` is refused as in TS (the read group's parameters in `gitaverse-api` do the same with `wire::present`).
6. **Structural errors** stop at the first one (serde), as in every API crate (gitaverse-api deviation 1); a non-integral number for an integer member (`limit: 1.5`) is a structural error.
7. **`rewriteCommandKindMethods`** is `REWRITE_COMMAND_KIND_METHODS` (pairs in the order of `REWRITE_COMMAND_KINDS`) plus `rewrite_command_kind_method`; TS checked exhaustiveness at compile time, a test checks it here.
8. **DTO enums.** DTOs reuse the application and domain enums whose serde strings are the TS ones (`RewriteStatus`, `StopReason`, `RewriteOperation`, `ConflictKind`, `ConflictEntryType`, `AutostashOutcome`, `OperationKind`, `EolStyle`, `ConflictStyle`); `SideLabelDto::kind` stays a string (TS `z.string()`). Warnings reuse `gitaverse_api::MessageDto`; their details are a `wire::opt_keyed` map. `CherryPickResultDto` holds the outcome in a flattened `outcome` field (same JSON).
9. **Stage text decoding.** A truncated stage cut inside a multi-byte character drops that incomplete tail (TS decoded in stream mode); same results, implemented with `str::from_utf8`'s error length.
10. **Plans on the wire.** `PlanEntryDto` is its own strict, validated type; `dto::to_plan_entry` and `dto::to_range` convert wire values to the application's `PlanEntry`/`RebaseRange` (TS passed the parsed JSON as it was).
11. **Integration flows** run over the in-process and channel transports (TS: in-process and `MessagePort`); `validateResults: true` of the TS rig has no counterpart.

[`RewriteApiServices`]: src/services.rs
[`RewriteSessions`]: src/services.rs

8. **Parameters are objects, as zod.** The server decodes parameters through `gitaverse-api`'s strict deserializer (its deviation 16): a JSON array is never read as a struct of positional members (`["r1", "main"]` as `merge.analyze` parameters), also for the methods that reuse `gitaverse_api::RepoIdParams`. `tests/methods.rs` checks every method. 9. **Dependencies.** `serde_json` is a dev-dependency only (the tests build JSON; the crate's code does not).
