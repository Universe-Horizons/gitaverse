# gitaverse-adapter-hosting-bitbucket-dc parity

Port of `packages/adapter-hosting-bitbucket-dc` (rust-port-plan.md §6, wave 3). Status: **ported** (2026-10-25). Every TS test case has a Rust counterpart; the waived inputs are listed below.

TS cases are counted with `it.each` rows expanded and each `fc.assert` property as one case: **219 cases in 165 call sites** over 8 files. Rust has **170 tests**: 72 unit tests in `src/` (67 ported, 5 additional), 77 in `tests/provider.rs`, the 16-case contract binding in `tests/provider_contract.rs`, and 5 loopback tests in `tests/socket_int.rs` marked `#[ignore = "real-git"]`. Run them with `cargo test -p gitaverse-adapter-hosting-bitbucket-dc -- --include-ignored`.

| TS test file                        | TS cases                                | Rust tests                                                      | Rust cases                                                    | Status                              |
| ----------------------------------- | --------------------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------- | ----------------------------------- |
| `src/client.test.ts`                | 39 (28 call sites; one `it.each` of 12) | `src/client/tests.rs`                                           | 28 tests, 39 cases (the 12 status rows run in one table test) | Ported                              |
| `src/hosting-provider.contract.ts`  | 16                                      | `gitaverse_testing::contracts::hosting_provider` (shared suite) | bound once, 16                                                | Ported (in `gitaverse-testing`)     |
| `src/mappers.test.ts`               | 28 (18 call sites)                      | `src/mappers/tests.rs`                                          | 18 tests, 28 cases                                            | Ported                              |
| `src/provider.contract.int.test.ts` | 0 (binding)                             | `tests/provider_contract.rs` (`hosting_provider_contract!`)     | 16                                                            | Ported                              |
| `src/provider.test.ts`              | 77                                      | `tests/provider.rs`                                             | 77                                                            | Ported (3 inputs waived, see below) |
| `src/socket.int.test.ts`            | 5                                       | `tests/socket_int.rs` (`#[ignore = "real-git"]`)                | 5                                                             | Ported                              |
| `src/urls.prop.test.ts`             | 7                                       | `src/urls/tests.rs` (`proptest!`)                               | 7                                                             | Ported                              |
| `src/urls.test.ts`                  | 47 (14 call sites)                      | `src/urls/tests.rs`                                             | 14 tests, 47 cases                                            | Ported                              |

Additional Rust tests (no TS counterpart): `util::tests` (3: JavaScript number conversions, `decodeURIComponent`, host and truncation helpers) and `provider::tests` (2: the hand-written SSH key matcher against the TS expression, cursor and page-size rules).

## Contract suite

`gitaverse_testing::contracts::hosting_provider` was bound here for the first time and passed unchanged against the in-memory Data Center (`IssueSupport::None`, `mutable: true`, anonymous, refused-token and rate-limited connections). Nothing in the suite was changed.

## Test infrastructure

- `tests/support/fake_dc_server.rs` ports `__fixtures__/fake-dc-server.ts`: the same stateful model (projects, repositories, pull requests with version counter, merge strategies and vetoes, build statuses, SSH keys, raw files, tokens, rate limiting, failure injection) under the `/bitbucket` context path. TS served it through undici's `MockAgent`; Rust implements `HttpClientPort` on the server itself (per-request cancellation, `max_response_bytes` and the "net connect disabled" error as `undici-http.ts` did). TS `failNext(regex, …)` takes a predicate over the decoded path (the crate does not depend on `regex`); TS `server.prJson = …` is `State::pr_json_hook`.
- `tests/support/mod.rs` ports `__fixtures__/harness.ts`. The TS inline `http` overrides (spy on `maxResponseBytes`, a 10-byte cap, cancel after the first POST) are one `WrappedHttp` in `tests/provider.rs`.
- `__fixtures__/undici-http.ts` is `gitaverse_hosting_common::test_support::TestHttpClient`, and the `node:http` server of `socket.int.test.ts` is `LoopbackServer`.
- Golden payloads are in `tests/golden/` (copied byte for byte from `packages/adapter-hosting-bitbucket-dc/src/__golden__`), read through `gitaverse_test_support::golden::golden_dir` and compared as serde JSON.
- Unit tests use `gitaverse_testing::{FakeHttpClient, FakeClock, RecordingLogger}`. Waits are driven with `poll_once` plus `FakeClock::advance`, the counterpart of `await clock.advance(...)`.

## Deviations from TypeScript

- **Logging.** `ProviderContext` has no logger (ports PARITY). The adapter emits `tracing` events with the TS messages (`bitbucketDc retry`, `bitbucketDc response`, `bitbucketDc could not delete the source branch`, `bitbucketDc could not roll back all review comments`) and structured fields; the token is never a field. The tests that read logs install a `RecordingLogger` on the test thread and call `tracing::callsite::rebuild_interest_cache()`, because a test on another thread may have cached a "never" interest for a call site first hit while no subscriber was installed.
- **Factory.** TS `bitbucketDcProvider` (a constant) is `bitbucket_dc_provider()`, and `createBitbucketDcProvider(retry)` is `create_bitbucket_dc_provider(RetryOptions)`, both returning `BitbucketDcFactory`. `parse_remote_path` returns `RemotePathMatch::Repo` or `NotARepository` (TS `undefined`).
- **`RetryOptions`.** The durations are `Duration`s (`base_delay`, `max_retry_wait`, `default_rate_limit`); TS `Partial<RetryOptions>` is struct update syntax over `RetryOptions::default()` (`DEFAULT_RETRY`).
- **Typed inputs.** Pull request numbers are `u64`, line numbers `u32` and `per_page` `u32`, so the TS inputs `-1`, `1.5` and `NaN` (`get validates the number`) cannot be expressed and are waived; `perPage: -5` is replaced by `0` (also clamped to 1). The safe-integer upper bound is still checked (`2^53 + 1` is `InvalidArgument`).
- **Empty JSON bodies.** `DcClient::json` returns `Value::Null` for an empty 2xx body where TS returns `undefined`; every reader treats both as "not an object".
- **Request bodies** are serialised by `serde_json` without `preserve_order`, so object keys go out in sorted order instead of insertion order. The server does not depend on key order. (Wave 6: the workspace now enables serde_json's `preserve_order`, because GPUI turns it on and Cargo unifies features, rust-coding-standards.md §15.8; objects keep insertion order, as in TS, so this deviation no longer applies.)
- **`checkout_ref`** is `Some("refs/pull-requests/N/from")` (the port field is optional).
- **Partial review errors** (`with_posted`) keep the original error's code, message and retryable flag and add `partial`, `postedComments` and `rolledBackComments`; the original error is the cause, as in TS.
- **JavaScript built-ins.** `encodeURIComponent`, `Date.parse` (for `Retry-After` dates), `TextDecoder` and `String.prototype.trim` come from `gitaverse-hosting-common`; `decodeURIComponent` (for `X-AUSERNAME`) is `gitaverse_hosting_common::js::decode_uri_component`, which refuses a signed escape such as `%+5` as JavaScript does; the regular expressions of the TS source (`restSuffix`, `fullSha`, `sshKeyFormat`, the login-redirect and conflict-reason patterns) are hand-written matchers with the same accepted language.
- **Truncation property.** Rust strings cannot hold lone surrogates, so the TS `truncate` property over `fc.string({ unit: 'binary' })` checks the length bound and that the kept text is a prefix of the input.
- **`resolveServerBase` idempotence property.** `fc.webUrl` has no proptest counterpart; a hand-written strategy produces http(s) URLs with host labels, optional ports, path segments with sub-delimiters and escapes, and optional queries.
- **Header-parsing test.** `new Date(ms).toUTCString()` is written out for the two instants the TS test uses.
- **Socket tests.** Each test starts its own `LoopbackServer` (TS shared one with a module-level `seen` list); the slow endpoint never answers (`Reply::Hang`) instead of answering after 500 ms; the refused port comes from a dropped `TcpListener`.
- **Dependencies.** The scaffold's unused `gitaverse-domain`, `serde` and (dev) `smol` were removed; tests drive futures with `futures_lite::future::block_on`.

## Wave 4 scaffold

`HostedMergeSpec::delete_branch` became an `Option<bool>` in `gitaverse-ports` (TS `deleteBranch?: boolean`, the GitLab tri-state flagged by wave 3). This adapter deletes the source branch only on `Some(true)`, as TS `spec.deleteBranch === true`. One Rust-only test was added for the unset and `false` cases: `an_unset_or_false_delete_branch_keeps_the_source_branch` (`tests/provider.rs`). The counts above are those of wave 3; add this test to them.
