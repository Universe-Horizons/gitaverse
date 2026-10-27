# Rust coding standards

Rules for code under `crates/`. They implement [ADR-0004](../management/decisions/0004-rust-and-gpui.md) and carry over [ADR-0002](../management/decisions/0002-core-architecture.md) and [ADR-0003](../management/decisions/0003-testing-strategy.md) from TypeScript. The crate map and waves are in the [Rust port plan](../management/rust-port-plan.md). The TypeScript rules in [coding-standards.md](coding-standards.md) still apply to `packages/` and `apps/` until those are deleted. Everything marked **lint** is enforced mechanically, and CI fails on any warning.

## 1. Toolchain and workspace

- Rust **1.99.1**, pinned in `rust-toolchain.toml` with `clippy` and `rustfmt`. **Edition 2024**, `resolver = "3"`, `rust-version = "1.99"`. Toolchain bumps get their own pull request.
- One Cargo workspace at the repository root. Members are `crates/*`. Each crate is `crates/gitaverse-<name>/` with package name `gitaverse-<name>`.
- Every crate's `Cargo.toml` inherits `version`, `edition`, `rust-version`, `license` and `publish` from `[workspace.package]` and has `[lints] workspace = true`. Dependencies use `name.workspace = true`. A new third-party dependency goes into `[workspace.dependencies]` with an exact version, added by the orchestrator at integration (a porter proposes it in its crate's `PARITY.md`, or declares it locally with an exact version until integration).
- Dependencies must be MIT, Apache-2.0, BSD, ISC, Zlib or Unicode licensed (the licence of Gitaverse itself is still open). New dependencies are justified in the pull request. Prefer small crates with few transitive dependencies.

## 2. Lints

The workspace sets these in `Cargo.toml` (`[workspace.lints]`), and `clippy.toml` configures them:

| Lint | Level | Why |
|---|---|---|
| `unsafe_code` | **forbid** | No unsafe code anywhere. A future exception (for example a platform API) needs an ADR and its own crate |
| `missing_docs`, `unreachable_pub`, `unused_qualifications`, `rust_2018_idioms` | warn | Documented public API; no accidental `pub` |
| `clippy::pedantic` | warn | Group, with the short allow-list below |
| `clippy::unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `print_stdout`, `print_stderr`, `exit`, `mem_forget` | warn | No panics, debugging leftovers or console output in library code (section 5) |

Allow-list (pedantic lints switched off for the whole workspace):

- `must_use_candidate`: too noisy for builders and getters. `#[must_use]` is still required on guards and on functions whose only effect is the return value.
- `similar_names`: parsers legitimately use `old_no`/`new_no`, `ahead`/`behind`.
- `too_many_lines`: parser state machines and `match` tables are long by nature.

Adding to the allow-list needs a line here with the reason. A local exception uses `#[expect(clippy::lint_name, reason = "...")]`, never `#[allow]` without a reason. `expect` fails when the lint no longer fires, so stale exceptions do not pile up.

Tests are exempt from the panic family through `clippy.toml` (`allow-unwrap-in-tests` and the others). Integration test files under `tests/` start with `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]` if they use helpers outside `#[test]` functions.

CI runs `cargo clippy --workspace --all-targets -- -D warnings`, so every warning is an error. Do not commit code with warnings.

## 3. Crates and boundaries

- The allowed dependency edges are the table in [rust-port-plan.md §3](../management/rust-port-plan.md#3-crate-dependency-graph). Cargo forbids cycles. Test crates appear only under `[dev-dependencies]` of production crates.
- **Ownership by directory.** A porting agent edits only its own `crates/gitaverse-<name>/`. It never runs `cargo fmt --all` and never edits another crate, the root `Cargo.toml`, `Cargo.lock` beyond what `cargo` writes, or anything under `packages/` and `apps/`.
- **One public surface per crate:** `src/lib.rs` declares the modules and re-exports the public items (`pub use`). Modules that are not part of the API are private, and their items are `pub(crate)`. Deep paths into another crate's modules are not used. Re-export instead.
- `kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers` and the application crates (`application` and the `app-*` module crates, section 13) do no I/O: no `std::fs`, `std::process`, `std::net`, `std::env`, `std::time::SystemTime::now` or `Instant::now`. Time comes from `ClockPort`/`TimerSource`, environment from `EnvPort`, processes from `ProcessSpawnerPort`. Only adapters, `git-exec`, `git-engine`, hosts and test crates do I/O. **Lint:** each pure crate (`kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers`, the application module crates `app-*` and the facade `application`) has a `clippy.toml` whose `disallowed-methods`/`disallowed-types` list bans `std::fs`, `std::process`, `std::net`, the process-state `std::env` functions, `Instant`/`SystemTime` and `std::thread::spawn`/`sleep`. A crate-level `clippy.toml` replaces the root one, so it repeats the root settings; keep the copies identical. Test files of those crates that read golden files or run git opt out per file with `#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "...")]`, and benches read their arguments with `gitaverse_test_support::bench::args()`.
- `std::env::set_var` is `unsafe` in edition 2024, and so is forbidden. Pass environments explicitly.
- No crate in the core depends on GPUI. Only `gitaverse-desktop` does.

## 4. Naming

Rust API guidelines apply: `snake_case` functions, modules and files; `UpperCamelCase` types and traits; `SCREAMING_SNAKE_CASE` constants; conversions named `as_`/`to_`/`into_`; constructors `new`/`with_*`/`parse`; no `get_` prefix on getters. Ports end with `Port`. Fakes start with `Fake`, `InMemory` or `Scripted`. Test names are the TypeScript `it(...)` description in snake case, so the two suites can be compared.

### TypeScript to Rust map

| TypeScript | Rust |
|---|---|
| `Result<T>`, `ok(v)`, `err(e)` | `gitaverse_kernel::Result<T>` (`std::result::Result<T, AppError>`), `Ok(v)`, `Err(e)` |
| `AsyncResult<T>` | `impl Future<Output = Result<T>> + Send`, or `BoxFuture<'_, Result<T>>` in port traits |
| `Result.map`, `andThen`, `all`, `unwrapOr` | `map`, `and_then`, `collect::<Result<Vec<_>>>()`, `unwrap_or` |
| `ResultStream<T>` (async iterable + `completion`) | kernel `ResultStream<T>`: a `futures_lite::Stream<Item = T>` with `completion() -> Result<StreamSummary>` |
| `AppError.create({ code, message, details, cause, retryable })` | `AppError::new(code, message)` plus builder methods (`with_detail`, `with_cause`, `retryable`), all redacting |
| `ErrorCode` string union | `enum ErrorCode`, same variant names, serialised as the same strings |
| `Message { key, fallback, params }` | `Message { key, fallback, params }` (`&'static str` key, `Cow` fallback, ordered params) |
| `Brand<string, 'Oid'>`, `parseOid`, `unsafeOid` | newtype `Oid`, `Oid::parse(&str) -> Result<Oid>`. No unchecked constructor in the public API. Tests use `Oid::parse(..).unwrap()` |
| `Secret` brand, `redact()` | `Secret` newtype (no `Display`; `Debug` prints `Secret(***)`; `expose()` to read), `redact(&str) -> Cow<str>` |
| `AbortSignal`, `linkSignals`, `timeoutSignal`, `onAbort`, `throwIfAborted` | `CancellationToken`: `cancel()`, `cancel_with(reason)`, `is_cancelled()`, `reason()`, `cancelled().await`, `on_cancel(f) -> Release`, `check() -> Result<()>`; `child()` and `linked(&[...])` return a `LinkedToken` guard, `with_timeout(&dyn TimerSource, Duration)` a `TimeoutToken` guard (`.token()` borrows the token) |
| `CallOptions { signal, priority, timeoutMs, correlationId }` | `CallOptions { cancel, priority, timeout: Option<Duration>, correlation_id }`, `Default`, passed as the last parameter `opts: &CallOptions` |
| `Release` handles | RAII guards: `Drop` releases, the type is `#[must_use]` |
| `EventBus<M>` | `EventBus<E>` over a typed event enum; `on(f)` and `once(f)` return a `Release` guard, `emit(&event)`, `len()` |
| `Logger`, `LoggerSink`, `createLogger` | the `tracing` macros and spans (section 8); `createLogger` is the kernel `RedactingSubscriber`, `LoggerSink` the kernel `LogSink` trait, `LogRecord` the same record |
| `Metrics`, `noopMetrics` | `Metrics` trait, `NoopMetrics` |
| `Lru`, `ByteBudget`, `ByteBoundedLru`, `SingleValueCache` | same names, snake_case methods |
| `singleFlight(fn, key)` | `SingleFlight<K, T>` |
| `yieldEvery(budget, clock)` | `YieldEvery` with `tick().await` (uses `futures_lite::future::yield_now`) |
| `assertNever(x)` | exhaustive `match` with no `_` arm on our own enums |
| `invariant(cond, msg)` (throws) | returns `Err(AppError::internal(..))` (section 5) |
| `interface` record with `readonly` fields | `struct` with `pub` fields, `#[derive(Debug, Clone, PartialEq, Eq, Serialize)]` |
| `x?: T` | `Option<T>`, serialised with `skip_serializing_if = "Option::is_none"` |
| string union `'a' \| 'b'` | `enum` with `#[serde(rename_all = "camelCase")]` matching the TS strings |
| tagged union `{ kind: 'merge', ... }` | `enum` with struct variants, `#[serde(tag = "kind", rename_all = "camelCase")]` |
| `readonly T[]` | `Vec<T>` in owned records, `&[T]` in parameters, `Box<[T]>` for fixed columnar data |
| `Uint8Array`, `Uint32Array` | `Vec<u8>`/`&[u8]`, `Vec<u32>` |
| `number` | the narrowest fitting type: `i64` Unix seconds, `u32` row indices, `usize` lengths, `Duration` for timeouts |
| `Promise<T>`, `AsyncIterable<T>` | `Future<Output = T>`, `Stream<Item = T>` |
| class service with `Pick<GitEngine, 'log' \| 'refs'>` | struct holding exactly the ports it uses as `Arc<dyn LogPort>`, `Arc<dyn RefsPort>` |
| zod schema | serde derive plus a validating constructor |
| `describe`/`it` | `#[cfg(test)] mod tests` with `#[test] fn` |
| `fc.assert(fc.property(...))` | `proptest!` |
| `fc.scheduler()` interleavings | a single-threaded executor (`async-executor`'s `LocalExecutor::try_tick`) with a proptest-chosen order |
| `*.int.test.ts`, `*.e2e.test.ts` | `tests/*.rs` with `#[ignore = "real-git"]` (section 10) |
| `*.type.test.ts` | nothing: the compiler checks it (waived in `PARITY.md`) |

## 5. Errors, panics and invariants

1. **Expected failures are values.** Every fallible function returns `gitaverse_kernel::Result<T>`. There is one error type for everything that crosses a crate boundary: `AppError`, with the `ErrorCode` set of [architecture.md §10](architecture.md#10-error-model) (same names, same meaning, same retryable flags). `ErrorCode` is extended per wave, in the kernel only.
2. **One redacting constructor.** `AppError` fields are private. The constructor and every builder method pass text through `redact()`. Never build details from raw user input, raw stderr or the child environment. Details carry the redacted argv, the redacted stderr tail (at most 4 KB), the exit code, the git version and a path.
3. **`thiserror` is allowed** for crate-internal error enums (for example a parser's internal state errors). They convert into `AppError` with `From` before leaving the crate. Public functions never return a crate-specific error type.
4. **No panics in library code.** No `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!` or `unimplemented!` outside tests (**lint**). Avoid slice indexing that can go out of bounds in parsers. Use `get`, `split_first`, `chunks_exact` or iterator adapters, and return `ErrorCode::ParseError`. Integer conversions use `try_from` (pedantic cast lints are on).
5. **Broken invariants** are defects, not expected failures. Code returns `Err(AppError::internal(...))` (`ErrorCode::Internal`, no stderr, not retryable) and adds a `debug_assert!` so tests catch it. In the rare case where a panic is provably impossible and a `Result` would harm the API, use `#[expect(clippy::expect_used, reason = "<the invariant>")]` with an `expect("invariant: ...")` message.
6. **Boundaries.** As in TypeScript, the API server and the command executor convert a panic into `ErrorCode::Internal` (`futures_lite::FutureExt::catch_unwind`). The third and last boundary is the askpass bridge of `gitaverse-git-remote`: it runs the host's prompt handler inside its listener task, and a panicking handler is caught, logged (`askpass.handlerFailed`) and the prompt declined, because a listener that died on a caller defect would make every later prompt of the session fail (TS catches a throwing handler there too). In the application layer (§13), two more kinds of boundary port a TS `try/catch` that isolates a defect of someone else's code:
   - **Listener boundaries.** Where TS catches a throwing event listener or caller-supplied callback (progress listeners, banner and report listeners, `emit` wrappers around an `EventBus` whose listeners are the host's), the Rust code wraps the call in `std::panic::catch_unwind(AssertUnwindSafe(..))`, logs the TS message (`... listener threw`) and carries on. The kernel `EventBus` itself does not catch; the wrapper sits in the module that owns the event. One narrower form: the write hold of `gitaverse-app-session`'s `RepoLock` emits `RepoLockEvent::WriteEnd` from its `Drop` and catches a listener's panic only when the write body is already unwinding (a second panic during unwinding would abort the process); otherwise the listener's panic propagates, and the lock is released in both cases by an inner guard.
   - **Unit-of-work boundaries.** A scheduler, flow or pool that runs independent units of work for the host (an auto-fetch, an OAuth flow, a workspace session callback, a `map_pool` worker) catches a unit's panic with `FutureExt::catch_unwind` so that its own bookkeeping (locks, leases, timers, slots) is released. It then either turns the panic into that unit's `ErrorCode::Internal` result, logged, or re-raises it with `std::panic::resume_unwind` after cleanup.

   Each such catch has a comment naming the boundary and a test that a panicking listener or unit is contained (the TS "listener throws" case). No other code catches panics.
7. **Cancellation is an error code.** A cancelled operation returns `Err` with `ErrorCode::Cancelled`. Timeouts return `ErrorCode::Timeout`, never `Cancelled`.
8. **Streams** stop yielding on error, and `completion()` returns the error with `partial: true` when records were already yielded.
9. **Every user-facing string is a `Message`.** No string formatting of user-facing text outside `Message` params.

## 6. Types and data

- **Newtypes for branded strings.** `Oid`, `RefName`, `RepoPath`, `RepoRelativePath`, `Revspec`, `RepoId`, `Secret` and the rest are tuple structs with a private field, built only by `parse` (or `TryFrom`) that applies the same validation as the TypeScript `parse*` function. They expose `as_str()` and implement `Display` (except `Secret`), `AsRef<str>` where harmless, and `Serialize` as a plain string (`#[serde(transparent)]` or a manual impl).
- **Records** are plain data: `pub` fields, owned values, no behaviour beyond small helpers. Derive `Debug, Clone, PartialEq, Eq` where possible, and `Serialize` with `#[serde(rename_all = "camelCase")]` so they serialise to exactly the JSON shape of the TypeScript record. That is how golden `.expected.json` files are compared (section 10). Do not mark records `#[non_exhaustive]`: fakes and tests in other crates must be able to construct them.
- **Binary first.** Git output is bytes. Parsers scan `&[u8]` (with `memchr`) and decode text once, at the field, with an explicit lossy or strict UTF-8 rule matching TypeScript (`path_lossy` flags).
- **Paths:** `RepoRelativePath` uses forward slashes, never starts with `/` and has no `..` segments. `RepoPath` is native and absolute. Non-UTF-8 paths are decoded lossily with `path_lossy: true`, as in TS.
- **Time:** git dates are `i64` Unix seconds plus an offset in minutes. Timing uses `Duration` and the injected clock.
- **Collections:** prefer `Vec` and slices. Use `BTreeMap` when iteration order is observable (output, serialisation). `HashMap` is fine for internal indexes.

## 7. Secrets and redaction

- A secret is a `Secret` from the moment it enters the core (askpass answers, tokens, passwords). `Secret` has no `Display`, its `Debug` prints `Secret(***)`, and it does not implement `Serialize`. Reading it needs an explicit `expose()`.
- The git command builder refuses `Secret` values in argv and in environment extras (at the type level and at runtime). Secrets travel only on stdin or through askpass.
- `redact()` removes URL credentials (except a bare SSH login such as `ssh://git@host:7999/x`), `Authorization` headers, registered secret values and credential patterns, exactly as the TypeScript `redact` does. It has the same property tests: redaction never leaks a secret, and it is idempotent.
- Logs and errors never contain the child environment, raw argv or raw stderr. Only redacted forms reach them. The host's `RedactingSubscriber` (section 8) redacts every log record again, so a mistake at one call site cannot leak a registered secret or URL credential.

## 8. Logging

Decision: the **`tracing` facade**, not a kernel `Logger` type.

Why: `tracing` is the standard structured-logging facade in Rust. Its spans carry `repo_id` and `correlation_id` the way TS child loggers did. It costs almost nothing when no subscriber listens, and it lets the host choose sinks, which is exactly the `LoggerSink` design. Defining our own logger trait would force every crate to thread a logger object through constructors, and it would still need a bridge to the ecosystem crates, which all log through `tracing` or `log`.

Rules:

- Library crates depend on `tracing` only (`default-features = false`, features `std` and `attributes`). Hosts (`gitaverse-host`, `gitaverse-cli`, `gitaverse-desktop`) install the kernel's **`RedactingSubscriber`**, the port of TS `createLogger`: it implements `tracing::Subscriber`, merges span fields into each event (inner spans win, event fields win), redacts the message and every field with `redact` and the credential-key rules of `redact_value`, stamps the time from an optional `TimerSource`, and hands the `LogRecord` to every `LogSink`. A failing sink does not starve the others; the first error is kept for `take_sink_error()`.
- Sinks (console, JSON lines, the diagnostics ring buffer) are `LogSink` implementations in the OS adapter and hosts. A host never installs a subscriber or `tracing-subscriber` layer that writes records without going through `RedactingSubscriber`. `tracing-subscriber` is used only in tests (capture layers).
- Use structured fields: `tracing::debug!(exit_code, duration_ms, "git finished")`. Never interpolate secrets or user data into the message. Argv is logged only in its redacted form, and the child environment is never logged.
- Levels: `error` for failures converted at a boundary (logged once, there), `warn` for degraded behaviour (watcher fallback, retry), `info` for lifecycle (repository opened, git located), `debug` for per-command detail, `trace` for protocol detail. Never log per record in parsing hot paths. Use counters in `Metrics` instead.
- Spans: one span per API request and per command, with `repo_id` and `correlation_id` fields. `#[tracing::instrument(skip_all, fields(...))]` is allowed. Always use `skip_all` and list fields explicitly, so no argument (possibly a secret) is recorded by accident.
- Tests that assert on logs (for example "no env value in a log record") install a subscriber with `tracing::subscriber::with_default` in the test: a `RedactingSubscriber` with a memory `LogSink` to check what a host would write, or a raw capture layer to check what a call site emits before redaction. The shared capture helpers are in `gitaverse_testing::observability` (the `RecordingLogger` of TS); `gitaverse-git-exec` still has its own copy in `src/test_support/` (wave 1, not moved).

## 9. Async and cancellation

Per ADR-0004, decision 7:

- **Runtime-agnostic.** No tokio, no `async-std`. Use `std::future`, `futures-lite`, `async-channel`, `async-lock`, `event-listener`, `async-io` (timers, in adapters only) and `async-process` (in adapters and the test-only spawner only). Tests drive futures with `smol::block_on`, or with `async-executor` when they need interleavings.
- **No global spawning in libraries.** Library code returns futures. It does not call `smol::spawn` or create threads. A long-running component (scheduler, refresh loop, watcher hub) exposes `async fn run(&self, cancel: CancellationToken)` or a future the host spawns. GPUI hosts spawn on `cx.background_executor()`.
- **`Send` futures.** Every public future and stream is `Send`. Do not hold a `std::sync::MutexGuard` or a `RefCell` borrow across `.await`. Use `async_lock::Mutex`/`RwLock` when a lock spans an await.
- **Trait shape.** Port traits are object-safe (they live as `Arc<dyn Port>` in the `GitEngine` record, the composite engine and the fakes), so their async methods return `BoxFuture<'_, Result<T>>` (kernel alias of `Pin<Box<dyn Future<Output = T> + Send + '_>>`), and their streams return a boxed stream. Other traits use `fn f(&self) -> impl Future<Output = T> + Send`. Do not use the `async-trait` crate. Plain `async fn` is fine in inherent methods and free functions (the `async_fn_in_trait` lint stays on).
- **No blocking in futures.** No `std::thread::sleep`, blocking file I/O or blocking process waits inside a future in core crates. CPU-heavy loops call `yield_every.tick().await`. Adapters that must block use the `blocking` thread pool (the smol family) or a dedicated thread.
- **Cancellation** is the kernel `CancellationToken`, the port of `AbortSignal`:
  - Every async public method takes `opts: &CallOptions` last and honours `opts.cancel`, `opts.priority` and `opts.timeout`.
  - Check `opts.cancel.check()?` at loop boundaries and pass the token (or a child) to every callee. Await `select`-style with `futures_lite::future::or(work, cancel.cancelled())` where an operation must stop promptly.
  - Linked tokens (`CancellationToken::linked`) replace `linkSignals`. Their registrations are released on drop, so no listener leaks.
  - Per-command cancellation classes (`queued-only`, `cooperative`, `kill`) are kept as in architecture.md §12. Killing a process is the spawner's job (process group on POSIX, job or `taskkill /T` on Windows).
- **Timers and clocks** come from `ClockPort`/`TimerSource`. Never call `Instant::now()` or create timers directly in core crates, so tests can use a manual clock.
- **What `now()` means.** `TimerSource::now()` never decreases within a process and has an unspecified origin, so kernel consumers (`YieldEvery`, deadlines, graph time slicing) only subtract two readings. `ClockPort` fixes that origin to the Unix epoch: its `now()` is the wall clock, clamped by the adapter so it never decreases, and is used for timestamps. Durations measured through a `ClockPort` use `monotonic()`. `ClockPort` fakes keep both rules (`now()` is a fixed epoch plus the elapsed fake time, `monotonic()` the elapsed fake time).

## 10. Testing

ADR-0003 applies unchanged: the test layers (U, P, G, C, I, E, B, M), real git first, deterministic fixtures, no timing assertions in gating tests, observable state for undo, chunk invariance for every streaming parser, isolation and the flakiness budget. The Rust specifics:

- **Unit tests (U)** live next to the code in `#[cfg(test)] mod tests`. They never spawn processes, touch the network or read the real file system outside a `tempfile` directory.
- **Property tests (P)** use `proptest` (`proptest!`, strategies in a `strategies` test module, or in `gitaverse-testing` from wave 2). The property's name states the invariant. Commit the `proptest-regressions/` files. They replay past failures, like `FC_SEED`. `PROPTEST_CASES` raises the case count in nightly runs.
- **Golden tests (G)** read the TypeScript corpora in place. Every corpus path starts at `gitaverse_test_support::golden::golden_dir(package, area)` (or `gitaverse_test_support::ts_package_dir` for files outside `src/<area>/__golden__`, such as the graph's ASCII renderings), so the move in [rust-port-plan.md §6](../management/rust-port-plan.md#6-parity) changes one function per corpus. Corpora with the plain layout (`.input` files in `packages/<pkg>/src/<area>/__golden__/git-<version>/`, each with an `.expected.json` next to it) use `golden_cases(&dir, DEFAULT_GIT_VERSION)` and `case.assert_matches(&records)`, compared as serde JSON. Corpora with a richer layout keep a crate-local case model built on `golden_dir`, `read_json` and `assert_json_matches`: the git-parsers recorded-command corpus (`gitaverse_git_fixtures::parsers_corpus`, feature `parsers-corpus`, several inputs per case and per git version; recorded by `cargo xtask golden-record`) and the conflict-marker corpus of `gitaverse-patch` (`tests/support/corpus.rs`). The `__fixtures__/` directories of the TypeScript packages hold TypeScript helper code (arbitraries, builders, corpora defined in code), which is ported as Rust test helpers rather than read. Never copy or edit golden files while the TypeScript package exists. When it is deleted, they move into `crates/<crate>/tests/golden/` ([rust-port-plan.md §6](../management/rust-port-plan.md#6-parity)).
- **Chunk invariance:** every streaming parser test feeds every golden input through `chunks::standard_variants` and a `proptest` over `chunks::arb_cuts`, and asserts identical output.
- **Integration and end-to-end tests (I, E)** that run real git (or any real process) live in the crate's `tests/` directory and are marked `#[ignore = "real-git"]`. That exact reason string is how they are counted and selected. `cargo test` skips them, and `npm run rust:test:int` (`cargo test --workspace -- --include-ignored`) runs everything. Tests on 100k- or 1M-commit repositories additionally return early unless `GITAVERSE_TEST_LARGE=1`.
- **Isolated git environment:** every real-git test creates its own `IsolatedGitEnv` (temporary `HOME`, pinned global config, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM=1`, no inherited `GIT_*`, fixed identity, counter-based dates) and runs git only with `env.env()` (an `env_clear()` environment). Code under test receives that environment through its `EnvPort`/spawner, never through the process environment. No test uses real network services, real credentials or the developer's keychain, GPG or SSH configuration. Network tests use local bare repositories, `git daemon` or `git http-backend` on 127.0.0.1 only. `GITAVERSE_TEST_GIT` selects the git binary. `GITAVERSE_TEST_KEEP_TMP=1` keeps temporary directories.
- **Parallelism:** Cargo runs tests on threads in parallel. Tests share no global state: no `set_var`, no fixed temporary paths, no shared repositories.
- **Contract suites (C)** (from wave 2) are generic functions or macros in the crate that owns the port implementation, for example `fn refs_contract(factory: impl Fn() -> Arc<dyn RefsPort>)`, run against the real adapter, the fakes and the composite engine. Suites shared by several implementations live in `gitaverse_testing::contracts` (`read_engine_smoke`, bound to the in-memory read model and, through `gitaverse-git-engine`, to the real read engine; `credential_store`; `hosting_provider`).
- **Git versions.** Real-git tests run against `GITAVERSE_TEST_GIT` (default `git` on `PATH`). A case that needs a newer git than the oldest supported one (2.39) checks the installed version (`gitaverse_git_fixtures::git_satisfies`) and asserts the engine's `Unsupported` answer on older git instead of skipping silently.
- **Benchmarks (B)** are not part of `cargo test`. They are `[[bench]]` targets with `harness = false` in the crate they measure, built on `gitaverse_test_support::bench` (`Bench`, `selected`, `args`, `resident_bytes`): each benchmark prints one `gitaverse-bench {json}` protocol line with its median and its target, and `cargo xtask bench` runs them, fails on a missed target and compares with a saved baseline. Time budgets that TypeScript tests asserted (for example 10k refs in 1 s, a 10k-commit fixture in 10 s) are bench targets in Rust, because gating tests make no timing assertions. Real-git benches build their repositories with `gitaverse-git-fixtures` (large ones cached under `.cache/repos/`).
- **Coverage** uses `cargo llvm-cov` and **mutation testing** uses `cargo-mutants`, with the ADR-0003 thresholds per crate group. Line coverage is measured once over the whole workspace with the real-git tests (`cargo llvm-cov --workspace --no-report -- --include-ignored`, the counterpart of the merged TS run) and gated per crate with `cargo llvm-cov report -p <crate> --fail-under-lines <n>`: 95% for kernel, domain, patch, graph, ports and git-parsers; 85% for git-exec and the engine crates (git-read, git-write, git-remote, git-rewrite, git-blame); test crates and tools are not gated. Test-only modules are excluded like `*.test.ts` and `__fixtures__` in TypeScript: `tests.rs`, `*_tests.rs`, `props.rs`, `fixtures`, `test_*.rs`, `test_support/`, `compile_checks.rs` and the ports `engine/stub.rs` (the exact regex is in `.github/workflows/check.yml`). Name new test-only modules so they match. Branch coverage needs a nightly toolchain and is not gated yet.
- **Parity:** each crate keeps a `PARITY.md` (rust-port-plan.md §6).

## 11. Commands

Run from the repository root, with the pinned toolchain on `PATH`:

| Command | Purpose |
|---|---|
| `cargo build --workspace` | Build every crate |
| `cargo fmt -p gitaverse-<name>` | Format one crate (porters never run `cargo fmt --all`) |
| `cargo clippy -p gitaverse-<name> --all-targets -- -D warnings` | Lint one crate |
| `cargo test -p gitaverse-<name>` | Unit, property and golden tests of one crate |
| `cargo test -p gitaverse-<name> -- --include-ignored` | The same, plus its real-git tests |
| `cargo test -p gitaverse-<name> -- --ignored` | Only its real-git tests |
| `npm run rust:check` | `cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (CI gate) |
| `npm run rust:test:int` | `cargo test --workspace -- --include-ignored` (everything, including real-git tests) |
| `PROPTEST_CASES=10000 cargo test -p <crate>` | Nightly-strength property runs |
| `GITAVERSE_TEST_GIT=/opt/git-2.39/bin/git npm run rust:test:int` | Run the real-git suites with another git |
| `cargo xtask check-crate-graph [--strict]` | Every crate's dependencies (`cargo metadata`, dev-dependencies and the resolved graph included) against [rust-port-plan.md §3](../management/rust-port-plan.md#3-crate-dependency-graph); `--strict` (CI) also fails on third-party dependencies the table does not list |
| `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` | Lints the Windows code paths from Linux (also `aarch64-apple-darwin`; CI job `rust-cross`); needs `rustup target add` |
| `cargo xtask check-traceability [--strict]` | Features up to `--max-version` (default 0.6) have an owner row in the implementation plan; `--strict` fails on gaps |
| `cargo xtask golden-record [--git <binary>] [--out <dir>]` | Re-records the golden corpora with that git: the git-parsers corpus, and the `*golden*` test targets with `GOLDEN_RECORD=1` (in place only). Review the diff before committing |
| `cargo xtask bench [-p <crate>] [--baseline <file>]` | Runs the bench targets (`harness = false`). A bench prints one `gitaverse-bench {json}` line per benchmark (the harness and format are in `gitaverse_test_support::bench`); the runner fails on a missed target or a regression |

## 12. Documentation and comments

- Every public item has a doc comment (**lint** `missing_docs`): one sentence of purpose, then invariants, an `# Errors` section that lists the `ErrorCode`s returned (**lint** `missing_errors_doc`) and cancellation behaviour where relevant. Library code has no `# Panics` sections, because it does not panic.
- The crate-level doc in `lib.rs` names the TypeScript source it ports.
- Comments explain why, not what. Reference git versions where behaviour depends on them (`// %(ahead-behind:) needs git 2.41`).
- `TODO` and `FIXME` carry an issue reference (`TODO(#123)`).
- Commits follow [coding-standards.md §10](coding-standards.md#10-commits-branches-and-pull-requests), with the crate short name as the scope: `feat(kernel): cancellation token`, `test(git-parsers): status v2 goldens`.

## 13. Application layer

Rules for the wave 4 crates: the module crates `gitaverse-app-<module>` (one per directory of `packages/application/src`), the facade `gitaverse-application` and the test crate `gitaverse-application-testing`. The behaviour is that of [architecture.md](architecture.md) §8 (write pipeline), §9 (locks, generations, caches, refresh) and §13 (undo); this section says how it maps to Rust. Every porter of a module crate follows it, so the crates fit together without a second pass.

### 13.1 Crates and boundaries

- **One crate per TS module directory.** Its normal dependencies are the module crates its TS production code imports (`../<module>/index.js`), as listed in [rust-port-plan.md §3](../management/rust-port-plan.md#3-crate-dependency-graph). The facade re-exports each module crate as a module named after its directory and its root items at the facade root, like `packages/application/src/index.ts`. Root item names must therefore stay unique across the module crates, as `export *` requires in TypeScript.
- **Only root items cross a crate boundary.** A module crate uses the root items of the module crates below it (the TS barrel, `index.ts`, under Rust names). When a dependant needs an item outside the TS barrel (a TS deep import such as `commands/internal/support.ts`), the lower crate makes it a `pub` root item whose doc comment says "Outside the TS barrel; needed by `<crate>`", and lists it in the "Items other crates need beyond the TS barrel" section of its `lib.rs`. Today these are `gitaverse_app_commands::command_engine` and `gitaverse_app_queries::sha256_hex`, both for `gitaverse-application-testing`, and one module: `gitaverse_app_commands::undo_support` (the compare-and-swap helpers of the default undo, the refs blob codec, the repository identity and the journal schema, TS `commands/internal/state.ts` and `journal-schema.ts`), for `gitaverse-app-rewrite`'s undo tests and the crate's own integration tests. It is a module rather than root items so that its generic names (`transition`, `read_refs`, `JournalLine`) stay out of the facade root. Never copy such an item into the dependant.
- **No I/O.** The module crates and the facade are pure crates (§3, with a `clippy.toml`): files, documents, time, environment, processes and git go through the ports (`FileSystemPort`, `DocumentStorePort`, `ClockPort`, `EnvPort`, `ProcessSpawnerPort`, `PtyPort` and the `GitEngine` ports). The TS `ports.ts` files of the modules (structural copies of engine, hosting, credential and launcher ports) are already in `gitaverse-ports` (port consolidation, rust-port-plan.md §3); a port that is missing or does not fit is a `gitaverse-ports` change requested from the orchestrator, never a trait declared in a module crate. Module crates never depend on `git-engine`, `git-exec` or an adapter, except as dev-dependencies of their tests.
- **Test fixtures.** A TS `<module>/__fixtures__` file imported by another module's tests (`commands`, `queries`, `local`, `remote`; see each crate's `PARITY.md`, "Fixtures") is ported into `gitaverse_application_testing::<module>`, behind the feature of that name, by the porter of that module, who edits only that file of the test crate. Fixtures that only the module's own tests use go into its `tests/support/` (or a `#[cfg(test)]` module).
- **The dev-dependency cycle.** Module crates list `gitaverse-application-testing` as a dev-dependency, and it depends on them. Cargo allows that, but the module crate it links is a different compilation from the crate's own unit-test build, so its types do not match `crate::` types. Tests that use `gitaverse-application-testing` are therefore integration tests (`tests/*.rs`), never `#[cfg(test)]` modules in `src/`. `gitaverse-app-session` and `gitaverse-app-appstate` do not use it (their TS tests do not import `@gitaverse/application-testing`).
- **Real git.** Tests reach real git through `gitaverse-application-testing` (`real_git_engine_factory`, `open_local_stack`, `real_remote_engine`) or the dev-dependencies `gitaverse-git-engine`, `gitaverse-adapter-os` and `gitaverse-git-fixtures`, and are marked `#[ignore = "real-git"]` (§10).
- **Coverage.** The ADR-0003 gate for the application group is 90% lines per module crate, measured as in §10.

### 13.2 Shared state and events

- **Services are `Send + Sync`** and shared as `Arc<Service>`. A TS class with private mutable fields becomes a struct whose mutable state sits behind a `std::sync::Mutex` when no critical section spans an `.await` (recover from poisoning with `lock().unwrap_or_else(PoisonError::into_inner)`, never `unwrap`), or behind `async_lock::{Mutex, RwLock, Semaphore}` when one does.
- **The TS event loop gave atomicity for free.** Whatever TS did synchronously between two `await`s (check a map, then insert; bump a generation, then invalidate) happens inside one critical section in Rust. No lock is held while awaiting a port or a handler, while emitting an event, or while calling a callback or closure supplied by the caller: listeners may call back into the same service.
- **Events** are one enum per bus (`RepoEvent`, `RepoLockEvent`, `OpEvent`, ...) on the kernel `EventBus<E>`. Each variant's doc names the TS event (`repo.changed`), and a `name()` method returns it. Events are emitted after the state change is visible and after internal locks are released, in the TS order. `on`/`once` return a `Release` guard; a subscriber keeps its guards and dropping it unsubscribes. A TS `dispose()` becomes `Drop` plus an explicit `dispose()` where TS's disposal is awaited or observable (sessions, registries, pools).
- **Long-running work never spawns** (§9). Timers come from `ClockPort`/`TimerSource` (`set_timeout`, `set_interval`, each returning a `Release`). A component that must run async work on a timer or an event (refresh scheduler, auto-fetch, commit-graph maintenance, workspace pools, watcher fan-out) exposes `async fn run(&self, cancel: CancellationToken)` (or a future) that the host spawns; timer callbacks only feed it through an `async-channel` or an `event-listener` notification. Tests drive it with `smol::block_on` or `smol::LocalExecutor::try_tick` and `gitaverse_testing::FakeClock`.
- **Interleavings.** TS `fc.scheduler()` properties (lock, cache and refresh races) become proptest properties over a `smol::LocalExecutor` whose task polling order is chosen by the strategy (§4). These properties are part of the wave 4 gate.

### 13.3 Sessions: lock, generations, caches, refresh

- **`RepoLock`** keeps the TS contract (architecture.md §9.1): writer priority, snapshot reads that hold the lock only while resolving refs, working-tree reads that are preempted when a writer queues. The public API is closure-scoped, as in TS: `snapshot_read(|cancel| fut, opts)`, `worktree_read(|cancel| fut, opts)` and `write(|cancel| fut, &RepoWriteOptions)`, where `cancel` is a child `CancellationToken` of `opts.cancel` that the lock also cancels to preempt a working-tree read. Inside, each hold is an RAII guard (`#[must_use]`), so a future dropped at any `.await` (the caller cancelled) releases the lock, wakes the next waiter in the TS order and emits `RepoLockEvent::WriteEnd` exactly once, like the TS `finally`. Build it on `event-listener`, `async-lock`, or a short-held `std::sync::Mutex` over the state with its own waker map (what `gitaverse-app-session` does: no lock is held across an `.await`), never on `std::sync::Condvar`. `RepoLockState` and the lock-hold-time metric stay as in TS.
- **Generations and caches.** Each session has one generation clock over `gitaverse_domain::Generations`. Cached reads use the kernel types: `SingleValueCache` keyed by `ChangeArea` for refs, status and operation state (record the generations before the read, store with `set_if_unchanged` after it, retry once, as TS), `Lru` for commit details, `ByteBoundedLru` for diffs and blobs on the one global `ByteBudget` that the `ResourceGovernor` slices per session, and `SingleFlight` for status and refs (one git process per generation, cancelled only when every subscriber has cancelled). Invalidation is per area.
- **Refresh** is driven by `RepoLockEvent`s and the watcher hub: events that arrive during a write are buffered and coalesced, never dropped; on `WriteEnd` the handler's `touches` plus the buffered areas are refreshed; our own late echoes are recognised by fingerprints read through `FileSystemPort`, not by timers; the debounce is the TS formula on `ClockPort`.

### 13.4 Commands and undo entries

- **Handlers are typed and registered erased.** The commands crate defines a `CommandHandler` trait whose associated types are the parameters and the result value (`Serialize + DeserializeOwned + Send + Sync`), with the TS members under Rust names: the command type string, category, `undoable`, cancellation class, `allow_during_operation`, `describe`, `touches`, `refs_touched`, `discards_worktree`, `discards_ignored`, a validation step (the zod `schema`, see 13.5), `preconditions`, `execute` and optional `undo`/`redo`. The `CommandRegistry` stores them as `Arc<dyn ...>` behind an object-safe wrapper keyed by the TS type string (`"branch.create"`). The set of types is open: the modules above `commands` register their own (`fetch`, `push`, ...), as TS does. Parameters and results cross the erased boundary as `serde_json::Value`, which is also what the journal stores. The commands porter fixes the exact names; the other module porters write their handlers against them.
- **Handlers never write undo state.** A handler does not append to the journal, move `refs/gitaverse/undo` or call `UndoJournal`. It reports what undo needs through its declarations: `undoable`, `touches`, `refs_touched` (names, `Head` or `All`) and `discards_worktree`/`discards_ignored` (what the backup must capture). The `CommandExecutor` runs the TS pipeline in its fixed order (architecture.md §8): validate, take the write lock, re-check preconditions inside it, take the snapshot, execute, append the journal entry durably (`DocumentStorePort::append_line`), then refresh, then emit events. The entry is written before the refresh, so a refresh failure cannot lose it. The executor returns `CommandResult { op_id, value, warnings, journal_entry_id }`; `journal_entry_id` is `Some` exactly when the command was journaled.
- **Custom undo and redo** (`undo`/`redo` on the handler) receive the snapshot and the deserialized result, do their own compare-and-swap (`RefUpdatePort::update` with the expected old value), return `ErrorCode::UndoConflict` when the repository moved, and never force. The default undo restores the snapshot with compare-and-swap. Because the journal replays results from JSON, a handler's result type must survive a JSON round trip unchanged; each handler has a test for it.
- **Multi-step operations** (pull, rebase flows, compound integration commands) run their steps through the executor's `run_step`/`StepRunner`, so every step takes the same lock, emits the same events and refreshes, as in TS.
- **Guarantees.** Every handler has its row in the undo guarantees table (`undo_guarantees`, TS `undoGuarantees`) and its run, undo and redo test against `observable_state` (the wave 4 gate). A panic inside a handler is turned into `ErrorCode::Internal` at the executor boundary (§5.6).

### 13.5 Persisted documents: from zod to serde

Persisted data is app state (`appstate`, `settings`, `workspaces`, `integrations` accounts and trackers, ...) stored through `DocumentStorePort` as JSON documents, and line logs such as the undo journal. The Rust build reads and writes exactly what the TS build writes (document names, keys, version numbers, `null` versus absent), so both can run against the same app-data directory during the side-by-side period.

- **Types.** Each document and each journal line is a serde type: `#[serde(rename_all = "camelCase")]`, `z.enum` as an enum with the TS strings, `z.discriminatedUnion('kind', ...)` as `#[serde(tag = "kind")]`, `.optional()` as `Option<T>` with `default` and `skip_serializing_if = "Option::is_none"`, `.nullable()` as `Option<T>` serialised as `null` (no `skip_serializing_if`), `.optional().nullable()` with a local `deserialize_with` helper that keeps absent and `null` apart, `.default(v)` as `#[serde(default = "...")]`, `z.unknown()` as `serde_json::Value`. zod objects strip unknown keys, so do not add `deny_unknown_fields` unless the TS schema is `.strict()`; `.passthrough()` keeps them in a `#[serde(flatten)] extra: serde_json::Map<String, Value>`. Integers use integer types (`.int()`, counts, millisecond timestamps as `u64`).
- **Explicit versions.** Each document type has a `pub const` current version equal to TS (`CURRENT_SCHEMA_VERSION`, `JOURNAL_SCHEMA_VERSION`, ...) and its version field (`schemaVersion` for documents, `v` for journal lines) as a typed field. A document without a version field is version 0, as in TS.
- **Migrations** are numbered, pure steps on `serde_json::Value` (old shapes do not fit the current types): a `&'static [Migration]` table (or `match` on the version) where each step upgrades one document kind from version `n` to `n + 1` and returns `Result<Value>`. Reading is: parse JSON, read the version from the raw value, refuse a newer version with the TS error code (`Unsupported` for app state, `ParseError` for the journal) and never overwrite it, apply the steps in order, then `serde_json::from_value` into the current type, then validate. A released step is never edited; a format change is a new step and a version bump, in step with TS while both exist.
- **Validation** that zod expressed beyond structure (`.min(1)`, ranges, `.int()`, regexes, `.refine`) is a `validate()` (or `TryFrom`) step after deserialisation, with the TS error code and message key: `InvalidArgument` for command parameters and service inputs (before any lock is taken), `ParseError` for stored documents. What happens to an invalid stored document is the TS behaviour (journal lines are dropped and reported; an app-state document falls back to its defaults or fails, as each TS service does).
- **Writes** always use the current version and go through `DocumentStorePort::write` with the expected stored version (compare-and-set); a `Stale` answer re-reads, re-applies the change and retries as TS does. Line logs append one line per record with `append_line`.
- **Tests.** Migration chains, validation rules, error codes and the newer-version refusal are ported tests. Each document type also gets a round-trip test against the JSON a TS test writes (inline in the test). TS tests that only check that zod rejects a wrong shape that serde rejects structurally may be waived (§6), naming that reason.

### 13.6 Naming

- Crates are `gitaverse-app-<module>` with the TS directory name; the crate doc names the TS module (`M-18`) and its TS directory (§12).
- TS classes keep their names (`RepositorySession`, `CommandExecutor`, `UndoJournal`, `SettingsService`). `createXServices(deps)` becomes `create_x_services(deps)` returning the same struct of services; a `XDeps` interface becomes a `XDeps` struct whose engine members are the `Arc<dyn Port>` fields the service uses (§4, `Pick<GitEngine, ...>`).
- Strings that are stored, sent or matched outside the crate are byte-identical to TS: command type strings (`branch.create`), event names, message keys, metric names, document and line-log names (`integrations/accounts`), internal ref names (`refs/gitaverse/undo`) and setting keys.
- Errors use the kernel `ErrorCode` set only (§5); a module never defines its own public error type.
- Test names are the TS descriptions in snake case (§4), so the `PARITY.md` rows can be checked side by side.
