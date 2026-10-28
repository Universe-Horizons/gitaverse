# gitaverse-adapter-hosting-github parity

Port of `packages/adapter-hosting-github` (rust-port-plan.md §6, wave 3). Status: **ported** (2026-10-26). Every TS test case is ported or waived below; `cargo fmt --check`, `cargo clippy -p gitaverse-adapter-hosting-github --all-targets -- -D warnings` (also for `x86_64-pc-windows-gnu` and `aarch64-apple-darwin`) and `cargo test -p gitaverse-adapter-hosting-github -- --include-ignored` pass.

TS cases count each `it`, each row of an `it.each` table and each `fc.assert` property as one case (recounted from the sources). A TS `it.each` table is one Rust test that loops over the same rows, so "Rust tests" can be lower than "Rust cases". Contract bindings count the 16 cases of the shared suite per binding.

| TS test file                       | TS cases                                                                            | Rust tests                                                                                                                              | Rust cases     | Status                          |
| ---------------------------------- | ----------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- | -------------- | ------------------------------- |
| `src/client.test.ts`               | 59 (38 `it`, `it.each` of 7 tokens and of 14 `Link` headers)                        | `src/client/tests.rs` (41, 1 Rust-only)                                                                                                 | 59             | Ported (see waivers 1 and 2)    |
| `src/config.test.ts`               | 51 (16 `it`, `it.each` of 8 base URLs, 4 bad base URLs, 7 hosts, 16 repository ids) | `src/config/tests.rs` (20)                                                                                                              | 51             | Ported (see waiver 1)           |
| `src/config.prop.test.ts`          | 6 (5 `it`, 6 `fc.assert`)                                                           | `src/config/tests.rs` (`proptest!`, 6, 1 Rust-only)                                                                                     | 6              | Ported                          |
| `src/errors.test.ts`               | 25 (14 `it`, `it.each` of 11 statuses)                                              | `src/errors/tests.rs` (16, 1 Rust-only)                                                                                                 | 25             | Ported                          |
| `src/mappers.test.ts`              | 24 (one `fc.assert`)                                                                | `src/mappers/tests.rs` (24, golden payloads in `tests/golden/`)                                                                              | 24             | Ported                          |
| `src/factory.test.ts`              | 7                                                                                   | `tests/factory.rs` (7)                                                                                                                  | 7              | Ported                          |
| `src/provider.test.ts`             | 89 (83 `it`, `it.each` of 6 keys)                                                   | `tests/provider.rs` (86, 2 Rust-only)                                                                                                   | 89             | Ported (see waiver 1)           |
| `src/local-server.int.test.ts`     | 6 + contract binding (16)                                                           | `tests/local_server_int.rs` (6 + 16 + 1 Rust-only, all socket tests `#[ignore = "real-git"]`)                                           | 22             | Ported                          |
| `src/contract.test.ts`             | 0 own; 2 bindings (32)                                                              | `tests/contract.rs` (`github_com_simulator`, `github_enterprise_server_simulator`)                                                      | 32             | Ported                          |
| `src/contract.int.test.ts`         | 0 own; 3 bindings (48)                                                              | `tests/contract.rs` (`github_com_mock_agent`, `ghes_with_base_url_mock_agent`, `ghes_under_a_sub_path_with_api_v3_base_url_mock_agent`) | 48             | Ported                          |
| `src/hosting-provider.contract.ts` | 16 (the vendored suite)                                                             | `gitaverse_testing::contracts::hosting_provider`, bound 6 times here                                                                    | 16 per binding | Ported (in `gitaverse-testing`) |

Totals: 267 TS cases of the package's own tests plus 96 contract-case runs (6 bindings × 16) = 363; 303 Rust tests (`cargo test -p gitaverse-adapter-hosting-github -- --list --include-ignored`): 107 unit and property tests in `src/`, 80 contract cases in `tests/contract.rs`, 7 in `tests/factory.rs`, 86 in `tests/provider.rs`, 23 in `tests/local_server_int.rs` (22 ignored as `real-git`: they open sockets on 127.0.0.1). Rust-only tests: `next_page_of_reads_space_separated_relations_and_case`, `repo_path_accepts_names_of_the_allowed_alphabet`, `utc_string_matches_date_to_utc_string` (checks the test's `toUTCString` helper), `search_reads_at_most_five_pull_requests_at_a_time_and_keeps_the_order`, `every_future_is_send` and `binds_every_case_of_the_suite`.

### Waivers (part of a case, TS-only inputs)

1. **Inputs a Rust type cannot hold.** Port numbers are `u64` and page sizes `u32`, so the TS inputs `-1`, `1.5`, `NaN`, `Infinity`, `-5` and `10.9` cannot be passed: `checkNumber` keeps `0`, `2^60` and `2^53` (out of range), `clampPerPage` keeps `undefined`, `0`, `500` and `10`, `pullRequests.get(…, 1.5)` is dropped, and `merge(…, -1)` and `repos({ perPage: -3 })` use `0` (the same refusal and the same clamp).
2. **`skip: undefined`** in a query: a Rust query list has no undefined entries, so the row only checks the other parameters.

## Test helpers

- `__fixtures__/github-server.ts` (the recorded-payload simulator) is TypeScript code, so it is ported as `tests/support/simulator.rs` (same payloads, routes, failure injection and pagination) rather than read.
- `__fixtures__/scripted-http.ts` is `tests/support/scripted.rs`, also included by the unit tests of `src/client.rs` through `#[path]`; `__fixtures__/harness.ts` and `subject.ts` are `tests/support/mod.rs`; `__fixtures__/render.ts` is `src/test_util.rs`.
- `__fixtures__/undici-http.ts` (undici `MockAgent`) is `gitaverse_testing::FakeHttpClient` with a route that mounts the simulator on one origin (`tests/contract.rs`); the `node:http` server and `LoopbackHttp` of `local-server.int.test.ts` are `gitaverse_hosting_common::test_support::{LoopbackServer, TestHttpClient}`, with a wall clock on threads in the test file.
- The golden payloads are in `tests/golden/` (copied byte for byte from `packages/adapter-hosting-github/src/__golden__`), read through `gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), "")`.
- Fake clocks: `gitaverse_testing::FakeClock`; the TS `clock.advance`/`runAll` steps become `poll_once` plus `advance_ms`/`run_next` on the same thread.
- Log assertions use `gitaverse_testing::RecordingLogger` through `support::record_logs()`, which first sets a process-wide subscriber that records nothing but keeps every callsite's interest at "sometimes" and the maximum level at `TRACE`. Without it, `tracing`'s process-wide interest cache made `delete_branch_never_removes_the_base_branch_fails_softly_and_skips_deleted_forks` fail in about half of the parallel runs (the event never reached the thread-local logger).

## Deviations from TypeScript

1. **Numbers.** Pull request and issue numbers are `u64` (see waiver 1). A payload number that is negative or fractional is a `ParseError` (TS accepted any safe integer for `number`, and any number from a search result).
2. **Logging** goes through `tracing` (coding standards §8): the messages keep the TS names (`github.retry`, `github.graphql.skipped`, `github.pr.reviewersFailed`, `github.pr.metadataFailed`, `github.pr.deleteBranchFailed`); fields are `status`, `attempt`, `wait_ms`, `number` and `code`. The `logger` of `ProviderContext` is gone (the port record has none).
3. **Request JSON key order.** Bodies are `serde_json` values without `preserve_order`, so keys go out sorted, where `JSON.stringify` keeps insertion order. GitHub reads JSON objects by key; the tests compare parsed bodies. (Wave 6: the workspace now enables serde_json's `preserve_order`, because GPUI turns it on and Cargo unifies features, rust-coding-standards.md §15.8; objects keep insertion order, as in TS, so this deviation no longer applies.)
4. **Retry policy** is internal (`RetryPolicy::default()`, the TS defaults: 3 attempts, 250 ms doubling to 4 s, rate-limit waits up to 2 s). TS let `ClientDeps.retry` override it, but `index.ts` exported neither the client nor the policy.
5. **Concurrency of search reads.** TS `#pool` runs five promise workers; Rust polls five worker futures on the caller's task (no spawning, coding standards §9), with the same bound, the same first-error-wins rule and the same order.
6. **Ids as strings.** Review and SSH key ids that are JSON numbers use `serde_json`'s number text, which matches `String(n)` for integers (the only ids GitHub sends).
7. **JavaScript built-ins** come from `gitaverse-hosting-common` and inherit its deviations: zone-less dates are UTC, message clipping stops before a surrogate pair instead of keeping a lone surrogate, and a JSON string with an unpaired surrogate escape does not parse.
8. **Unused TS option dropped:** `ListOptions.mapError` of the provider's `#list` was never set by any caller.
9. **OAuth.** The package has no OAuth flow code (only `githubProvider.oauth`, the endpoints with PKCE and the device flow); the flows live in the application, so `LoopbackListenerPort` and `SecureRandomPort` are not used here.

## Public API

`GithubProviderFactory` (TS `githubProvider`), `GithubProvider`, `GITHUB_SCOPES` (TS `githubScopes`), `resolve_endpoints` and `Endpoints`, as TS `index.ts` exports them; the port records come from `gitaverse-ports`.

## Dependencies

A subset of the scaffold's (rust-port-plan.md §3 row `gitaverse-adapter-hosting-*`): kernel, ports, hosting-common, serde_json, tracing, url; dev: hosting-common with `test-support`, testing, test-support, futures-lite (`block_on` in tests), serde (`Serialize` bound in the mapper tests), proptest. The scaffold's `domain` and `smol` were unused and are dropped, and `futures-lite` and `serde` moved to dev, as in the other hosting adapters. No new third-party dependency. `cargo xtask check-crate-graph --strict` reports nothing for this crate.

## Wave 4 scaffold

`HostedMergeSpec::delete_branch` became an `Option<bool>` in `gitaverse-ports` (TS `deleteBranch?: boolean`, the GitLab tri-state flagged by wave 3). This adapter deletes the source branch only on `Some(true)`, as TS `spec.deleteBranch === true`. One Rust-only test was added for the unset and `false` cases: `an_unset_or_false_delete_branch_keeps_the_head_branch` (`tests/provider.rs`). The counts above are those of wave 3; add this test to them.
