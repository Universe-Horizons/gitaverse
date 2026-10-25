# Rust port plan

How the TypeScript code base moves to Rust, crate by crate, per [ADR-0004](decisions/0004-rust-and-gpui.md). This page maps every TypeScript package to its Rust crate and sets the crate dependency graph, the waves, how parity is measured and when a TypeScript package may be deleted. The rules for writing the Rust code are in [rust-coding-standards.md](../documentation/rust-coding-standards.md). Last updated: 2026-10-25 (wave 1 integrated, see [Wave 1 status](#wave-1-status)).

## 1. Principles

- **Side by side until parity.** The TypeScript packages under `packages/` and `apps/desktop` stay in place, untouched, and keep passing their tests while the Rust crates are built. Nothing under `packages/` or `apps/` changes during a port, except bug fixes, and each of those also gets a Rust test.
- **Port, do not redesign.** Each crate implements the same behaviour, error codes and invariants as its TypeScript source ([architecture.md](../documentation/architecture.md), ADR-0002, the ADR-0002 env amendment). Changes are limited to what Rust idioms require (see the naming map in the coding standards). Any behaviour change needs an ADR or an entry in the crate's `PARITY.md`.
- **Same tests, same corpora.** Every TypeScript test case is ported or explicitly waived (section 6). Golden corpora are read in place from `packages/**/__golden__/` until the TypeScript package is deleted.
- **Git CLI only.** No `git2` or `gix`. The runner and parsers are ported.
- **One crate per directory, one owner per crate.** A porting agent edits only `crates/gitaverse-<name>/`. Root files (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, the npm scripts) and this plan are changed by the orchestrator at the integration step. A crate that needs a new third-party dependency declares it in its own `Cargo.toml` with an exact version, and the orchestrator moves it into `[workspace.dependencies]` at integration.

## 2. Crate map

All crates live in `crates/gitaverse-<name>/` and are named `gitaverse-<name>`. Layers are those of [architecture.md §3](../documentation/architecture.md#3-layering). Test counts are the `it(...)`/`test(...)` call sites in the TypeScript source on 2026-10-25. They are the parity baseline, recounted exactly by each porter (section 6). For the wave-1 rows the table shows the porters' recounts: the first count only matched calls at the start of a line and missed multi-line `it.each` tables. The number of cases (every `it.each` row counted) is in each crate's `PARITY.md` and in the [Wave 1 status](#wave-1-status) table.

| TypeScript source | TS tests | Rust crate | Layer | Wave | Notes |
|---|---|---|---|---|---|
| `packages/kernel` | 226 | `gitaverse-kernel` | L0 | 1 | `Release` handles become RAII guards. `AbortSignal` and the signal helpers become `CancellationToken`. `Logger` becomes the `tracing` facade; `createLogger` and `LoggerSink` become the kernel `RedactingSubscriber` and `LogSink`, which hosts install so every record is redacted (sinks move to adapters and hosts) |
| `packages/domain/src/model` | 188 (model and text) | `gitaverse-domain` | L1 | 1 | Branded strings become newtypes. Records become plain structs with `serde::Serialize` |
| `packages/domain/src/text` | (above) | `gitaverse-domain` (module `text`) | L1 | 1 | Encoding, EOL, MIME sniffing, Myers, word and intraline diff |
| `packages/domain/src/patch` | 204 (patch and conflicts) | `gitaverse-patch` | L1 | 1 | Oracle tests against real `git apply` |
| `packages/domain/src/conflicts` | (above) | `gitaverse-patch` (module `conflicts`) | L1 | 1 | Oracle tests against real `git merge-file` |
| `packages/domain/src/graph` | 140 | `gitaverse-graph` | L1 | 1 | Typed arrays become `Vec<u32>`, `Vec<u8>` and `Box<[u8]>`. ASCII goldens in `domain/src/graph/__golden__` |
| `packages/ports` | 42 | `gitaverse-ports` | L2 | 1 | Traits only. Type-level tests become compile checks |
| `packages/git-cli-parsers` | 247 | `gitaverse-git-parsers` | L4 (pure) | 1 | No I/O. Golden corpora under `src/*/__golden__/git-2.43.0` |
| `packages/git-cli-exec` | 241 | `gitaverse-git-exec` | L4 | 1 | Spawns only through `ProcessSpawnerPort`. The test-only real spawner is ported into its tests, as in TS (`__fixtures__/real-spawner.ts`) |
| `packages/git-fixtures` (subset) and `packages/testing` (golden, chunk helpers) | (part of below) | `gitaverse-test-support` | test | 1 | Created by the scaffold: isolated git env, fixture dates, a sync git runner, golden-file access, chunking helpers. No workspace dependencies |
| `packages/git-fixtures` | 209 | `gitaverse-git-fixtures` | test | 2 | `RepoFixture` builder, scenarios, `observable_state`, large-repo generator (`fast-import`), hooks, external-process helpers. Built on `gitaverse-test-support` |
| `packages/testing` | 348 | `gitaverse-testing` | test | 2 | Fakes for the OS ports, `ControllableProcessSpawner`, `FakeClock`, `InMemoryReadModel`, scripted ports, contract harness, proptest strategies, `eventually` |
| `packages/git-cli-engine` | 748 | `gitaverse-git-engine` | L4 | 2 | `read`, `write`, `remote`, `rewrite` and `blame` modules, each with its contract suites |
| `packages/tooling` | 5 | `gitaverse-xtask` | tool | 2 | `cargo xtask golden-record`, `check-traceability`, and a crate-graph check (from `cargo metadata`) that replaces dependency-cruiser and `package-graph.json`. `typecheck-dir` and the custom ESLint rules have no Rust counterpart (clippy and the compiler cover them) |
| `packages/adapter-node` | 214 | `gitaverse-adapter-os` | L4 | 3 | Spawner on `async-process` (process groups, kill tree), file system, two-level watcher on `notify`, clock on `async-io`, env, JSON document store, HTTP client (runtime-agnostic, chosen in wave 3), `tracing` sinks including the diagnostics ring buffer |
| `packages/adapter-gpg` | 86 | `gitaverse-adapter-gpg` | L4 | 3 | `gpg --with-colons` over `ProcessSpawnerPort` |
| `packages/adapter-credentials` | 175 | `gitaverse-adapter-credentials` | L4 | 3 | `git credential` helpers. An OS-keychain store (`keyring` crate) is new scope, not parity |
| `packages/adapter-pty` | 43 | `gitaverse-adapter-pty` | L4 | 3 | `portable-pty` instead of node-pty |
| `packages/adapter-git-bundled` | 20 | `gitaverse-adapter-git-bundled` | L4 | 3 | Bundled-git locator strategy |
| `packages/adapter-hosting-github` | 196 | `gitaverse-adapter-hosting-github` | L4 | 3 | Over `HttpClientPort`. Tests use recorded fixtures and a fake HTTP client, never a live endpoint |
| `packages/adapter-hosting-gitlab` | 176 | `gitaverse-adapter-hosting-gitlab` | L4 | 3 | As above |
| `packages/adapter-hosting-bitbucket-cloud` | 137 | `gitaverse-adapter-hosting-bitbucket-cloud` | L4 | 3 | As above |
| `packages/adapter-hosting-bitbucket-dc` | 145 | `gitaverse-adapter-hosting-bitbucket-dc` | L4 | 3 | As above |
| `packages/adapter-hosting-azure` | 271 | `gitaverse-adapter-hosting-azure` | L4 | 3 | As above |
| `packages/adapter-hosting-gitea` | 218 | `gitaverse-adapter-hosting-gitea` | L4 | 3 | As above |
| `packages/application` | 2,521 | `gitaverse-application` | L3 | 4 | One crate, one module per TS directory (`session`, `queries`, `commands`, `local`, `signing`, `appstate`, `remote`, `rewrite`, `integrations`, `search`, `settings`, `terminal`, `workspaces`, `files`, `maintenance`), each owned by one agent. zod persisted-document schemas become serde types with explicit versions and migrations |
| `packages/application-testing` | 71 | `gitaverse-application-testing` | test | 4 | Scenario DSL, `create_test_session`, `real_git_engine_factory`, `open_local_stack` |
| `packages/api` | 178 | `gitaverse-api` | L5 | 5 | Method registry, DTOs (serde instead of zod), events, `ApiServer` and `ApiClient`. The in-process transport passes typed values without serialisation. `MessagePortTransport` is dropped (Electron only). A stdio JSON-RPC transport comes later, for MCP and a companion CLI |
| `packages/api-local` | 119 | `gitaverse-api-local` | L5 | 5 | Method group |
| `packages/api-remote` | 148 | `gitaverse-api-remote` | L5 | 5 | Method group |
| `packages/api-rewrite` | 108 | `gitaverse-api-rewrite` | L5 | 5 | Method group |
| `packages/api-hosting` | 138 | `gitaverse-api-hosting` | L5 | 5 | Method group |
| `packages/api-productivity` | 181 | `gitaverse-api-productivity` | L5 | 5 | Method group |
| `packages/host-node` (except `src/cli`) | 202 (with the CLI) | `gitaverse-host` | L6 | 5 | `create_core()` composition root, feature wiring, maintenance and diagnostics methods, graceful shutdown |
| `packages/host-node/src/cli` | (above) | `gitaverse-cli` | L6 | 5 | Binary `gitaverse-core` on `clap` (replaces commander) |
| `apps/desktop/src/{model,state,data}` | 146 | `gitaverse-ui-model` | UI | 6 | UI-agnostic view-models: store, keyboard maps, graph, diff, merge and rebase models, fuzzy finder, demo data. No GPUI dependency. Tested without a window |
| `apps/desktop/src/{components,styles}`, `App.tsx`, `main.tsx`, `electron/`, `shared/` | 67 | `gitaverse-desktop` | UI | 6 | The GPUI binary, on GPUI and GPUI Kit pinned to a git revision. Electron main, preload and bridge are replaced by in-process calls to `gitaverse-host`; the logic of `electron/repo` (repository service, layout) moves to `gitaverse-ui-model` or the host. CSS tokens become a Rust theme. Terminal view on `alacritty_terminal`. Packaging with cargo-packager |

Dropped, with no crate: `adapter-gix` (M-51, deferred in TS, out of scope by ADR-0004), `MessagePortTransport`, the Electron security layer (sandbox, CSP, IPC allowlist, fuses) and `vitest`/ESLint/Prettier/Stryker configuration (replaced by `cargo test`, clippy, rustfmt and `cargo-mutants`).

## 3. Crate dependency graph

Dependencies point downwards only, as in [architecture.md §4](../documentation/architecture.md#4-package-map-and-dependency-rules). Cargo rejects cycles. The `gitaverse-xtask` crate-graph check (wave 2) enforces the table below. Until then the reviewer checks it against each `Cargo.toml`.

```mermaid
graph TD
  kernel[gitaverse-kernel] --> domain[gitaverse-domain]
  kernel --> patch[gitaverse-patch]
  domain --> patch
  kernel --> graph[gitaverse-graph]
  domain --> graph
  graph --> ports[gitaverse-ports]
  domain --> ports
  graph --> parsers[gitaverse-git-parsers]
  domain --> parsers
  ports --> exec[gitaverse-git-exec]
  parsers --> engine[gitaverse-git-engine]
  exec --> engine
  ports --> adapters[gitaverse-adapter-*]
  exec --> bundled[gitaverse-adapter-git-bundled]
  ports --> application[gitaverse-application]
  patch --> application
  application --> api[gitaverse-api]
  api --> apiGroups[gitaverse-api-*]
  apiGroups --> host[gitaverse-host]
  engine --> host
  adapters --> host
  host --> cli[gitaverse-cli]
  api --> uimodel[gitaverse-ui-model]
  uimodel --> desktop[gitaverse-desktop]
  host --> desktop
```

| Crate | Wave | May depend on (workspace) | Key third-party dependencies |
|---|---|---|---|
| `gitaverse-kernel` | 1 | none | serde, futures-lite, event-listener, tracing (`RedactingSubscriber` implements `tracing::Subscriber`; no tracing-subscriber) |
| `gitaverse-domain` | 1 | kernel | serde, memchr, unicode-normalization, unicode-properties |
| `gitaverse-patch` | 1 | kernel, domain | serde, memchr |
| `gitaverse-graph` | 1 | kernel, domain | serde |
| `gitaverse-ports` | 1 | kernel, domain, graph | serde, serde_json, futures-lite |
| `gitaverse-git-parsers` | 1 | kernel, domain, graph | memchr, serde |
| `gitaverse-git-exec` | 1 | kernel, domain, ports | futures-lite, async-lock, serde, tracing, regex (dev: async-channel, async-process, tracing-subscriber, rustix on Unix) |
| `gitaverse-test-support` | 1 | none | proptest, serde, serde_json, tempfile |
| `gitaverse-git-fixtures` | 2 | kernel, domain, test-support | tempfile |
| `gitaverse-testing` | 2 | kernel, domain, graph, ports, test-support | proptest |
| `gitaverse-git-engine` | 2 | kernel, domain, graph, ports, git-parsers, git-exec | futures-lite, async-channel |
| `gitaverse-xtask` | 2 | none (reads `cargo metadata`) | serde_json |
| `gitaverse-adapter-os` | 3 | kernel, ports | async-process, async-io, notify, an HTTP client. Log sinks are kernel `LogSink` implementations |
| `gitaverse-adapter-gpg`, `-credentials` | 3 | kernel, domain, ports | |
| `gitaverse-adapter-pty` | 3 | kernel, ports | portable-pty |
| `gitaverse-adapter-git-bundled` | 3 | kernel, ports, git-exec | |
| `gitaverse-adapter-hosting-*` | 3 | kernel, domain, ports | serde_json |
| `gitaverse-application` | 4 | kernel, domain, patch, graph, ports | serde, serde_json, async-lock, async-channel |
| `gitaverse-application-testing` | 4 | application, ports, domain, kernel, git-engine, git-exec, adapter-os, testing, git-fixtures | |
| `gitaverse-api` | 5 | kernel, domain, patch, graph, ports, application | serde, serde_json |
| `gitaverse-api-*` | 5 | as `api`, plus `api` | serde |
| `gitaverse-host` | 5 | every production crate | none for logging: installs the kernel `RedactingSubscriber` with the adapter's sinks |
| `gitaverse-cli` | 5 | host, api | clap |
| `gitaverse-ui-model` | 6 | kernel, domain, graph, api (client types) | none from GPUI |
| `gitaverse-desktop` | 6 | ui-model, host, api | gpui, gpui-component (git revision pins), alacritty_terminal |

Rules:

- Test crates (`test-support`, `git-fixtures`, `testing`, `application-testing`) appear only in `[dev-dependencies]` of production crates.
- `gitaverse-test-support` depends on no workspace crate, so every crate, the kernel included, can use it without a cycle.
- `kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers` and `application` do no I/O and spawn nothing. Only adapters, `git-exec`, `git-engine`, hosts and test crates touch processes, files or the network. The xtask graph check enforces the dependency side (no `async-process`, `async-io` or `notify` in those crates). Review and a `clippy.toml` `disallowed-methods` list per crate (wave 2) cover `std::fs`, `std::process` and `std::env`.
- Adapters never depend on `application`, `api` or hosts. No core crate depends on GPUI.
- Port consolidation: in Round 2, some port interfaces live with their first implementer (`RemotePort` and the rewrite ports in `git-cli-engine`, `CredentialStorePort` in `adapter-credentials`, `PtyPort` in `adapter-pty`, `HostingProviderPort` in `application`). In Rust they all move into `gitaverse-ports`. That move is the first step of wave 2, done by the orchestrator before the engine and adapter ports start, so no crate declares a port of its own.

## 4. Test support

The foundation crates need a few helpers from `packages/git-fixtures` and `packages/testing`. The scaffold created `gitaverse-test-support` for them (dev-dependency only):

- `git_env::IsolatedGitEnv`: temporary `HOME`, the pinned global config of `makeIsolatedGitEnv`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL`, no inherited `GIT_*` variables, counter-based `GIT_AUTHOR_DATE`/`GIT_COMMITTER_DATE`, `GITAVERSE_TEST_GIT` and `GITAVERSE_TEST_KEEP_TMP`. It also has a small synchronous runner (`run`, `run_ok`, `init_repo`, `commit_files`) for building fixtures.
- `golden`: `golden_dir(package, area)`, `golden_cases(dir, version)`, `GoldenCase::assert_matches(&output)` (compares serde JSON with `.expected.json`).
- `chunks`: `split_at_cuts`, `byte_by_byte`, `standard_variants` and the `arb_cuts` proptest strategy for chunk-invariance properties.

Rules: a wave-1 crate that needs more test helpers writes them in its own `tests/common/` or `src/**/tests.rs`. It does not add them to `gitaverse-test-support`. Anything worth sharing is proposed in the crate's `PARITY.md` under "Shared helpers", and the orchestrator moves it into `gitaverse-test-support` (or, from wave 2, `gitaverse-testing`/`gitaverse-git-fixtures`) at integration.

## 5. Waves

A wave starts when every crate it depends on is integrated. Inside a wave, crates are ported in parallel by different agents, each owning one crate directory. The orchestrator integrates at the end of each wave: workspace dependencies, `Cargo.lock`, this plan's status table, and the gate.

### Wave 1: foundation (this run)

| Crate | Directory | TS source | Depends on | Scope notes |
|---|---|---|---|---|
| `gitaverse-kernel` | `crates/gitaverse-kernel` | `packages/kernel/src` | none | `AppError`/`ErrorCode`/`Message`, `Result` helpers, `ResultStream`, `Secret` + `redact`, `CancellationToken`, `CallOptions`, `Priority`, `EventBus`, `Lru`, `ByteBudget`, `ByteBoundedLru`, `SingleValueCache`, `single_flight`, `yield_every`, `Metrics`, `TimerSource`, `BoxFuture`, `invariant`, `RedactingSubscriber` and `LogSink` (the port of `createLogger`). Port `__fixtures__/manual-clock.ts` as a test helper |
| `gitaverse-domain` | `crates/gitaverse-domain` | `packages/domain/src/{model,text}` | kernel | Newtypes with `parse_*`, records, trailers, `text` codecs. `refname-vs-git.int.test.ts` becomes a real-git test |
| `gitaverse-patch` | `crates/gitaverse-patch` | `packages/domain/src/{patch,conflicts}` | kernel, domain | `patch-oracle.int.test.ts` and `conflicts-oracle.int.test.ts` become real-git tests. Conflict goldens in `domain/src/conflicts/__golden__` |
| `gitaverse-graph` | `crates/gitaverse-graph` | `packages/domain/src/graph` | kernel, domain | ASCII goldens in `domain/src/graph/__golden__/*.txt`. `graph.bench.ts` is not a parity case; it is re-created with the bench runner in wave 2 |
| `gitaverse-ports` | `crates/gitaverse-ports` | `packages/ports/src` | kernel, domain, graph | Traits and their value types, `GitEngine` record, capabilities. `engine.test.ts` and `engine.prop.test.ts` are ported. `ports.type.test.ts` is waived (the compiler checks it) |
| `gitaverse-git-parsers` | `crates/gitaverse-git-parsers` | `packages/git-cli-parsers/src` | kernel, domain, graph | Every parser with golden and chunk-invariance tests over the TS corpora. `golden-record.ts` is ported in wave 2 (xtask) |
| `gitaverse-git-exec` | `crates/gitaverse-git-exec` | `packages/git-cli-exec/src` | kernel, domain, ports | Builder, env allowlist (ADR-0002 amendment), stderr classifier with its corpus, executor, scheduler, locator, cat-file pool. The real spawner for its integration tests lives in `tests/common/` |
| `gitaverse-test-support` | `crates/gitaverse-test-support` | parts of `git-fixtures` and `testing` | none | Done in the scaffold (section 4) |

Gate to wave 2:

- `npm run rust:check` and `npm run rust:test:int` are green on Linux with git 2.43.
- Every crate has a `PARITY.md` showing that every TS test case is ported or waived with a reason (section 6).
- Every golden corpus of the source packages passes, including chunk invariance for every streaming parser.
- Coverage (`cargo llvm-cov`) meets the ADR-0003 thresholds for the kernel, domain, ports and parsers group (95% lines). `cargo-mutants` on the parsers, patch, graph and kernel meets the ADR-0003 scores before the TS packages are deleted (not a wave-1 gate).

### Wave 2: engine and test infrastructure

Port consolidation into `gitaverse-ports` (section 3), then `gitaverse-git-fixtures`, `gitaverse-testing`, `gitaverse-git-engine` and `gitaverse-xtask` (golden recording, traceability, crate-graph check and a bench runner that replaces `vitest bench`). Gate: every read, write, remote, rewrite and blame contract suite is green against real git on the Linux matrix (git 2.39, 2.43 and latest), and the fakes in `gitaverse-testing` pass the same contracts.

### Wave 3: adapters

`gitaverse-adapter-os`, `-gpg`, `-credentials`, `-pty`, `-git-bundled` and the six hosting adapters. This wave depends only on wave 1 and `gitaverse-testing`, so it may overlap with the engine port. It decides the HTTP client and the file-watcher crate, in an ADR if they deviate from section 3. Gate: watcher, spawner and pty integration tests green on Linux, Windows and macOS; the hosting contract suite green for all six providers on recorded fixtures.

### Wave 4: application

`gitaverse-application` (one agent per module directory, as in Rounds 1 and 2) and `gitaverse-application-testing`. Gate: lock, cache and refresh interleaving properties green; every command undone and redone against `observable_state`; journal-before-refresh and CAS tests green.

### Wave 5: API surface and host

`gitaverse-api`, the five method-group crates, `gitaverse-host` and `gitaverse-cli`. Gate: the 46 end-to-end flows of Round 2 pass through the in-process client; `gitaverse-core open . graph --json` works on all three operating systems. This is the **Rust core parity milestone**: the whole TypeScript core then has a Rust twin.

### Wave 6: GPUI app

`gitaverse-ui-model`, then `gitaverse-desktop`. It starts with a spike: GPUI and GPUI Kit pinned to one revision, a 100k-commit graph, a diff view and an accessibility-tree check. The spike result is recorded in an ADR (GPUI revision policy, packaging, updater). Gate: feature parity with the Electron prototype (`docs/documentation/desktop-ui.md`), the memory and start-up budgets, and the accessibility gate of ADR-0004 (decision 9) before any release.

### Status

| Wave | Crates | Status |
|---|---|---|
| 1 | kernel, domain, patch, graph, ports, git-parsers, git-exec, test-support | Ported and integrated (2026-10-25). Gate green on Linux with git 2.43.0, coverage gate met; mutation scores not measured yet. See [Wave 1 status](#wave-1-status) |
| 2 to 6 | as above | Planned |

## 6. Parity

### How parity is measured

Each crate keeps `crates/gitaverse-<name>/PARITY.md`, owned by the crate's porter. It has one row per TypeScript test file of the source:

| TS test file | TS cases | Rust tests | Rust cases | Status |
|---|---|---|---|---|
| `packages/kernel/src/lru.test.ts` | 12 | `src/lru.rs` (`mod tests`) | 12 | Ported |
| `packages/kernel/src/kernel.type.test.ts` | 9 | none | 0 | Waived: the compiler enforces the public types |

- **TS cases** are the `it`/`test` cases of the file, counting each row of an `it.each` table and each `fc.assert` property as one case.
- **Ported** means a Rust test with the same intent and the same inputs exists. Its name follows the TypeScript description in snake case, so the two can be compared side by side.
- **Waived** is allowed only for these reasons: type-level tests (`*.type.test.ts`) that the Rust compiler makes impossible to fail; tests of TypeScript-only mechanics (zod parsing of a shape that serde enforces structurally, `AbortSignal` listener bookkeeping that RAII replaces, Node 18 API bans); and tests of dropped components (section 2, "Dropped"). Each waiver names its reason.
- Golden corpora count separately: every `.input`/`.expected.json` pair of the source package passes in Rust, and every streaming parser passes the chunk-invariance property over every golden input.
- Property tests keep their invariant (the property name says it). `proptest` runs with the default 256 cases. `PROPTEST_CASES` raises it in nightly runs.
- Benchmarks (`*.bench.ts`) are not parity cases. They are re-created when the xtask bench runner exists, and they must meet the same targets.

A crate reaches **parity** when its `PARITY.md` has no row left that is not Ported or Waived, the golden corpora pass, `npm run rust:check` and `npm run rust:test:int` are green, and coverage meets the ADR-0003 threshold for its package group.

### When a TypeScript package may be deleted

All of these must hold, and the deletion is its own pull request:

1. Every crate that ports the package has reached parity. For `packages/domain`, that means `gitaverse-domain`, `gitaverse-patch` and `gitaverse-graph`. For `packages/host-node`, it means `gitaverse-host` and `gitaverse-cli`.
2. The mutation score of ADR-0003 is met for the crates in its scope (`cargo-mutants`): parsers ≥ 80%, patch ≥ 80%, graph ≥ 75%, kernel ≥ 80%, application commands ≥ 75%.
3. No remaining TypeScript package or app depends on it (production or dev dependency). Because `apps/desktop` depends on `host-node`, which depends on every production package, in practice the TypeScript tree is deleted from the top down once the GPUI app replaces the Electron app: `apps/desktop`, then `host-node` and the `api-*` packages, then the application, the adapters and the engine, and finally `ports`, `domain` and `kernel`. Test-only packages go once nothing uses them.
4. Its golden data is moved with `git mv` from `packages/<pkg>/src/<area>/__golden__/` into `crates/gitaverse-<name>/tests/golden/<area>/`, and the Rust tests point at the new paths (they stop using `golden_dir`, which looks under `packages/`).
5. The root `package.json` workspaces, scripts and configs still work without it, and the docs no longer link to it.

Bug fixes on a TypeScript package during the side-by-side period also land in its crate (with a test) if the crate exists already. Otherwise the porter picks the fix up from the TypeScript test that comes with it.

## 7. Commands

| Command | What it runs |
|---|---|
| `npm run rust:check` | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (unit, property and golden tests; real-git tests are ignored) |
| `npm run rust:test:int` | `cargo test --workspace -- --include-ignored`: everything, including the tests marked `#[ignore = "real-git"]` |
| `cargo test -p gitaverse-<name>` | One crate (porters use this, never `--workspace`-wide formatting) |

See [rust-coding-standards.md §11](../documentation/rust-coding-standards.md#11-commands) for the full list.

## Wave 1 status

Recorded on 2026-10-25 after the parity audit of the foundation crates and the fixes that closed its gaps. Measured on Linux with git 2.43.0 and Rust 1.99.1.

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6). Rust tests are the test functions `cargo test -- --list --include-ignored` reports on Linux, real-git tests included. Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests | Not ported | Status |
|---|---|---|---|---|
| `gitaverse-kernel` | 324 (226 call sites) | 211 + 1 doctest | 64 waived: type-level (10), JS truthiness, NaN and negative numbers unrepresentable in `usize`/`Duration`/`bool`, `AbortedError`, `fromThrowable`/`fromPromise`, JS object, `Error`, `Map` and `Set` mechanics of `redact`, listener exceptions, concurrent `next()` | Parity. `logger.test.ts` (10) is now ported against `RedactingSubscriber` |
| `gitaverse-domain` | 383 (188 call sites) | 199 (3 real-git) | 13 waived: `unsafe*` constructors (6), type-level (6), lone surrogate (1) | Parity. One bug fix beyond TS (drive prefix after normalisation, see its `PARITY.md`) |
| `gitaverse-patch` | 307 (204 call sites) | 258 (35 real-git) | 16 waived: negative, fractional or NaN positions that `usize` cannot represent | Parity. 22 conflict goldens pass; revert oracle fixture de-flaked |
| `gitaverse-graph` | 141 (140 call sites) | 146 (8 real-git) | 5 waived: type-level | Parity. 15 ASCII goldens match byte for byte |
| `gitaverse-ports` | 42 (42 call sites) | 29 | 32 waived: type-level (31), one JS `null` member | Parity |
| `gitaverse-git-parsers` | 452 (247 call sites) | 258 (9 real-git) | 8 waived: recording driver, `concatBytes`, lone surrogates, negative byte cap, type-level (4) | Parity. 75 goldens and chunk invariance pass |
| `gitaverse-git-exec` | 519 (241 call sites) | 246 on Linux (33 real-git; 2 more are Windows/macOS only) | 5 waived: type-level (4), a monkey-patched scheduler throw (1) | Parity |
| `gitaverse-test-support` | (helpers of `git-fixtures` and `testing`) | 12 (2 real-git) | none | Done |

### Gate results

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| `cargo test --workspace` | pass |
| `cargo test --workspace -- --include-ignored` (real git 2.43.0) | pass, three consecutive runs |
| `PROPTEST_CASES=10000 cargo test --release --workspace` (nightly strength) | pass |
| Line coverage, `cargo llvm-cov` over the workspace with real-git tests, test-only modules excluded | kernel 95.95%, domain 98.59%, patch 99.49%, graph 98.16%, ports 99.08%, git-parsers 98.89% (gate 95%); git-exec 93.91% (gate 85%) |
| Branch coverage | not measured (needs a nightly toolchain) |
| Mutation score (`cargo-mutants`) | not measured; required before the TypeScript packages are deleted, not for wave 2 |
| CI | `.github/workflows/check.yml` jobs `rust` (`npm run rust:check`, `npm run rust:test:int` on ubuntu-24.04, git 2.43) and `rust-coverage` (per-crate thresholds above) |

### Audit gaps closed

- **Property reject limits.** `revisions_never_start_with_dash_and_follow_end_of_options_where_supported` (git-exec) no longer discards cases with `prop_assume!`, and the unified-diff properties of git-parsers draw paths from a reduced alphabet instead of filtering. Both failed at `PROPTEST_CASES=10000`.
- **Cat-file pool slots.** The pool observes the exit of idle-stopped and evicted processes from its own clock timer, so it never keeps `ProcessScheduler` slots for exited processes. Spawning `CatFileBatchPool::run` is optional for hosts. Covered by a fake-clock test with a one-slot scheduler and by a real-git test.
- **Log redaction.** The kernel `RedactingSubscriber` (port of `createLogger`) redacts every record before its `LogSink`s, so redaction no longer depends on each call site. Hosts install it (coding standards §8). The 10 `logger.test.ts` cases are ported, and git-exec checks that no environment value or credential reaches a record through it.
- **Workspace dependencies.** `regex`, `unicode-normalization`, `unicode-properties` and `rustix` are in `[workspace.dependencies]` with their licences.
- **Documents.** Section 3 lists the dependencies actually used, section 2 shows the porters' recounts, the coding standards match the built API (`CancellationToken::with_timeout`, `EventBus::on`/`once`, golden helpers, logging), and the `now()` contract is the same in the kernel, the ports and the standards §9: non-decreasing with an unspecified origin, fixed to the Unix epoch by `ClockPort`. The kernel `PARITY.md` warns consumers that `AppError` causes keep messages only, not structured fields.
- **Found while closing the gaps.** A domain property found that `RepoRelativePath::parse_with("./A:", windows)` was not idempotent, and the git-apply revert oracle was flaky because its fixture left `run.sh` at mode 100644 in the worktree. Both are fixed in Rust. The TypeScript sources have the same two problems.

### Open items

- The build disk was full during the audit (`/` at 100%, mostly scratch data from another project, which was not touched). For this run the workspace `target/` was moved to `/dev/shm/gv/target` and builds used `CARGO_TARGET_DIR` there. The repository's own `target/` directory is gone; the next normal build re-creates it and needs about 4 GB free on `/`.
- `cargo-llvm-cov` 0.9.1 and the `llvm-tools` component were installed locally for the coverage measurement.
- Branch coverage and mutation scores are still to be measured (see the gate table).
