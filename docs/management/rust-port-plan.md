# Rust port plan

How the TypeScript code base moves to Rust, crate by crate, per [ADR-0004](decisions/0004-rust-and-gpui.md). This page maps every TypeScript package to its Rust crate and sets the crate dependency graph, the waves, how parity is measured and when a TypeScript package may be deleted. The rules for writing the Rust code are in [rust-coding-standards.md](../documentation/rust-coding-standards.md). Last updated: 2026-10-26 (waves 1, 2 and 3 integrated, see [Wave 1 status](#wave-1-status), [Wave 2 status](#wave-2-status) and [Wave 3 status](#wave-3-status); the wave 3 decisions are in [ADR-0005](decisions/0005-http-and-watcher.md)).

## 1. Principles

- **Side by side until parity.** The TypeScript packages under `packages/` and `apps/desktop` stay in place, untouched, and keep passing their tests while the Rust crates are built. Nothing under `packages/` or `apps/` changes during a port, except bug fixes, and each of those also gets a Rust test.
- **Port, do not redesign.** Each crate implements the same behaviour, error codes and invariants as its TypeScript source ([architecture.md](../documentation/architecture.md), ADR-0002, the ADR-0002 env amendment). Changes are limited to what Rust idioms require (see the naming map in the coding standards). Any behaviour change needs an ADR or an entry in the crate's `PARITY.md`.
- **Same tests, same corpora.** Every TypeScript test case is ported or explicitly waived (section 6). Golden corpora are read in place from `packages/**/__golden__/` until the TypeScript package is deleted.
- **Git CLI only.** No `git2` or `gix`. The runner and parsers are ported.
- **One crate per directory, one owner per crate.** A porting agent edits only `crates/gitaverse-<name>/`. Root files (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, the npm scripts) and this plan are changed by the orchestrator at the integration step. A crate that needs a new third-party dependency declares it in its own `Cargo.toml` with an exact version, and the orchestrator moves it into `[workspace.dependencies]` at integration.

## 2. Crate map

All crates live in `crates/gitaverse-<name>/` and are named `gitaverse-<name>`. Layers are those of [architecture.md §3](../documentation/architecture.md#3-layering). Test counts are the `it(...)`/`test(...)` call sites in the TypeScript source on 2026-10-25. They are the parity baseline, recounted exactly by each porter (section 6). For the wave-1 and wave-2 rows the table shows the porters' recounts: the first count only matched calls at the start of a line and missed multi-line `it.each` tables. The wave-3 rows show the call sites (the porter's recount where its `PARITY.md` gives one, otherwise the first count) and, in brackets, the cases. The number of cases (every `it.each` row counted) is in each crate's `PARITY.md` and in the [Wave 1 status](#wave-1-status), [Wave 2 status](#wave-2-status) and [Wave 3 status](#wave-3-status) tables.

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
| `packages/git-fixtures` | 212 (284 cases) | `gitaverse-git-fixtures` | test | 2 | `RepoFixture` builder, scenarios, `observable_state`, large-repo generator (`fast-import`), hooks, external-process helpers. Built on `gitaverse-test-support`. Also hosts `real_os`, the test-only real OS ports (spawner, file system, clock, env) of the engine crates' real-git tests, ported from `git-cli-engine/src/{read,write}/__fixtures__/real-*.ts` (and git-exec's `tests/common`) |
| `packages/testing` | 348 (366 cases) | `gitaverse-testing` | test | 2 | Fakes for the OS ports, `ControllableProcessSpawner`, `FakeClock`, `InMemoryReadModel`, scripted ports, contract harness, proptest strategies, `eventually`. Module `contracts`: the contract suites shared by several implementations of a consolidated port (`hosting_provider`, `credential_store`; ported in the consolidation step) |
| `packages/git-cli-engine/src/read` | 230 (call lines; 409 cases) | `gitaverse-git-read` | L4 | 2 | Read ports and graph source, with the read contract suites. Exposes `internal` (port of `read/internal/{context,args}.ts`) to `git-blame`, and a `test-support` feature (helpers of `read/__fixtures__` that need git-exec types, such as the scripted cat-file pool) |
| `packages/git-cli-engine/src/write` | 277 (call lines; 298 cases) | `gitaverse-git-write` | L4 | 2 | Write ports and `MaintenancePort`, with the write contract suites. Exposes `PoolRegistry` (crate root) to `git-remote`, `internal` (port of `write/internal/context.ts`) to `git-rewrite`, and a `test-support` feature (`write/__fixtures__/fake-stack.ts`, `contract-support.ts`) |
| `packages/git-cli-engine/src/remote` | 212 (call lines; 216 cases) | `gitaverse-git-remote` | L4 | 2 | `RemotePort`, progress parser, askpass bridge (`AskpassStarterPort`), with the remote contract suite. Depends on `git-write` (`PoolRegistry`) |
| `packages/git-cli-engine/src/rewrite` | 199 (call lines; 372 cases) | `gitaverse-git-rewrite` | L4 | 2 | Conflict, merge, rebase, cherry-pick, sequencer and merge-tool ports, sequence-editor bridge, todo renderer. Depends on `git-write` (`internal`) and `git-read` |
| `packages/git-cli-engine/src/blame` | 105 (call lines; 165 cases) | `gitaverse-git-blame` | L4 | 2 | `BlamePort`, porcelain parser, blame cache, with the blame contract suite. Depends on `git-read` (`internal`) |
| `packages/git-cli-engine/src/index.ts` | 0 | `gitaverse-git-engine` | L4 | 2 | Facade: re-exports the five engine crates as modules (`read`, `write`, `remote`, `rewrite`, `blame`), as the TS barrel re-exports the module barrels. Hosts depend on it, not on the parts |
| `packages/tooling` | 5 | `gitaverse-xtask` | tool | 2 | `cargo xtask golden-record`, `check-traceability`, and a crate-graph check (from `cargo metadata`) that replaces dependency-cruiser and `package-graph.json`. `typecheck-dir` and the custom ESLint rules have no Rust counterpart (clippy and the compiler cover them) |
| `packages/adapter-node` | 216 (256 cases) | `gitaverse-adapter-os` | L4 | 3 | Spawner on `async-process` (process groups, kill tree), file system, two-level watcher on `notify`, clock on its own timer thread, env, JSON document store, HTTP client on `ureq` with rustls on the `blocking` pool ([ADR-0005](decisions/0005-http-and-watcher.md)), `tracing` sinks including the diagnostics ring buffer |
| `packages/adapter-gpg` | 95 (128 cases) | `gitaverse-adapter-gpg` | L4 | 3 | `gpg --with-colons` over `ProcessSpawnerPort` |
| `packages/adapter-credentials` | 175 (246 cases) | `gitaverse-adapter-credentials` | L4 | 3 | `git credential` helpers. An OS-keychain store (`keyring` crate) is new scope, not parity |
| `packages/adapter-pty` | 45 (58 cases) | `gitaverse-adapter-pty` | L4 | 3 | `portable-pty` instead of node-pty |
| `packages/adapter-git-bundled` | 21 (23 cases) | `gitaverse-adapter-git-bundled` | L4 | 3 | Bundled-git locator strategy |
| `packages/adapter-hosting-github` | 196 (363 cases, 96 of them contract runs) | `gitaverse-adapter-hosting-github` | L4 | 3 | Over `HttpClientPort`. Tests use recorded fixtures and a fake HTTP client, never a live endpoint |
| `packages/adapter-hosting-gitlab` | 176 (214 cases) | `gitaverse-adapter-hosting-gitlab` | L4 | 3 | As above |
| `packages/adapter-hosting-bitbucket-cloud` | 158 (189 cases) | `gitaverse-adapter-hosting-bitbucket-cloud` | L4 | 3 | As above |
| `packages/adapter-hosting-bitbucket-dc` | 165 (219 cases) | `gitaverse-adapter-hosting-bitbucket-dc` | L4 | 3 | As above |
| `packages/adapter-hosting-azure` | 271 (394 cases) | `gitaverse-adapter-hosting-azure` | L4 | 3 | As above |
| `packages/adapter-hosting-gitea` | 218 (244 cases) | `gitaverse-adapter-hosting-gitea` | L4 | 3 | As above |
| none (code the six hosting packages copy, and the JavaScript built-ins they rely on) | 0 | `gitaverse-hosting-common` | L4 | 3 | Created by the wave-3 scaffold ([ADR-0005](decisions/0005-http-and-watcher.md)): `Date.parse`, `Number`, `encodeURIComponent`, `URLSearchParams`, `TextDecoder` and `btoa` semantics, JSON readers, auth header values, backoff and a cancellable sleep; feature `test-support`: loopback HTTP server and test HTTP client (TS `__fixtures__/undici-http*.ts`). The request loop, retry policy and error mapping stay in each adapter |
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

Dependencies point downwards only, as in [architecture.md §4](../documentation/architecture.md#4-package-map-and-dependency-rules). Cargo rejects cycles. `cargo xtask check-crate-graph` reads every crate's dependencies from `cargo metadata` and enforces the table below and the rules under it, test crates and dev-dependencies included. Errors: a workspace edge the crate's row does not list, a workspace dev-dependency that is neither listed nor a test crate, a test crate outside `[dev-dependencies]` of a production crate, an engine crate without the dev-dependencies the rules below require, an I/O crate in a pure crate, a banned crate (`git2`, `gix`, `tokio`, `async-std`, `async-trait`) declared by a workspace crate or anywhere in the resolved dependency graph (`cargo metadata` with dependencies, every platform), and a crate without a row. A third-party dependency (normal, build or dev) that its row does not mention is a warning (an error with `--strict`). CI runs `cargo xtask check-crate-graph --strict`. The check parses this page, so keep the shapes it reads: backticked crate names in the first column (`` `-credentials` `` continues the previous name, `-*` is a prefix pattern), comma-separated short names or `none`, `as` another crate, `every production crate`, `(and its parts)` or `(dev)` in the third, `(dev: ...)` in the fourth, and the wording of the test-crate, engine dev-dependency and no-I/O rules.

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
  parsers --> read[gitaverse-git-read]
  exec --> read
  parsers --> write[gitaverse-git-write]
  exec --> write
  write --> remote[gitaverse-git-remote]
  read --> rewrite[gitaverse-git-rewrite]
  write --> rewrite
  read --> blame[gitaverse-git-blame]
  read --> engine[gitaverse-git-engine]
  write --> engine
  remote --> engine
  rewrite --> engine
  blame --> engine
  ports --> adapters[gitaverse-adapter-*]
  ports --> hcommon[gitaverse-hosting-common]
  hcommon --> hosting[gitaverse-adapter-hosting-*]
  hosting --> host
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
| `gitaverse-kernel` | 1 | none | serde, futures-lite, event-listener, tracing (`RedactingSubscriber` implements `tracing::Subscriber`; no tracing-subscriber) (dev: proptest, serde_json, smol) |
| `gitaverse-domain` | 1 | kernel | serde, memchr, unicode-normalization, unicode-properties (dev: proptest, serde_json) |
| `gitaverse-patch` | 1 | kernel, domain | serde, memchr (dev: proptest, serde_json) |
| `gitaverse-graph` | 1 | kernel, domain | serde (dev: proptest, serde_json, smol) |
| `gitaverse-ports` | 1 | kernel, domain, graph | serde, serde_json, futures-lite (dev: proptest, smol) |
| `gitaverse-git-parsers` | 1 | kernel, domain, graph | memchr, serde (dev: proptest, serde_json, smol) |
| `gitaverse-git-exec` | 1 | kernel, domain, ports | futures-lite, async-lock, serde, tracing, regex (dev: async-channel, proptest, serde_json, smol, tracing-subscriber) |
| `gitaverse-test-support` | 1 | none | proptest, serde, serde_json, tempfile |
| `gitaverse-git-fixtures` | 2 | kernel, domain, ports, test-support, git-parsers (optional, feature `parsers-corpus`: the git-parsers golden corpus `parsers_corpus`), graph (optional, same feature) | serde, futures-lite, async-lock, async-process, rustix (Unix) for `real_os`, serde_json (corpus) (dev: proptest, serde_json, smol, tempfile) |
| `gitaverse-testing` | 2 | kernel, domain, graph, patch (hunk selections of the diff strategies), ports, test-support | proptest, futures-lite, async-channel, event-listener, regex (argv, pathspec and redaction matchers), serde, serde_json, tracing, tracing-subscriber (capture helpers) (dev: smol, tempfile) |
| `gitaverse-git-read` | 2 | kernel, domain, graph, ports, git-parsers, git-exec | futures-lite, async-channel, async-lock, serde, tracing (dev: proptest, regex, serde_json, smol, tempfile) |
| `gitaverse-git-write` | 2 | kernel, domain, ports, git-parsers, git-exec, patch (dev) | futures-lite, async-channel, async-lock, regex (stderr refinements), serde, tracing (dev: proptest, serde_json, smol, tempfile) |
| `gitaverse-git-remote` | 2 | kernel, domain, ports, git-parsers, git-exec, git-write | futures-lite, async-channel, async-lock, async-io (stall watchdog timers, askpass listener), regex (prompt classifier), serde, serde_json (askpass helper protocol), tracing (dev: proptest, serde_json, smol, tempfile). Also builds the `gitaverse-askpass` binary (`[[bin]]`), which hosts ship next to their executable and pass to `AskpassBridge` |
| `gitaverse-git-rewrite` | 2 | kernel, domain, ports, git-parsers, git-exec, git-read, git-write | futures-lite, async-channel, async-lock, regex (stderr refinements), serde, tracing (dev: proptest, serde_json, smol, tempfile) |
| `gitaverse-git-blame` | 2 | kernel, domain, ports, git-parsers, git-exec, git-read | futures-lite, tracing (dev: proptest, serde_json, smol) |
| `gitaverse-git-engine` | 2 | git-read, git-write, git-remote, git-rewrite, git-blame, kernel (dev), domain (dev), ports (dev) | none (facade) (dev: futures-lite, smol) |
| `gitaverse-xtask` | 2 | kernel, git-parsers, test-support (the bench protocol), git-fixtures (with its `parsers-corpus` feature: the git-parsers golden corpus the recorder writes; a tool, so a test crate is a normal dependency here; binary and library, `publish = false`, run as `cargo xtask` through `.cargo/config.toml`) | serde, serde_json, regex (dev: tempfile) |
| `gitaverse-adapter-os` | 3 | kernel, ports | async-process, async-channel, async-lock, blocking, event-listener, futures-lite, notify (file watcher), ureq and rustls (HTTP client, [ADR-0005](decisions/0005-http-and-watcher.md)), url (request, redirect and proxy URLs), serde_json (document store, JSON lines sink), tracing, rustix (Unix: process groups). Log sinks are kernel `LogSink` implementations (dev: proptest, tempfile) |
| `gitaverse-adapter-gpg` | 3 | kernel, ports | futures-lite, tracing (dev: proptest, serde_json, smol, tempfile) |
| `gitaverse-adapter-credentials` | 3 | kernel, ports | async-lock, futures-lite, serde, serde_json (the remembered-hosts document of `DocumentStorePort`), tracing, url (`credential_from_url`, WHATWG parsing) (dev: proptest, smol, tempfile) |
| `gitaverse-adapter-pty` | 3 | kernel, ports | portable-pty, blocking (its blocking reader and writer), async-channel, tracing, rustix (Unix: signals and the exit wait) (dev: futures-lite, proptest, smol, tempfile) |
| `gitaverse-adapter-git-bundled` | 3 | kernel, ports, git-exec | tracing (dev: futures-lite, smol, tempfile) |
| `gitaverse-hosting-common` | 3 | kernel, ports | futures-lite, serde_json, url; ureq and blocking only with the `test-support` feature (the loopback test client) (dev: proptest, smol) |
| `gitaverse-adapter-hosting-*` | 3 | kernel, ports, hosting-common | serde_json, tracing, url; futures-lite in bitbucket-cloud and bitbucket-dc (dev: futures-lite, proptest, serde in github, gitlab and azure, smol in gitlab and azure) |
| `gitaverse-application` | 4 | kernel, domain, patch, graph, ports | serde, serde_json, async-lock, async-channel |
| `gitaverse-application-testing` | 4 | application, ports, domain, kernel, git-engine (and its parts), git-exec, adapter-os, testing, git-fixtures | |
| `gitaverse-api` | 5 | kernel, domain, patch, graph, ports, application | serde, serde_json |
| `gitaverse-api-*` | 5 | as `api`, plus `api` | serde |
| `gitaverse-host` | 5 | every production crate | none for logging: installs the kernel `RedactingSubscriber` with the adapter's sinks |
| `gitaverse-cli` | 5 | host, api | clap |
| `gitaverse-ui-model` | 6 | kernel, domain, graph, api (client types) | none from GPUI |
| `gitaverse-desktop` | 6 | ui-model, host, api | gpui, gpui-component (git revision pins), alacritty_terminal |

Rules:

- Test crates (`test-support`, `git-fixtures`, `testing`, `application-testing`) appear only in `[dev-dependencies]` of production crates. Every engine crate (`git-read`, `git-write`, `git-remote`, `git-rewrite`, `git-blame`, `git-engine`) has `git-fixtures`, `testing` and `test-support` as dev-dependencies. A crate may list itself as a dev-dependency to turn on its own `test-support` feature in its integration tests (`git-read`, `git-write`); that is not an edge. An entry marked `(dev)` in the third column (`patch (dev)`) is allowed only in `[dev-dependencies]`. The fourth column lists every third-party dependency: normal and build dependencies outside the `(dev: ...)` remark, dev-dependencies inside it.
- Engine crates may depend only downwards in the engine split: `git-remote` → `git-write`; `git-rewrite` → `git-read`, `git-write`; `git-blame` → `git-read`; `git-engine` → all five. `git-read` and `git-write` do not depend on each other (as in TypeScript), so a helper both need is duplicated (as in TS) or moved down into `git-exec` by agreement, never shared sideways. Engine crates reuse each other's test helpers only through the `test-support` feature of `git-read`/`git-write`, enabled in `[dev-dependencies]`.
- `gitaverse-test-support` depends on no workspace crate, so every crate, the kernel included, can use it without a cycle.
- `kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers` and `application` do no I/O and spawn nothing. Only adapters, `git-exec`, `git-engine`, hosts and test crates touch processes, files or the network. The xtask graph check enforces the dependency side (no `async-process`, `async-io` or `notify` in those crates). Each of those crates has a `clippy.toml` whose `disallowed-methods`/`disallowed-types` lists cover `std::fs`, `std::process`, `std::net`, `std::env`, `Instant`/`SystemTime` and thread spawning (rust-coding-standards.md §3).
- Adapters never depend on `application`, `api` or hosts. No core crate depends on GPUI.
- Hosting adapters do not depend on `adapter-os`, as the TypeScript packages do not import `adapter-node`: their integration tests use the loopback server and test client of `gitaverse-hosting-common` (feature `test-support`, enabled in `[dev-dependencies]`), and code they share lives in `gitaverse-hosting-common`, never in one adapter that the others import.
- Port consolidation: in Round 2, some port interfaces live with their first implementer or consumer (`RemotePort`, `BlamePort` and the rewrite ports in `git-cli-engine`, `CredentialStorePort` in `adapter-credentials`, `PtyPort` in `adapter-pty`, `HostingProviderPort`, `ProviderFactory`, `LoopbackListenerPort`, `SecureRandomPort`, `AskpassStarterPort`, `ExternalLauncherPort`, `MaintenanceExtrasPort` and structural copies in `application`, and copies in the hosting adapters). In Rust they all live in `gitaverse-ports` (done, first step of wave 2; the list and the deviations are in `crates/gitaverse-ports/PARITY.md`), so no other crate declares a port. Contract suites shared by several implementations live in `gitaverse_testing::contracts`; engine-only suites stay with the engine crate's tests.

## 4. Test support

The foundation crates need a few helpers from `packages/git-fixtures` and `packages/testing`. The scaffold created `gitaverse-test-support` for them (dev-dependency only):

- `git_env::IsolatedGitEnv`: temporary `HOME`, the pinned global config of `makeIsolatedGitEnv`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL`, no inherited `GIT_*` variables, counter-based `GIT_AUTHOR_DATE`/`GIT_COMMITTER_DATE`, `GITAVERSE_TEST_GIT` and `GITAVERSE_TEST_KEEP_TMP`. It also has a small synchronous runner (`run`, `run_ok`, `init_repo`, `commit_files`) for building fixtures.
- `golden`: `golden_dir(package, area)`, `golden_cases(dir, version)`, `GoldenCase::assert_matches(&output)` (compares serde JSON with `.expected.json`).
- `chunks`: `split_at_cuts`, `byte_by_byte`, `standard_variants` and the `arb_cuts` proptest strategy for chunk-invariance properties.

Rules: a wave-1 crate that needs more test helpers writes them in its own `tests/common/` or `src/**/tests.rs`. It does not add them to `gitaverse-test-support`. Anything worth sharing is proposed in the crate's `PARITY.md` under "Shared helpers", and the orchestrator moves it into `gitaverse-test-support` (or, from wave 2, `gitaverse-testing`/`gitaverse-git-fixtures`) at integration.

From wave 2, shared test helpers have fixed homes:

| Helper | Home |
|---|---|
| Isolated git env, fixture dates, sync git runner, golden files, chunking, the bench protocol and harness (`bench`) | `gitaverse-test-support` (wave 1; `bench` from the wave 2 audit) |
| Real repositories (`RepoFixture`, scenarios, `observable_state`, large repos), the test-only real OS ports (`real_os`) and the git-parsers golden corpus (`parsers_corpus`, feature `parsers-corpus`) | `gitaverse-git-fixtures` |
| Fakes of the ports, scripted ports, contract harness, shared contract suites, strategies, `tracing` capture | `gitaverse-testing` |
| Engine helpers that need git-exec types (scripted cat-file pool, fake installation, argv prefixes, fake pools, the real-git `IntStack`) | `test_support` module behind the `test-support` feature of `gitaverse-git-read` or `gitaverse-git-write` |
| Engine plumbing both a lower and a higher engine crate need (`PathApi`; the operation-state file-system adapter) | moved down: `gitaverse_git_exec::PathApi`, `gitaverse_git_read::internal::PortFs` |
| Engine contract suites (read, write, remote, rewrite, blame) | the engine crate's own `tests/` support module, as in TypeScript |

## 5. Waves

A wave starts when every crate it depends on is integrated. Inside a wave, crates are ported in parallel by different agents, each owning one crate directory. The orchestrator integrates at the end of each wave: workspace dependencies, `Cargo.lock`, this plan's status table, and the gate.

### Wave 1: foundation (this run)

| Crate | Directory | TS source | Depends on | Scope notes |
|---|---|---|---|---|
| `gitaverse-kernel` | 1 | none | serde, futures-lite, event-listener, tracing (`RedactingSubscriber` implements `tracing::Subscriber`; no tracing-subscriber) (dev: proptest, serde_json, smol) |
| `gitaverse-domain` | 1 | kernel | serde, memchr, unicode-normalization, unicode-properties (dev: proptest, serde_json) |
| `gitaverse-patch` | 1 | kernel, domain | serde, memchr (dev: proptest, serde_json) |
| `gitaverse-graph` | 1 | kernel, domain | serde (dev: proptest, serde_json, smol) |
| `gitaverse-ports` | 1 | kernel, domain, graph | serde, serde_json, futures-lite (dev: proptest, smol) |
| `gitaverse-git-parsers` | 1 | kernel, domain, graph | memchr, serde (dev: proptest, serde_json, smol) |
| `gitaverse-git-exec` | 1 | kernel, domain, ports | futures-lite, async-lock, serde, tracing, regex (dev: async-channel, proptest, serde_json, smol, tracing-subscriber) |
| `gitaverse-test-support` | 1 | none | proptest, serde, serde_json, tempfile |

Gate to wave 2:

- `npm run rust:check` and `npm run rust:test:int` are green on Linux with git 2.43.
- Every crate has a `PARITY.md` showing that every TS test case is ported or waived with a reason (section 6).
- Every golden corpus of the source packages passes, including chunk invariance for every streaming parser.
- Coverage (`cargo llvm-cov`) meets the ADR-0003 thresholds for the kernel, domain, ports and parsers group (95% lines). `cargo-mutants` on the parsers, patch, graph and kernel meets the ADR-0003 scores before the TS packages are deleted (not a wave-1 gate).

### Wave 2: engine and test infrastructure

Port consolidation into `gitaverse-ports` (section 3), then `gitaverse-git-fixtures`, `gitaverse-testing`, the engine crates and `gitaverse-xtask` (golden recording, traceability, crate-graph check and a bench runner that replaces `vitest bench`).

`packages/git-cli-engine` is split into one crate per module so that agents can port the modules in parallel without breaking each other's builds: `gitaverse-git-read`, `gitaverse-git-write`, `gitaverse-git-remote` (needs `git-write`), `gitaverse-git-rewrite` (needs `git-read` and `git-write`), `gitaverse-git-blame` (needs `git-read`), and the facade `gitaverse-git-engine`. The split follows the TypeScript cross-imports: `blame` imports `read/internal/context.ts`, `rewrite` imports `write/internal/context.ts`, `remote` imports `PoolRegistry` from `write`, and the tests of `blame`, `remote` and `rewrite` reuse `read`'s and `write`'s `__fixtures__`. The lower crate exposes what its dependants import (an `internal` module, `PoolRegistry`, the `test-support` feature).

Order inside the wave: `gitaverse-git-fixtures` (`real_os` first) and `gitaverse-testing` are dependencies of every engine crate's tests, and `git-read`/`git-write` of the other three, so they start first or the dependants start against their skeletons and integrate last.

Gate: every read, write, remote, rewrite and blame contract suite is green against real git on the Linux matrix (git 2.39, 2.43 and latest; CI jobs `rust` and `rust-git-matrix`), and the fakes in `gitaverse-testing` pass the contracts that TypeScript binds to them (the read-engine smoke contract of `InMemoryReadModel`). The engine suites stay in the engine crates' tests, as in TypeScript, so the fakes do not run them.

### Wave 3: adapters

`gitaverse-adapter-os`, `-gpg`, `-credentials`, `-pty`, `-git-bundled` and the six hosting adapters. This wave depends only on wave 1 and `gitaverse-testing`, so it may overlap with the engine port. [ADR-0005](decisions/0005-http-and-watcher.md) decides the HTTP client (`ureq` on the `blocking` pool, rustls with ring and the OS trust store) and the file watcher (`notify`, no debouncer). The scaffold (2026-10-26) created every crate as a skeleton with its `PARITY.md`, and ported `gitaverse-hosting-common`, the helpers the six hosting adapters share, before their porters start. Gate: watcher, spawner and pty integration tests green on Linux, Windows and macOS; the hosting contract suite green for all six providers on recorded fixtures.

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
| 2 | ports consolidation, git-fixtures, testing, git-read, git-write, git-remote, git-rewrite, git-blame, git-engine, xtask | Ported and integrated (2026-10-25), audit gaps closed. Gate green on Linux with git 2.43.0 and the coverage gate met; the git 2.39 and latest-git runs of the gate are CI jobs that have not run yet (see [Wave 2 status](#wave-2-status), open items) |
| 3 | adapter-os, adapter-gpg, adapter-credentials, adapter-pty, adapter-git-bundled, hosting-common, the six hosting adapters | Done: ported and integrated (2026-10-26), audit gaps closed. Gate green on Linux (the hosting contract suite green for all six providers on recorded fixtures and over loopback; spawner, watcher, HTTP and pty integration tests green) and the coverage gate met. The Windows and macOS test runs are the `rust-os-matrix` CI job, which has not run yet (see [Wave 3 status](#wave-3-status), open items) |
| 4 to 6 | as above | Planned |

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
| `GITAVERSE_TEST_GIT=<git> cargo test --workspace -- --include-ignored` | The same with another git (CI job `rust-git-matrix`: 2.39.5 and 2.56.0 built from source) |
| `cargo test -p gitaverse-<name>` | One crate (porters use this, never `--workspace`-wide formatting) |
| `cargo xtask check-crate-graph [--strict]` | The dependency check of section 3 (replaces dependency-cruiser and `package-graph.json`) |
| `cargo xtask check-traceability [--strict] [--max-version 0.6]` | Every feature of `features.md` up to the version has an owner row in the implementation plan (same output as `npm run check:traceability`) |
| `cargo xtask golden-record [--git <binary>] [--out <dir>] [--only parsers\|tests]` | Re-records the git-parsers corpus with that git (in place, or under `<dir>` with the `packages/` layout) and runs the `*golden*` test targets with `GOLDEN_RECORD=1` |
| `cargo xtask bench [-p <crate>] [--save <file>] [--baseline <file>]` | Runs the `harness = false` bench targets, collects their `gitaverse-bench` protocol lines and fails on a missed target or a regression against the baseline |

See [rust-coding-standards.md §11](../documentation/rust-coding-standards.md#11-commands) for the full list.

## Wave 1 status

Recorded on 2026-10-25 after the parity audit of the foundation crates and the fixes that closed its gaps. Measured on Linux with git 2.43.0 and Rust 1.99.1.

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6). Rust tests are the test functions `cargo test -- --list --include-ignored` reports on Linux, real-git tests included. Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests | Not ported | Status |
|---|---|---|---|---|
| `gitaverse-kernel` | 1 | none | serde, futures-lite, event-listener, tracing (`RedactingSubscriber` implements `tracing::Subscriber`; no tracing-subscriber) (dev: proptest, serde_json, smol) |
| `gitaverse-domain` | 1 | kernel | serde, memchr, unicode-normalization, unicode-properties (dev: proptest, serde_json) |
| `gitaverse-patch` | 1 | kernel, domain | serde, memchr (dev: proptest, serde_json) |
| `gitaverse-graph` | 1 | kernel, domain | serde (dev: proptest, serde_json, smol) |
| `gitaverse-ports` | 1 | kernel, domain, graph | serde, serde_json, futures-lite (dev: proptest, smol) |
| `gitaverse-git-parsers` | 1 | kernel, domain, graph | memchr, serde (dev: proptest, serde_json, smol) |
| `gitaverse-git-exec` | 1 | kernel, domain, ports | futures-lite, async-lock, serde, tracing, regex (dev: async-channel, proptest, serde_json, smol, tracing-subscriber) |
| `gitaverse-test-support` | 1 | none | proptest, serde, serde_json, tempfile |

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

## Wave 2 status

Recorded on 2026-10-25 after the parity audit of the engine and test-infrastructure crates and the fixes that closed its gaps. Measured on Linux with git 2.43.0 and Rust 1.99.1. Wave 2 is done; the open items below are runs that could not happen on this machine and known deviations, not missing ports.

The wave began with the port consolidation: every port TypeScript declares outside `packages/ports` (`RemotePort`, the rewrite ports, `BlamePort`, `AskpassStarterPort`, `CredentialStorePort`, `PtyPort`, the hosting ports and the rest) is a trait in `gitaverse-ports` with its records, and the shared contract suites live in `gitaverse_testing::contracts` (`credential_store`, `hosting_provider`, `read_engine_smoke`). Deviations and test mapping: `crates/gitaverse-ports/PARITY.md`.

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6). Rust tests are the test functions `cargo test -p <crate> -- --list --include-ignored` reports on Linux, real-git tests in brackets. Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests (real-git) | Waived | Status |
|---|---|---|---|---|
| `gitaverse-git-fixtures` | 284 (212 call sites) | 339 (208) | 8: unrepresentable inputs, a Vitest-only mechanic | Parity. Hosts `real_os` and, behind the `parsers-corpus` feature, the git-parsers golden corpus |
| `gitaverse-testing` | 366 | 380 (20) | 12: type-level, Proxy and thenable mechanics, JS equality | Parity. The read-engine smoke contract runs against `InMemoryReadModel` built by `ScenarioBuilder` and from a `RepoFixture` snapshot; its integration tests now build with `gitaverse-git-fixtures` |
| `gitaverse-git-read` | 409 | 400 (283) | 6: 3 type-level, 3 cases of ill-typed rows only | Parity. Discovery keeps the original `Path` as git's cwd (non-UTF-8 directories, Rust-only test) |
| `gitaverse-git-write` | 298 | 274 (156) | 4: 1 barrel mechanics, 3 type-level | Parity. `BranchCreateOptions::track` is `Option<bool>`: `Some(false)` passes `--no-track` again |
| `gitaverse-git-remote` | 216 | 230 (41) | 5: 4 type-level, 1 iterator mechanics | Parity. `CloneOptions::sparse_paths` is `Option<Vec<String>>` (`Some(vec![])` is `InvalidArgument`, as TS `sparsePaths: []`); optional background driver for network operations; askpass helper run directly on POSIX |
| `gitaverse-git-rewrite` | 372 | 255 (133) | 24: typed rows (enums and validated newtypes) | Parity. The `ls-files -u`/`merge-tree` goldens re-record with `GOLDEN_RECORD=1`, reproducing the corpus byte for byte with git 2.43.0 |
| `gitaverse-git-blame` | 165 | 144 (71) | 3: cases of ill-typed rows only (plus 2 dropped sub-rows, see its `PARITY.md`) | Parity (the totals no longer count those cases as ported) |
| `gitaverse-git-engine` | 0 (barrel) | 13 (10) | none | Done. Re-exports all five module barrels at its root (remote and rewrite included) and runs the shared smoke contract against the real read engine |
| `gitaverse-xtask` | 5 | 80 (3) | none | Parity. `check-crate-graph` (strict in CI), `check-traceability`, `golden-record`, `bench` |

Wave-1 crates changed by the audit: `gitaverse-git-exec` (519 cases; 247 tests, 33 real-git; `PathApi` is public and shared, its integration tests use `gitaverse-git-fixtures`), `gitaverse-git-parsers` (452 cases; 258 tests, 9 real-git; its corpus moved to `gitaverse-git-fixtures`), `gitaverse-test-support` (12 tests, 2 real-git; it gained the bench protocol and harness), `gitaverse-ports` (the two option fields above; 41 tests, 4 added for the defaults of the consolidated ports, keeping it above its 95% coverage gate) and the six pure crates (each got its no-I/O `clippy.toml`).

### Gate results

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` and `--target aarch64-apple-darwin` | pass (the Windows and macOS code paths compile and lint clean; they were not run) |
| `cargo test --workspace -- --include-ignored` (real git 2.43.0) | pass on three consecutive runs (3,484 tests each, 0 failures, about 45 s per run after the build), and on a final run after the last fixes (3,489 tests, 0 failures). The instrumented coverage run found one more defect, the bench harness's even-count median (it halved both middle samples and could round below the minimum), which is fixed and pinned by a test; every other test passed under instrumentation |
| Every engine contract suite against real git 2.43.0 (read 9 suites, write 12, remote 1, blame 1 cached and uncached; TS has no rewrite suite) and the smoke contract against the fake and the real read engine | pass |
| `cargo xtask check-crate-graph --strict` | pass: 17 crates, 223 dependency declarations, 0 errors, 0 warnings |
| `cargo xtask check-traceability --strict` | pass; same output as the TypeScript script |
| `cargo xtask bench` | pass: 12 protocol benchmarks, every target met (release build; for example the 100k-row layout in 21 ms against 1.5 s, 1M parsed graph records in 255 ms against 2 s, the first graph batch of 100k commits in 12 ms against 100 ms) |
| Line coverage, `cargo llvm-cov` over the workspace with real-git tests, test-only modules excluded | gates met: kernel 96.35%, domain 98.86%, patch 99.49%, graph 98.16%, ports 99.14%, git-parsers 99.07% (gate 95%); git-exec 94.04%, git-read 95.48%, git-write 98.81%, git-remote 94.87%, git-rewrite 97.72%, git-blame 96.10% (gate 85%). Not gated: git-fixtures 97.98%, testing 92.94%, xtask 86.84%; git-engine has no code of its own |
| Branch coverage, mutation score | not measured (nightly toolchain; `cargo-mutants` is required before the TypeScript packages are deleted, not for wave 3) |
| CI | `.github/workflows/check.yml`: `rust` (adds `check-crate-graph --strict` and `check-traceability --strict`), `rust-git-matrix` (git 2.39.5 and 2.56.0 built from source), `rust-cross` (Windows and macOS clippy) and `rust-coverage` (the wave-2 engine crates gated at 85%) |

### Audit gaps closed

- **Crate graph.** A crate's self dev-dependency (its `test-support` feature) is no edge; `(dev)` entries in the third column allow a workspace crate only as a dev-dependency (`git-write` → `patch`); `testing` → `patch` is listed; every row lists all third-party dependencies, dev ones in a `(dev: ...)` remark, and the check compares dev-dependencies too. The check now enforces the required engine dev-dependencies (`git-engine` has them, through its real-git facade tests) and finds banned crates anywhere in the resolved graph (`cargo metadata --locked` with dependencies). CI runs it with `--strict`.
- **Tri-state options.** `BranchCreateOptions::track: Option<bool>` (`--no-track` for `Some(false)`, as TS `track: false`; a Rust-only contract case checks that no upstream is set from `origin/main`) and `CloneOptions::sparse_paths: Option<Vec<String>>` (`Some(vec![])` is `InvalidArgument`, the TS row is ported).
- **Facade.** `gitaverse-git-engine` re-exports the remote and rewrite barrel items and their port types at its root; `tests/facade.rs` checks all five barrels, `tests/facade_int.rs` builds every engine from the root factories on real git.
- **Rewrite goldens** re-record through `gitaverse_testing::golden` with `GOLDEN_RECORD=1`, and a real-git test shows the recorder reproduces all 18 inputs.
- **Non-UTF-8 discovery.** git runs in the original directory (also after the redo from a `.git` directory); a Unix real-git test covers it; `PARITY.md` says what the lossy `RepositoryInfo` means.
- **Git versions.** `merge_int::honours_an_explicit_merge_base` asserts the engine's `Unsupported` on git older than 2.40 instead of failing; the git 2.39 and latest runs are a CI matrix job.
- **Network operations.** `GitCliRemoteEngineDeps::spawn` (a host `TaskSpawner`) runs a background driver, so git's pipes drain and the post-kill stale-lock cleanup runs even when the host drops `progress` and `result` (real-git test); the ports documentation no longer promises more than the default gives. On POSIX the askpass helper binary is `GIT_ASKPASS` itself (timeout in the environment), so no freshly written launcher is executed and the `ETXTBSY` race is gone (the test retry is removed). The askpass handler's panic boundary is listed in coding standards §5.6.
- **Blame parity counts** report the 3 cases made only of typed rows as waived.
- **Benchmarks.** The bench protocol and harness moved to `gitaverse_test_support::bench`; `graph.bench.ts`, `graph-record-parser.bench.ts`, `word-diff.bench.ts` and `graph-source.bench.ts` are protocol benches, and the TS time budgets that tests asserted (10k tags in 1 s, 10k fixture commits in 10 s, blame parse 5 s and 30 s) are bench targets; the gating tests lost those timing assertions (ADR-0003).
- **Shared helpers.** `gitaverse-testing`'s integration tests use `RepoFixture` and `Repo::snapshot()`; `gitaverse-git-exec`'s `tests/common` uses `real_os` and `RepoFixture`; `gitaverse-git-parsers`'s fixture builder is gone and its corpus lives in `gitaverse_git_fixtures::parsers_corpus` (xtask no longer compiles another crate's tests with `#[path]`; the re-recorded corpus is byte-identical); `PathApi` moved into `gitaverse-git-exec`; `git-rewrite` uses `gitaverse_git_read::internal::PortFs`.
- **No-I/O lint.** `kernel`, `domain`, `patch`, `graph`, `ports` and `git-parsers` have a `clippy.toml` with the `disallowed-methods`/`disallowed-types` list; their test files that read goldens or run git opt out per file.
- **Documents.** This plan (§2 recounts, §3 rows and rules, §4 homes, §5 status), the coding standards (§3, §5.6, §8, §10, §11) and every touched `PARITY.md`.
- **Found while closing the gaps.** The bench harness's median of an even sample count could round below the minimum (fixed in `gitaverse_test_support::bench`, pinned by a test). Under `cargo llvm-cov` the instrumented askpass helper writes a `.profraw` file into its working directory, which two askpass tests counted as a file the prompt created; they now ignore profiles, so the CI coverage job can run them. The new `ports` consolidation code was below its 95% gate (93.3%) until 4 tests of the trait defaults and `Debug` forms were added (99.1%).

### Open items

- **Git matrix not run here.** Only git 2.43.0 is installed, and building git from source was not permitted in this session; the `rust-git-matrix` CI job (2.39.5, 2.56.0) will be the first run. Version-dependent cases are expected to pass or assert `Unsupported` (as `honours_an_explicit_merge_base` does), but a failure there is possible.
- **Windows and macOS runs.** The code compiles and passes clippy for both; no test has run there (wave 3 gate). On Windows the askpass listener is token-protected loopback TCP, not a named pipe (`std` and `async-io` have none without `unsafe`); it is documented in `gitaverse-git-remote/PARITY.md`. Still open after wave 3: it needs a listener port and a named-pipe crate (see [Wave 3 status](#wave-3-status), open items).
- **Background driver is opt-in.** Without `GitCliRemoteEngineDeps::spawn` a network command advances only while a handle is polled and dropping both skips the lock cleanup; hosts (wave 5) must pass their spawner.
- **Kill-liveness bounds.** `real_os_int` (30 s) and `mergetool_int` (10 s) still assert that a kill ended a long sleep within a generous bound; they are liveness checks, not performance budgets.
- **Remaining duplication.** `gitaverse-git-exec/src/test_support` keeps wave-1 copies of fakes that `gitaverse-testing` also has, and the patch conflict-corpus runner does not use `RepoFixture` yet.
- `rustup` targets `x86_64-pc-windows-gnu` and `aarch64-apple-darwin` were installed locally for the cross-checks.

## Wave 3 status

Recorded on 2026-10-26 after the parity audit of the adapter crates and the fixes that closed its gaps. Measured on Linux with git 2.43.0, gpg 2.4.4, OpenSSH 9.6p1 and Rust 1.99.1. Wave 3 is done; the open items below are runs that could not happen on this machine and decisions outside the adapter crates, not missing ports.

The HTTP client and the file watcher follow [ADR-0005](decisions/0005-http-and-watcher.md), amended during the audit: decision 1 (an authenticated proxy goes through the adapter's own `CONNECT` tunnel) and decision 2 (one shared notify hub per `OsFileWatcher`; a dropped `watch_*` future releases its watches).

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6); a contract suite counts its cases once per binding. Rust tests are the test functions `cargo test -p <crate> -- --list --include-ignored` reports on Linux; in brackets, the tests marked `#[ignore = "real-git"]` because they start real processes (git, gpg, OpenSSH, a pty) or open loopback sockets and file watches. Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests (real-git) | Waived | Status |
|---|---|---|---|---|
| `gitaverse-hosting-common` | 0 (new crate) | 39 (8) | none | Done. The JavaScript built-ins of the six hosting adapters (`Date.parse`, `Number`, `encodeURIComponent`, `decodeURIComponent`, `String.prototype.trim`, `URLSearchParams`, `btoa`) against V8 reference tables, JSON readers, backoff, the loopback test server and client |
| `gitaverse-adapter-os` | 256 (216 call sites) | 247 (61) | 11: 3 type-level, 3 parcel-only watcher cases, the 5 second-backend runs of the watcher integration suite (one backend per platform) | Parity on Linux. Spawner (process groups, kill tree with SIGKILL escalation), file system, two-level watcher, clock, env, JSON document store, HTTP client (proxy tunnel, custom CA, redirects), log sinks |
| `gitaverse-adapter-gpg` | 128 (95 call sites) | 115 (16) | 1: closed `GpgAlgorithm` enum | Parity. Real-gpg tests use a temporary `HOME` and `GNUPGHOME` |
| `gitaverse-adapter-credentials` | 246 | 217 (40) | 3: rows Rust types cannot express | Parity. The shared `credential_store` contract runs against `InMemorySessionStore` and real git; the ADR-0002 environment allowlist matches `git-exec` |
| `gitaverse-adapter-pty` | 58 (45 call sites) | 56 (11) | 4: sizes a `u16` cannot hold | Parity on Linux (`portable-pty`) |
| `gitaverse-adapter-git-bundled` | 23 (21 call sites) | 24 (4) | none (the `Object.isFrozen` sub-assertion is dropped) | Parity |
| `gitaverse-adapter-hosting-github` | 363 (267 plus 6 contract bindings) | 303 (22) | none (TS-only rows inside 2 cases) | Parity |
| `gitaverse-adapter-hosting-gitlab` | 214 | 246 (26) | 2: TypeScript-only mechanics | Parity, except the `delete_branch` tri-state (open items) |
| `gitaverse-adapter-hosting-bitbucket-cloud` | 189 | 200 (27) | 4 | Parity |
| `gitaverse-adapter-hosting-bitbucket-dc` | 219 | 170 (5) | none (typed inputs inside 1 case) | Parity |
| `gitaverse-adapter-hosting-azure` | 394 | 336 (25) | 1: `hosting-types.test.ts` (type-level) | Parity |
| `gitaverse-adapter-hosting-gitea` | 244 | 263 (7) | none | Parity |

Every hosting adapter binds the shared `hosting_provider` contract with the same subjects as its TS binding (anonymous, bad token, rate-limited, mutable, issues), on recorded fixtures through `FakeHttpClient` and, where TS did, over a loopback server; never against a live endpoint. Each local binding macro has a guard test against `gitaverse_testing::contracts::hosting_provider::CASES`.

Wave-2 crate changed by the audit: `gitaverse-testing` (`credential_store_contract!` accepts attributes such as `#[ignore = "real-git"]`; the existing call form still works).

### Gate results

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` and `--target aarch64-apple-darwin` | pass. `ring` (rustls, under `adapter-os`) compiles C, so the cross check needs a C cross compiler: `zig cc` behind a wrapper set as `CC_<target>`/`AR_<target>` (the `rust-cross` CI job now installs it). The Windows and macOS code paths compile and lint clean; they were not run |
| `cargo test --workspace -- --include-ignored` (real git 2.43.0, gpg 2.4.4, OpenSSH 9.6p1) | pass: 5,706 tests, 0 failures; 2,216 of them in the twelve wave-3 crates. Each adapter crate also passed twice on its own in the audit, and the hosting socket tests 40 times without a flake |
| The hosting contract suite for all six providers on recorded fixtures | pass |
| `cargo xtask check-crate-graph --strict` | pass: 29 crates, 370 dependency declarations, 0 errors, 0 warnings |
| `cargo xtask check-traceability --strict` | pass: 137 features targeted at <= 0.6, 0 without an owner row |
| Line coverage, `cargo llvm-cov` over the workspace with the real-git tests, test-only modules excluded | gate met (85% for adapters): hosting-common 98.04%, adapter-os 93.87%, adapter-gpg 97.23%, adapter-credentials 95.64%, adapter-pty 91.14%, adapter-git-bundled 94.89%, hosting-github 98.27%, hosting-gitlab 98.46%, hosting-bitbucket-cloud 97.60%, hosting-bitbucket-dc 98.17%, hosting-azure 96.95%, hosting-gitea 98.24%. The wave-1 (95%) and wave-2 (85%) gates still pass |
| Branch coverage, mutation score | not measured (nightly toolchain; `cargo-mutants` is required before the TypeScript packages are deleted) |
| CI | `.github/workflows/check.yml`: `rust-coverage` gates the twelve wave-3 crates at 85%; `rust-cross` installs `zig` as the C cross compiler; the new `rust-os-matrix` job runs the `adapter-os`, `adapter-pty` and `adapter-git-bundled` tests, real-OS tests included, on `windows-latest` and `macos-latest` |

### Audit gaps closed

- **Proxy credentials.** `ureq` sent the proxy URL's user info still percent-encoded (`p%40ss` instead of `p@ss`). `adapter-os` now opens the `CONNECT` tunnel itself (`src/http_proxy.rs`) and decodes the credentials as undici does (`decodeURIComponent`, sent only when both parts are non-empty; undecodable ones are `InvalidArgument`); proxy URL errors show the redacted URL. Loopback tests cover decoded credentials and an `https` tunnel.
- **Dropped watch futures.** A `watch_git_dir` or `watch_worktree` future dropped while starting leaked its OS watches in the shared notify hub; the release is now built on the pool thread, so dropping the future closes the watches (unit test for the git-dir, Linux tree and Darwin recursive cases).
- **Blocking in a future.** `OsHttpClient` reads the CA file on the `blocking` pool, and an agent built after `dispose()` is not kept.
- **SIGKILL escalation.** The escalation timer holds the clock until it fires, so a process group that ignores SIGTERM is killed even when the spawner and the handles are dropped first (a test that failed before the fix).
- **`decodeURIComponent` and `trim`.** One strict implementation of each in `gitaverse_hosting_common::js` (ADR-0005 decision 4) replaces four `trim` copies and two decoders; Bitbucket DC's decoder accepted `%+5` where V8 throws.
- **Timing assertions.** Three hosting socket tests lost their wall-clock upper bounds (coding standards §10): they assert the cancellation or `Timeout` code and the number of requests that reached the server.
- **Contract guards.** The GitLab and Azure loopback bindings got the `CASES` guard test the other bindings have; credentials binds the shared `credential_store_contract!` with `#[ignore = "real-git"]` instead of a local copy.
- **Dependencies.** Unused or misplaced dependencies removed or moved to dev-dependencies in credentials, git-bundled, pty, github and gitea; §3 rows rewritten (adapter-os, gpg and credentials split, pty, git-bundled, hosting-*); `check-crate-graph --strict` has no warnings.
- **Documents.** ADR-0005 amended (decisions 1 and 2); every `PARITY.md` has the final counts; credentials records its stderr-overflow deviation (TS threw a `RangeError`); Bitbucket Cloud's ignored-test count corrected; this plan (§2 counts, §3 rows, §5 status).
- **Found while integrating.** Under `cargo llvm-cov` the instrumented test child sets `__LLVM_PROFILE_RT_INIT_ONCE` in its own environment, which `passes_env_verbatim_nothing_is_inherited_from_the_parent` counted as inherited; the test now ignores that variable, so the CI coverage job can run it. The instrumented children also leave `.profraw` files in their working directories (ignored by `.gitignore`; removed after the local run).

### Open items

- **Windows and macOS runs.** No test has run on Windows or macOS: `taskkill /T`, ConPTY exit and kill, FSEvents path translation, recursive `ReadDirectoryChangesW`, `waitid(WNOWAIT)` on macOS and the `mklink /J` junction path are untested. The `rust-os-matrix` CI job will be the first run, and the `zig` step of `rust-cross` has only been run locally (zig 0.17.0). This is the remaining part of the wave 3 gate.
- **Windows askpass named pipe.** The askpass transport is still token-protected loopback TCP on Windows. A named pipe needs a listener port (or a listener abstraction in `adapter-os`) and a crate such as `interprocess`; this is a decision for the next wave's orchestrator.
- **GitLab `delete_branch` tri-state.** `HostedMergeSpec::delete_branch` in `gitaverse-ports` is a `bool` where TS has `deleteBranch?: boolean`. GitLab no longer sends `should_remove_source_branch: false`, so merging with the box unchecked deletes the branch when the merge request has its own "delete source branch" flag set. Either make the field `Option<bool>` (all six adapters) or record the decision in `gitaverse-ports/PARITY.md`. GitLab's `PARITY.md` states the effect.
- **`RecordingLogger` and the tracing callsite cache.** With one registered dispatcher, a callsite first hit on another thread can be cached as "never", so `gitaverse_testing::RecordingLogger` may miss records under parallel tests. `adapter-os` and `adapter-git-bundled` work around it locally; the shared fix belongs in `gitaverse-testing`. No failure was seen in any run.
- **`hosting_provider_contract!` attribute slot.** It cannot take `#[ignore = "real-git"]`, so four hosting crates keep a local binding macro (each with a `CASES` guard). Adding the slot, as was done for `credential_store_contract!`, would remove them.
- **ureq internals.** The proxy tunnel uses ureq's `unversioned` connector and resolver API; a ureq upgrade must re-run the proxy tests.
