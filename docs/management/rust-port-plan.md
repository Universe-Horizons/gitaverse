# Rust port plan

> Much of this page is the history of the 2026 TypeScript-to-Rust port. The crate map of section 2 and the crate dependency table of section 3 are current: the workspace check `cargo xtask check-crate-graph` reads them, so update them when you add a crate or a dependency.

How the TypeScript code base moves to Rust, crate by crate, per [ADR-0004](decisions/0004-rust-and-gpui.md). This page maps every TypeScript package to its Rust crate and sets the crate dependency graph, the waves, how parity is measured and when a TypeScript package may be deleted. The rules for writing the Rust code are in [rust-coding-standards.md](../documentation/rust-coding-standards.md). Last updated: 2026-10-27 (**the TypeScript implementation is retired**: `packages/`, `apps/` and the Node tooling were deleted on 2026-10-27, see [TypeScript retirement](#typescript-retirement); waves 1 to 6 integrated, see [Wave 1 status](#wave-1-status), [Wave 2 status](#wave-2-status), [Wave 3 status](#wave-3-status), [Wave 4 status](#wave-4-status), [Wave 5 status](#wave-5-status) and [Wave 6 status](#wave-6-status); the wave 3 decisions are in [ADR-0005](decisions/0005-http-and-watcher.md)).

## 1. Principles

- **Side by side until parity** (done). The TypeScript packages under `packages/` and `apps/desktop` stayed in place, untouched, and kept passing their tests while the Rust crates were built. Nothing under `packages/` or `apps/` changed during a port, except bug fixes, and each of those also got a Rust test. Once every crate had reached parity, the whole TypeScript tree was deleted on 2026-10-27 ([TypeScript retirement](#typescript-retirement)); the repository is Rust only.
- **Port, do not redesign.** Each crate implements the same behaviour, error codes and invariants as its TypeScript source ([architecture.md](../documentation/architecture.md), ADR-0002, the ADR-0002 env amendment). Changes are limited to what Rust idioms require (see the naming map in the coding standards). Any behaviour change needs an ADR or an entry in the crate's `PARITY.md`.
- **Same tests, same corpora.** Every TypeScript test case is ported or explicitly waived (section 6). Golden corpora were read in place from `packages/**/__golden__/` during the port; they now live in `crates/<crate>/tests/golden/` (section 6).
- **Git CLI only.** No `git2` or `gix`. The runner and parsers are ported.
- **One crate per directory, one owner per crate.** A porting agent edits only `crates/gitaverse-<name>/`. Root files (`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `.cargo/config.toml` and its aliases, the npm scripts while they existed) and this plan are changed by the orchestrator at the integration step. A crate that needs a new third-party dependency declares it in its own `Cargo.toml` with an exact version, and the orchestrator moves it into `[workspace.dependencies]` at integration.

## 2. Crate map

All crates live in `crates/gitaverse-<name>/` and are named `gitaverse-<name>`. Layers are those of [architecture.md §3](../documentation/architecture.md#3-layering). Test counts are the `it(...)`/`test(...)` call sites in the TypeScript source on 2026-10-25. They are the parity baseline, recounted exactly by each porter (section 6). For the wave-1 and wave-2 rows the table shows the porters' recounts: the first count only matched calls at the start of a line and missed multi-line `it.each` tables. The wave-3 rows show the call sites (the porter's recount where its `PARITY.md` gives one, otherwise the first count) and, in brackets, the cases. The wave-4 rows show the scaffold's call-site count per module directory (2,553 for `packages/application` in all; an `it.each` table counts once), which each porter recounts. The wave-5 rows show the wave-5 scaffold's call-site count (its regular expression also counts `it.skipIf`/`it.runIf` calls, so some rows are higher than the first count), which each porter recounts. The number of cases (every `it.each` row counted) is in each crate's `PARITY.md` and in the [Wave 1 status](#wave-1-status), [Wave 2 status](#wave-2-status), [Wave 3 status](#wave-3-status) and [Wave 4 status](#wave-4-status) tables.

| TypeScript source | TS tests | Rust crate | Layer | Wave | Notes |
|---|---|---|---|---|---|
| `packages/kernel` | 226 | `gitaverse-kernel` | L0 | 1 | `Release` handles become RAII guards. `AbortSignal` and the signal helpers become `CancellationToken`. `Logger` becomes the `tracing` facade; `createLogger` and `LoggerSink` become the kernel `RedactingSubscriber` and `LogSink`, which hosts install so every record is redacted (sinks move to adapters and hosts) |
| `packages/domain/src/model` | 188 (model and text) | `gitaverse-domain` | L1 | 1 | Branded strings become newtypes. Records become plain structs with `serde::Serialize` |
| `packages/domain/src/text` | (above) | `gitaverse-domain` (module `text`) | L1 | 1 | Encoding, EOL, MIME sniffing, Myers, word and intraline diff |
| `packages/domain/src/patch` | 204 (patch and conflicts) | `gitaverse-patch` | L1 | 1 | Oracle tests against real `git apply` |
| `packages/domain/src/conflicts` | (above) | `gitaverse-patch` (module `conflicts`) | L1 | 1 | Oracle tests against real `git merge-file` |
| `packages/domain/src/graph` | 140 | `gitaverse-graph` | L1 | 1 | Typed arrays become `Vec<u32>`, `Vec<u8>` and `Box<[u8]>`. ASCII goldens in `tests/golden/graph` (from `domain/src/graph/__golden__`) |
| `packages/ports` | 42 | `gitaverse-ports` | L2 | 1 | Traits only. Type-level tests become compile checks |
| `packages/git-cli-parsers` | 247 | `gitaverse-git-parsers` | L4 (pure) | 1 | No I/O. Golden corpora under `tests/golden/*/git-2.43.0` (from `src/*/__golden__`) |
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
| `packages/application/src/session` | 211 | `gitaverse-app-session` | L3 | 4 | TS module M-12. Depends on no other module |
| `packages/application/src/appstate` | 98 | `gitaverse-app-appstate` | L3 | 4 | TS module M-15. Depends on no other module |
| `packages/application/src/commands` | 130 | `gitaverse-app-commands` | L3 | 4 | TS module M-18. Depends on `session` |
| `packages/application/src/queries` | 151 | `gitaverse-app-queries` | L3 | 4 | TS module M-17. Depends on `session` |
| `packages/application/src/settings` | 375 | `gitaverse-app-settings` | L3 | 4 | TS module M-43. Depends on `appstate` |
| `packages/application/src/terminal` | 60 | `gitaverse-app-terminal` | L3 | 4 | TS module M-47. Depends on `session` |
| `packages/application/src/local` | 204 | `gitaverse-app-local` | L3 | 4 | TS module M-20. Depends on `commands`, `queries`, `session` |
| `packages/application/src/signing` | 106 | `gitaverse-app-signing` | L3 | 4 | TS module M-21. Depends on `commands`, `session` |
| `packages/application/src/maintenance` | 109 | `gitaverse-app-maintenance` | L3 | 4 | TS module M-49. Depends on `commands`, `session` |
| `packages/application/src/search` | 146 | `gitaverse-app-search` | L3 | 4 | TS module M-42. Depends on `commands`, `queries`, `session` |
| `packages/application/src/remote` | 256 | `gitaverse-app-remote` | L3 | 4 | TS module M-27. Depends on `commands`, `local`, `session` |
| `packages/application/src/rewrite` | 225 | `gitaverse-app-rewrite` | L3 | 4 | TS module M-31. Depends on `commands`, `queries`, `session` |
| `packages/application/src/files` | 185 | `gitaverse-app-files` | L3 | 4 | TS module M-45. Depends on `commands`, `session` (its tests use the `local` fixtures) |
| `packages/application/src/integrations` | 184 | `gitaverse-app-integrations` | L3 | 4 | TS module M-33. Depends on `commands`, `local`, `remote`, `session` |
| `packages/application/src/workspaces` | 113 | `gitaverse-app-workspaces` | L3 | 4 | TS module M-44. Depends on `commands`, `integrations`, `local`, `queries`, `remote`, `session` |
| `packages/application/src/index.ts` | 0 | `gitaverse-application` | L3 | 4 | Facade: re-exports the fifteen `gitaverse-app-*` crates as modules named after their directories and their root items at its root, as the TS barrel does (`export *`). Hosts and the API depend on it, not on the parts. The module split follows the TS imports (section 5, wave 4); zod persisted-document schemas become serde types with explicit versions and migrations ([rust-coding-standards.md §13](../documentation/rust-coding-standards.md#13-application-layer)) |
| `packages/application-testing` | 72 | `gitaverse-application-testing` | test | 4 | Scenario DSL, `create_test_session`, `real_git_engine_factory`, `real_clock`; feature `local`: `open_local_stack`. Also hosts the `__fixtures__` that application modules share with the tests of the modules above them, one module per source module behind a feature of the same name (`commands`, `queries`, `local`, `remote`) |
| `packages/api` | 178 | `gitaverse-api` | L5 | 5 | TS module M-19. Envelope, DTOs (serde plus `Validate` instead of zod), the method registry (`Method`/`Event` marker types, `MethodGroup`), `ApiServer`, `ApiClient`, the read and app-state groups and the `log` event bridge. The in-process transport passes typed values without serialisation; the channel transport (JSON frames over `async-channel`) replaces `MessagePortTransport` and is the frame format of the later stdio JSON-RPC transport ([rust-coding-standards.md §14](../documentation/rust-coding-standards.md#14-api-layer)) |
| `packages/api-local` | 119 | `gitaverse-api-local` | L5 | 5 | Method group `local` (M-24): commands, undo journal, local services |
| `packages/api-remote` | 151 | `gitaverse-api-remote` | L5 | 5 | Method group `remote` (M-28) |
| `packages/api-rewrite` | 109 | `gitaverse-api-rewrite` | L5 | 5 | Method group `rewrite` (M-32) |
| `packages/api-hosting` | 146 | `gitaverse-api-hosting` | L5 | 5 | Method group `hosting` (M-40) |
| `packages/api-productivity` | 181 | `gitaverse-api-productivity` | L5 | 5 | Method group `productivity` (M-48) |
| `packages/host-node` (except `src/cli` and `bin.ts`) | 125 | `gitaverse-host` | L6 | 5 | TS module M-23. `create_core()` composition root on the embedder's spawner, config, feature wiring, doctor, maintenance and diagnostics methods, the method and event re-exports of every group (TS `HostMethods`), graceful shutdown, the end-to-end flows of `src/__e2e__`. Feature `test-support`: the fixture helpers the CLI tests share |
| `packages/host-node/src/cli` and `bin.ts` | 83 | `gitaverse-cli` | L6 | 5 | Binary `gitaverse-core` on `clap` (replaces commander); `serve` reaches the core over the channel transport instead of a worker thread and `MessagePort` |
| `apps/desktop/src/{model,state,data}`, `shared/bridge.ts` | 146 | `gitaverse-ui-model` | UI | 6 | UI-agnostic view model: types, graph, diff, merge and rebase models, fuzzy finder, demo data, the store with every user action, the keyboard map and the `GitBridge` contract (the store's real-repository backend). No GPUI, no I/O (a pure crate). Tested without a window. The scaffold ported the types, the bridge contract, the state types and the store plumbing (rust-coding-standards.md §15) |
| `apps/desktop/electron/repo` (`layout.ts`, `service.ts`) and the repository handlers of `electron/main.ts` | 25 | `gitaverse-ui-repo` | UI | 6 | The real-repository backend: `RepoService` over the core's in-process client (`gitaverse-host`, `gitaverse-api`) and the pure Universe layout. Implements the repository half of `GitBridge` in process, replacing Electron IPC. No GPUI |
| `apps/desktop/src/styles` (`tokens.css`, `app.css`), `components/Icon.tsx`, `src/state/context.tsx` | 0 | `gitaverse-ui-theme` | UI | 6 | GPUI theme (dark, light, high contrast from the CSS tokens), the embedded Geist fonts (SIL OFL), icons and shared widgets, and `StoreHandle`, the entity every view observes the store through |
| `apps/desktop/src/components/graph` | 3 (+5 window cases) | `gitaverse-ui-graph` | UI | 6 | The Universe canvas: lanes, stars, edges, tooltips, search, zoom, lane drag and drop; virtualised, one accessible row per commit |
| `apps/desktop/src/components/{panels,TitleBar,Toolbar,StatusBar,RebaseBanner}` | 0 (+10 window cases) | `gitaverse-ui-panels` | UI | 6 | Title bar and tabs, toolbar, status bar, operation banner, left panel (tree), right panel (commit details, working changes and commit form, conflicts, pull request) |
| `apps/desktop/src/components/diff` | 0 (+3 window cases) | `gitaverse-ui-diff` | UI | 6 | Diff view (unified, split, word highlights, hunk and line staging) and the 3-pane merge tool |
| `apps/desktop/src/components/{overlays,modals}` | 0 (+12 window cases) | `gitaverse-ui-overlays` | UI | 6 | Command palette, context and drop menus, start and loading screens, toasts, every dialog |
| (none: Rust addition) | 0 | `gitaverse-ui-imagination` | UI | 6 | Imagination, a sketchbook per repository in its own tab: pen and mouse drawing (tiny-skia), layers, canvas navigation, a gallery of drawings grouped into ideas, stored as deterministic vector JSON in the repository's committed `.imagination/` folder. A view crate: its file access is the view model's `imagination::ImaginationFs`, which `gitaverse-ui-repo` implements over `FileSystemPort` and `gitaverse-desktop` injects; its canvas keys are the view model's `keyboard::imagination`. Pen pressure on X11 through an `XInput2` side channel (x11rb) beside GPUI, and on macOS through an `NSEvent` local monitor (`gitaverse-ui-macos-pen`) |
| (none: Rust addition) | 0 | `gitaverse-ui-macos-pen` | UI | 6 | The AppKit pen monitor of Imagination: an `NSEvent` local monitor that reports tablet pressure (the tablet point's own 16 bits, read from the event's `CGEvent`, beside `NSEvent`'s), tilt and proximity for GPUI's window and returns each event unchanged. The one crate allowed unsafe code ([ADR-0008](decisions/0008-macos-pen-unsafe-exception.md)); only the event types and the choice between the two pressures on other platforms |
| (none: Rust addition) | 0 | `gitaverse-imagination-mcp` | tool | 6 | The MCP server `gitaverse-imagination-mcp` (JSON-RPC 2.0 over stdio): an AI agent draws in Imagination through its own `Editor` input path, renders through its viewport and saves into a repository's `.imagination/` folder. Headless (links GPUI through `ui-imagination`, opens no window); files through `ImaginationFs` over `std::fs` |
| (none: Rust addition) | 0 | `gitaverse-arch-model` | L1 | 6 | The repository architecture model ([ADR-0009](decisions/0009-repository-architecture.md)): the typed, versioned model (systems, containers, components, data, relations, environments, pipelines, flows), stable ids, evidence, the detectors' facts, the tone of a part (which of the ten kinds colours it), `diff`, validation, canonical JSON and the saved document `.gitaverse/architecture.json`. A pure crate |
| (none: Rust addition) | 0 | `gitaverse-arch-manifests` | L1 | 6 | Architecture detectors for structure and deployment: packages and workspaces (Cargo, npm, pnpm), deployables, Dockerfiles, compose files, Procfiles, hosting files and CI workflows, as facts with evidence. A pure crate |
| (none: Rust addition) | 0 | `gitaverse-arch-code` | L1 | 6 | Architecture detectors for source code: the catalogue of known external systems, dependency, import, host and configuration-name matchers, entry points and schema readers (Prisma, SQL). Names of configuration variables only, never values. A pure crate |
| (none: Rust addition) | 0 | `gitaverse-arch-detect` | L1 | 6 | The architecture discovery pipeline: the walk rules, `plan` (which files to read within budgets), `assemble` (facts to a canonical model with stable ids) and `discover`. A pure crate |
| (none: Rust addition) | 0 | `gitaverse-arch-export` | L1 | 6 | The architecture export: six Mermaid diagrams in colour with a legend, the optional "What changed" section, the Markdown document with evidence, the README splice and a lint of the Mermaid blocks. A pure crate |
| (none: Rust addition) | 0 | `gitaverse-app-architecture` | L3 | 4 | The architecture of a repository or a folder ([ADR-0009](decisions/0009-repository-architecture.md)): `ArchitectureService` reads the folder's tree through the ports, runs discovery on the blocking pool, reads and writes the saved model `.gitaverse/architecture.json` (only when asked), plans and writes the Mermaid export (only when asked) and reads the cited lines of an evidence. Re-exports the model crate, so the layers above reach it through the facade |
| (none: Rust addition) | 0 | `gitaverse-api-architecture` | L5 | 5 | The `architecture` method group over `ArchitectureService`: discovery, the saved model, the export and excerpts, with the application's records (the model included) returned as they are |
| (none: Rust addition) | 0 | `gitaverse-ui-architecture` | UI | 6 | The Architecture view of a repository or folder tab: the outline, the diagrams in the colours of the ten kinds with their legend, and the details of a part with its evidence. A view crate |
| `apps/desktop/src/{App,main}.tsx`, `apps/desktop/electron/main.ts` | 0 (+9 window cases) | `gitaverse-desktop` | UI | 6 | The `gitaverse` binary on GPUI and GPUI Kit (exact `gpui-pre` and `gpui-component` pins, rust-coding-standards.md §15.7): window, tabs, keyboard dispatch, `create_core` on GPUI's background executor, folder picker, recent list, dropped folders, command-line paths, `--smoke-test`. Electron main, preload and IPC are replaced by in-process calls. Packaging with cargo-packager (later in the wave). The 39 whole-window cases of `App.test.tsx` (30) and `AppReal.test.tsx` (9) are split by the view they mainly exercise; each owner ports its cases as GPUI view tests (the "window cases" in brackets) |

Dropped, with no crate: `adapter-gix` (M-51, deferred in TS, out of scope by ADR-0004), `MessagePortTransport` (replaced by the channel transport of `gitaverse-api`), the Electron security layer (sandbox, CSP, IPC allowlist, fuses) and `vitest`/ESLint/Prettier/Stryker configuration (replaced by `cargo test`, clippy, rustfmt and `cargo-mutants`).

## 3. Crate dependency graph

Dependencies point downwards only, as in [architecture.md §4](../documentation/architecture.md#4-crate-map-and-dependency-rules). Cargo rejects cycles. `cargo xtask check-crate-graph` reads every crate's dependencies from `cargo metadata` and enforces the table below and the rules under it, test crates and dev-dependencies included. Errors: a workspace edge the crate's row does not list, a workspace dev-dependency that is neither listed nor a test crate, a test crate outside `[dev-dependencies]` of a production crate, an engine crate without the dev-dependencies the rules below require, an I/O crate in a pure crate, a banned crate (`git2`, `gix`, `tokio`, `async-std`, `async-trait`) declared by a workspace crate or anywhere in the resolved dependency graph (`cargo metadata` with dependencies, every platform), and a crate without a row. A third-party dependency (normal, build or dev) that its row does not mention is a warning (an error with `--strict`). The gate (`cargo xtask check`) runs `cargo xtask check-crate-graph --strict`. The check parses this page, so keep the shapes it reads: backticked crate names in the first column (`` `-credentials` `` continues the previous name, `-*` is a prefix pattern), comma-separated short names or `none`, `as` another crate, `every production crate`, `(and its parts)` or `(dev)` in the third, `(dev: ...)` in the fourth, and the wording of the test-crate, engine dev-dependency and no-I/O rules.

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
  hcommon --> claude[gitaverse-adapter-claude]
  claude --> host
  hosting --> host
  exec --> bundled[gitaverse-adapter-git-bundled]
  ports --> appmods[gitaverse-app-*]
  patch --> appmods
  graph --> appmods
  appmods --> application[gitaverse-application]
  application --> api[gitaverse-api]
  api --> apiGroups[gitaverse-api-*]
  apiGroups --> host[gitaverse-host]
  engine --> host
  adapters --> host
  host --> cli[gitaverse-cli]
  kernel --> uimodel[gitaverse-ui-model]
  changemap[gitaverse-change-map] --> uimodel
  changemap --> evidence[gitaverse-code-evidence]
  evidence --> appmods
  uimodel --> uirepo[gitaverse-ui-repo]
  host --> uirepo
  uimodel --> uitheme[gitaverse-ui-theme]
  uitheme --> uiviews[gitaverse-ui-graph, -panels, -diff, -overlays]
  uitheme --> uiimagination[gitaverse-ui-imagination]
  macospen[gitaverse-ui-macos-pen] --> uiimagination
  uiviews --> desktop[gitaverse-desktop]
  uiimagination --> desktop
  uiimagination --> imaginationmcp[gitaverse-imagination-mcp]
  uirepo --> desktop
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
| `gitaverse-adapter-claude` | 3 | kernel, ports, hosting-common (backoff, cancellable sleep, the loopback test server), adapter-os (dev: the TLS client of the manual smoke example, and the real process spawner and clock the CLI tests run a fake `claude` with) | serde_json, tracing, futures-lite (the CLI backend reads the child's output streams) (dev: smol, tempfile). Rust addition (Analyse with Claude, S3; ADR-0007): the two `LanguageModelPort` backends, the Claude Code CLI (`claude -p` through `ProcessSpawnerPort`, the default) and the Anthropic Messages API (raw HTTP through `HttpClientPort`) |
| `gitaverse-adapter-keyring` | 3 | kernel, ports | keyring (3.6.3, no default features; per target: `async-secret-service`, `async-io` and `crypto-rust` on Linux, the pure-Rust zbus Secret Service stack with no libdbus, OpenSSL or vendored C; `apple-native` on macOS; `windows-native` on Windows; MIT OR Apache-2.0, zbus MIT), blocking (keychain calls off the executor), tracing (dev: futures-lite). Rust addition (S3; ADR-0007): `SecretStorePort` over the OS keychain, lazy and with an injectable credential builder |
| `gitaverse-app-session` | 4 | kernel, domain, ports, adapter-os (dev) | async-lock, futures-lite, serde, tracing. `RepoLock` is a `std::sync::Mutex` with its own waker map (dev: proptest, serde_json, smol) |
| `gitaverse-app-appstate` | 4 | kernel, graph, ports, domain (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-commands` | 4 | kernel, domain, ports, app-session | futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-queries` | 4 | kernel, domain, graph, ports, app-session | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-settings` | 4 | kernel, domain, ports, app-appstate, change-map (the glob patterns of `ui.diffLayers`), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-terminal` | 4 | kernel, domain, ports, app-session | serde, tracing (dev: futures-lite, proptest, serde_json, smol) |
| `gitaverse-app-local` | 4 | kernel, domain, patch, ports, app-commands, app-queries, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-signing` | 4 | kernel, domain, ports, app-commands, app-session, git-engine (dev), adapter-os (dev) | serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-maintenance` | 4 | kernel, domain, ports, app-commands, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, regex (the credential patterns of the diagnostics sanitizer), serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-search` | 4 | kernel, domain, ports, app-commands, app-queries, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing, unicode-normalization (NFC of labels and queries) (dev: proptest, smol) |
| `gitaverse-app-remote` | 4 | kernel, domain, ports, app-commands, app-local, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-rewrite` | 4 | kernel, domain, patch, ports, app-commands, app-queries, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-files` | 4 | kernel, domain, ports, app-commands, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-app-integrations` | 4 | kernel, domain, graph, ports, app-commands, app-local, app-remote, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing, unicode-normalization and unicode-properties (NFKD folding and letter, number and mark classes of branch and fork remote names) (dev: proptest, smol) |
| `gitaverse-app-workspaces` | 4 | kernel, domain, ports, app-commands, app-integrations, app-local, app-queries, app-remote, app-session, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing, unicode-normalization (dev: proptest, smol) |
| `gitaverse-app-analysis` | 4 | kernel, domain, ports, app-session, app-settings, change-map, code-evidence | async-lock, futures-lite, regex (the credential rules), serde, serde_json, tracing (dev: smol). Rust addition (Analyse with Claude, S3; ADR-0007): collection, exclusions, the secret choke point, the prompt, validation of the answer, the bounded results cache, consent and the API key; no TypeScript module |
| `gitaverse-app-architecture` | 4 | kernel, domain, ports, app-session, app-settings, app-analysis, change-map, arch-model, arch-detect, arch-export, git-engine (dev), adapter-os (dev) | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol, tempfile). Rust addition (Architecture, ADR-0009); no TypeScript module |
| `gitaverse-application` | 4 | app-session, app-appstate, app-commands, app-queries, app-settings, app-terminal, app-local, app-signing, app-maintenance, app-search, app-remote, app-rewrite, app-files, app-integrations, app-workspaces, app-analysis, app-architecture | none (facade) |
| `gitaverse-application-testing` | 4 | kernel, domain, ports, app-session, app-commands (feature `commands`), app-queries (feature `queries`), app-local (feature `local`), app-remote (feature `remote`), git-engine, git-exec, adapter-os, testing, git-fixtures, test-support | async-lock, futures-lite, serde, serde_json, tracing (dev: proptest, smol, tempfile) |
| `gitaverse-api` | 5 | kernel, domain, graph, ports, application | async-channel (in-process and channel transports), futures-lite, serde, serde_json (with `float_roundtrip`, so wire numbers read back exactly), serde_path_to_error (field paths of structural parameter errors), tracing (dev: proptest, smol) |
| `gitaverse-api-local` | 5 | kernel, domain, ports, application, api | serde, serde_json (dev: proptest, smol) |
| `gitaverse-api-remote` | 5 | kernel, domain, ports, application, api | serde, serde_json (dev: futures-lite, proptest, smol) |
| `gitaverse-api-rewrite` | 5 | kernel, domain, patch, ports, application, api | futures-lite, serde, tracing (dev: proptest, serde_json, smol) |
| `gitaverse-api-hosting` | 5 | kernel, domain, ports, application, api | futures-lite, serde (dev: proptest, serde_json, smol, tracing) |
| `gitaverse-api-productivity` | 5 | kernel, domain, ports, application, api | futures-lite, serde, serde_json, tracing (dev: proptest, smol) |
| `gitaverse-api-analysis` | 5 | kernel, domain, ports, application, api | serde, serde_json (dev: smol). Rust addition (S3): the `analysis` method group |
| `gitaverse-api-architecture` | 5 | kernel, domain, ports, application, api | serde, serde_json (dev: smol). Rust addition: the `architecture` method group |
| `gitaverse-host` | 5 | every production crate | async-channel, async-lock, blocking (the pool "Analyse with Claude" parses files on), futures-lite, getrandom (the OS CSPRNG behind `SecureRandomPort`), serde, serde_json, tracing. No logging crate: installs the kernel `RedactingSubscriber` with the adapter's sinks (dev: proptest, smol, tempfile) |
| `gitaverse-cli` | 5 | host, api, kernel, ports, adapter-os | async-signal (SIGINT and SIGTERM of `serve`), clap, serde (the JSON output types), serde_json, smol (the executor of the binary), tracing (dev: tempfile) |
| `gitaverse-change-map` | 6 | none | none (dev: proptest). Rust addition (change map, board A): path layers, packages, code/test/docs kinds and test pairing with a linear-time glob matcher, shared by `ui-model` and `app-settings`. A pure crate |
| `gitaverse-code-evidence` | 6 | domain, change-map, git-parsers (dev) | syn (`full`, `parsing`, `printing`, `visit`; no default features), proc-macro2 (`span-locations`), serde (with `rc`) (dev: proptest, serde_json). The golden cases keep their changes as `git diff` patches, which the git-parsers dev-dependency reads. Rust addition (Analyse with Claude, S2): the changed symbols of a diff, the links between them and the dependent queries of changed public symbols, extracted deterministically (Rust with syn, a hunk-header fallback for other languages; ADR-0007). A pure crate; its consumer is `app-analysis` |
| `gitaverse-arch-model` | 6 | kernel | serde (with `rc`), serde_json (dev: proptest). Rust addition (Architecture, ADR-0009): the typed architecture model, stable ids, evidence, detector facts, `diff`, canonical JSON and the saved document. A pure crate |
| `gitaverse-arch-manifests` | 6 | kernel, arch-model | toml (spanned tables), yaml-rust2 (no default features), serde_json, regex, roxmltree (dev: proptest). Rust addition: packages, deployables, deployment files and CI workflows as facts. A pure crate |
| `gitaverse-arch-code` | 6 | kernel, arch-model | serde, serde_json (the embedded catalogue), regex (dev: proptest). Rust addition: external systems, env var names, entry points and data entities as facts. A pure crate |
| `gitaverse-arch-detect` | 6 | kernel, arch-model, arch-manifests, arch-code, change-map, arch-export (dev) | none (dev: proptest, serde_json). Rust addition: the discovery pipeline (`plan`, `assemble`, `discover`) and its walk rules; the export is a dev-dependency for the end-to-end goldens and the `discover` example. A pure crate |
| `gitaverse-arch-export` | 6 | kernel, arch-model | none (dev: proptest, serde_json). Rust addition: Mermaid diagrams, the Markdown document, the README splice and the lint. A pure crate |
| `gitaverse-ui-model` | 6 | kernel, domain, change-map, arch-model | tracing (dev: proptest, smol). No GPUI: the toolkit-agnostic view model |
| `gitaverse-ui-repo` | 6 | kernel, domain, ports, ui-model, api, api-local, api-remote, api-rewrite, api-productivity, api-analysis (the parameter types of the method groups the bridge calls; api-analysis for "Analyse with Claude", ADR-0007), api-architecture (Architecture, ADR-0009), application (the enums those parameters use and the analysis records it maps), host, adapter-os (dev), change-map (dev) | futures-lite, async-channel, tracing, serde_json (Imagination's settings arrive as JSON text) (dev: smol, tempfile). No GPUI |
| `gitaverse-ui-theme` | 6 | kernel, ui-model | gpui-pre (crate name `gpui`), gpui-component, async-channel, tracing |
| `gitaverse-ui-graph`, `-panels`, `-diff`, `-overlays` | 6 | kernel, ui-model, ui-theme | gpui-pre (crate name `gpui`), gpui-component, tracing |
| `gitaverse-ui-architecture` | 6 | kernel, ui-model, ui-theme | gpui-pre (crate name `gpui`), gpui-component, tracing. Rust addition: a view crate like the four above |
| `gitaverse-ui-macos-pen` | 6 | none | objc2, objc2-app-kit (`NSEvent`, `NSResponder`, `NSView`, `NSWindow`, and `objc2-core-graphics` for `NSEvent`'s `CGEvent`), block2, objc2-core-graphics (`CGEvent`, `CGEventTypes`: the tablet point's own 16-bit pressure) (macOS only; the versions GPUI's macOS backend already uses) (dev, macOS only: objc2-core-foundation, the `CGPoint` of the tests' synthetic events). Rust addition (Imagination, ADR-0008): the `NSEvent` local monitor, the one crate allowed unsafe code |
| `gitaverse-ui-imagination` | 6 | ui-model, ui-theme, ui-macos-pen, ui-repo (dev), adapter-os (dev) | gpui-pre (crate name `gpui`), gpui-component, tiny-skia (the stroke rasteriser), image (`preview.png` and the frames GPUI paints), serde, serde_json (reads `drawing.json`; the writer is hand-written), thiserror, raw-window-handle (the X11 window id and the macOS view of GPUI's window), x11rb (Linux and FreeBSD: the `XInput2` pen side channel), tracing (dev: futures-lite, gpui-pre-platform, gpui-kit-assets). Rust addition (Imagination): a view crate like the four above; files go through the view model's `ImaginationFs` (no ports dependency), the standalone example writes through `ui-repo`'s `PortImaginationFs` over `adapter-os` |
| `gitaverse-imagination-mcp` | 6 | ui-imagination | tiny-skia (the frames), image (scales the returned picture down and encodes it), serde_json (the JSON-RPC messages, written by hand: no MCP SDK), futures-lite (runs the storage futures, which are ready at once) (dev: tempfile). Rust addition (Imagination for AI agents): a tool crate like `xtask`, never a dependency of the app; it draws only through `ui-imagination`'s editor, rasterizer and viewport |
| `gitaverse-desktop` | 6 | kernel, api, host, adapter-os, ui-model, ui-repo, ui-theme, ui-graph, ui-panels, ui-diff, ui-overlays, ui-imagination, ui-architecture | gpui-pre (crate name `gpui`), gpui-pre-platform (crate name `gpui_platform`), gpui-component, gpui-kit-assets (GPUI Kit's Lucide icons behind the theme's asset source), image (decodes the embedded 64 px window icon for X11, `WindowOptions::icon`), async-channel (requests from the bridge's window half to the foreground), ashpd (Linux only: the file chooser portal asked directly, so the SSH key picker starts in `~/.ssh`, and the settings portal for the system's reduced-motion setting; same version as gpui-pre's), objc2-app-kit (macOS only: the system's reduced-motion setting), tracing (dev: tempfile; gpui-pre-platform's `test-support` and gpui-pre-apple (crate name `gpui_apple`, macOS only) for the capture harness `examples/arch_shots`, which draws the Architecture view off screen: the Metal headless renderer and the Core Text system). Exact pins (rust-coding-standards.md §15.7) |

Rules:

- Test crates (`test-support`, `git-fixtures`, `testing`, `application-testing`) appear only in `[dev-dependencies]` of production crates. Every engine crate (`git-read`, `git-write`, `git-remote`, `git-rewrite`, `git-blame`, `git-engine`) has `git-fixtures`, `testing` and `test-support` as dev-dependencies. A crate may list itself as a dev-dependency to turn on its own `test-support` feature in its integration tests (`git-read`, `git-write`); that is not an edge. An entry marked `(dev)` in the third column (`patch (dev)`) is allowed only in `[dev-dependencies]`. The fourth column lists every third-party dependency: normal and build dependencies outside the `(dev: ...)` remark, dev-dependencies inside it.
- Engine crates may depend only downwards in the engine split: `git-remote` → `git-write`; `git-rewrite` → `git-read`, `git-write`; `git-blame` → `git-read`; `git-engine` → all five. `git-read` and `git-write` do not depend on each other (as in TypeScript), so a helper both need is duplicated (as in TS) or moved down into `git-exec` by agreement, never shared sideways. Engine crates reuse each other's test helpers only through the `test-support` feature of `git-read`/`git-write`, enabled in `[dev-dependencies]`.
- `gitaverse-test-support` depends on no workspace crate, so every crate, the kernel included, can use it without a cycle.
- `kernel`, `domain`, `patch`, `graph`, `ports`, `git-parsers`, `application` and the application module crates (`app-session`, `app-appstate`, `app-commands`, `app-queries`, `app-settings`, `app-terminal`, `app-local`, `app-signing`, `app-maintenance`, `app-search`, `app-remote`, `app-rewrite`, `app-files`, `app-integrations`, `app-workspaces`, `app-analysis`, `app-architecture`), `api` and the method-group crates (`api-local`, `api-remote`, `api-rewrite`, `api-hosting`, `api-productivity`, `api-analysis`, `api-architecture`), `change-map`, `code-evidence`, `arch-model`, `arch-manifests`, `arch-code`, `arch-detect`, `arch-export` and `ui-model` do no I/O and spawn nothing. Only adapters, `git-exec`, `git-engine`, hosts and test crates touch processes, files or the network. The xtask graph check enforces the dependency side (no `async-process`, `async-io` or `notify` in those crates). Each of those crates has a `clippy.toml` whose `disallowed-methods`/`disallowed-types` lists cover `std::fs`, `std::process`, `std::net`, `std::env`, `Instant`/`SystemTime` and thread spawning (rust-coding-standards.md §3).
- Adapters never depend on `application`, the `app-*` crates, `api` or hosts. No core crate depends on GPUI.
- UI crates (wave 6, [rust-coding-standards.md §15](../documentation/rust-coding-standards.md#15-ui-layer)): GPUI (`gpui-pre`, `gpui-pre-platform`, `gpui-component`) appears only in the rows of `ui-theme`, the view crates (`ui-graph`, `ui-panels`, `ui-diff`, `ui-overlays` and the Rust additions `ui-imagination` and `ui-architecture`) and `desktop`; `ui-model` and `ui-repo` never depend on it, and `ui-model` depends on the pure crates `change-map` and `arch-model` (the architecture model crosses the API as it is, ADR-0009), so the view model and the backend are testable without a window and a toolkit swap replaces only the GPUI crates. View crates depend on `ui-model` and `ui-theme` only, never on each other; `desktop` composes them. The one addition is `ui-imagination` → `ui-macos-pen`, a platform shim without GPUI rather than a view (ADR-0008). Only `ui-repo` and `desktop` reach the core (`api`, `host`). `ui-repo` also builds the parameters of the method groups it calls, so it depends on `api-local`, `api-remote`, `api-rewrite`, `api-productivity`, `api-analysis` and `api-architecture` and on the `application` enums their parameters use (TS typed them all through host-node's `HostMethods`); it calls the core only through the API client, never an application service.
- Application module crates (`app-*`) depend on each other only along the TypeScript module imports (the rows above; [rust-coding-standards.md §13](../documentation/rust-coding-standards.md#13-application-layer)): `commands`, `queries` and `terminal` → `session`; `settings` → `appstate`; `local` → `commands`, `queries`, `session`; `signing` and `maintenance` → `commands`, `session`; `search` and `rewrite` → `commands`, `queries`, `session`; `remote` → `commands`, `local`, `session`; `files` → `commands`, `session`; `integrations` → `commands`, `local`, `remote`, `session`; `workspaces` → `commands`, `integrations`, `local`, `queries`, `remote`, `session`; `analysis` (Rust-only, no TS module) → `session`, `settings` (`settings` → `appstate` already sets the precedent of an edge outside the command pipeline); `architecture` (Rust-only) → `session`, `settings`, `analysis`. They use only each other's root items. They depend on `git-engine` and `adapter-os` only as dev-dependencies (real-git tests), and on `application-testing` as a dev-dependency whose tests live in `tests/` (it depends on them: a dev-dependency cycle, which Cargo allows).
- API method-group crates (`api-*`) depend on `api` and the application layer only, never on each other (no TS group imports another); `host` wires them and `cli` uses `host` ([rust-coding-standards.md §14.1](../documentation/rust-coding-standards.md#141-crates-and-boundaries)). Their tests reach real git through `application-testing`; the one shared test module is `gitaverse_host::test_support` (feature `test-support`), which `cli`'s tests use and which uses no test crate.
- Hosting adapters do not depend on `adapter-os`, as the TypeScript packages do not import `adapter-node`: their integration tests use the loopback server and test client of `gitaverse-hosting-common` (feature `test-support`, enabled in `[dev-dependencies]`), and code they share lives in `gitaverse-hosting-common`, never in one adapter that the others import. `hosting-common` holds HTTP helpers shared by HTTP adapters (the hosting adapters and `adapter-claude`); it is a helper crate, not an adapter, so `adapter-claude → hosting-common` is no adapter-to-adapter edge. `adapter-claude` takes `adapter-os` only as a dev-dependency, for the TLS client of its manual smoke example.
- Port consolidation: in Round 2, some port interfaces live with their first implementer or consumer (`RemotePort`, `BlamePort` and the rewrite ports in `git-cli-engine`, `CredentialStorePort` in `adapter-credentials`, `PtyPort` in `adapter-pty`, `HostingProviderPort`, `ProviderFactory`, `LoopbackListenerPort`, `SecureRandomPort`, `AskpassStarterPort`, `ExternalLauncherPort`, `MaintenanceExtrasPort` and structural copies in `application`, and copies in the hosting adapters). In Rust they all live in `gitaverse-ports` (done, first step of wave 2; the list and the deviations are in `crates/gitaverse-ports/PARITY.md`), so no other crate declares a port. Contract suites shared by several implementations live in `gitaverse_testing::contracts`; engine-only suites stay with the engine crate's tests.

## 4. Test support

The foundation crates need a few helpers from `packages/git-fixtures` and `packages/testing`. The scaffold created `gitaverse-test-support` for them (dev-dependency only):

- `git_env::IsolatedGitEnv`: temporary `HOME`, the pinned global config of `makeIsolatedGitEnv`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL`, no inherited `GIT_*` variables, counter-based `GIT_AUTHOR_DATE`/`GIT_COMMITTER_DATE`, `GITAVERSE_TEST_GIT` and `GITAVERSE_TEST_KEEP_TMP`. It also has a small synchronous runner (`run`, `run_ok`, `init_repo`, `commit_files`) for building fixtures.
- `golden`: `golden_dir(crate_dir, area)` (`<crate_dir>/tests/golden/<area>`), `golden_cases(dir, version)`, `GoldenCase::assert_matches(&output)` (compares serde JSON with `.expected.json`).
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

Integration and end-to-end tests always run (decided after wave 6, with the retirement of the TypeScript tree): the `#[ignore = "real-git"]` marker the waves used is removed, plain `cargo test --workspace` runs the real-git, process, socket, pty, gpg and ssh-keygen tests in parallel with the rest, and the gate has one test step instead of a separate `--include-ignored` run (rust-coding-standards.md §10). The wave status sections below keep the commands of their time (`-- --include-ignored`, "(real-git)" counts); today those tests are part of every `cargo test`.

## 5. Waves

A wave starts when every crate it depends on is integrated. Inside a wave, crates are ported in parallel by different agents, each owning one crate directory. The orchestrator integrates at the end of each wave: workspace dependencies, `Cargo.lock`, this plan's status table, and the gate.

### Wave 1: foundation (this run)

| Crate | Directory | TS source | Depends on | Scope notes |
|---|---|---|---|---|
| `gitaverse-kernel` | `crates/gitaverse-kernel` | `packages/kernel/src` | none | `AppError`/`ErrorCode`/`Message`, `Result` helpers, `ResultStream`, `Secret` + `redact`, `CancellationToken`, `CallOptions`, `Priority`, `EventBus`, `Lru`, `ByteBudget`, `ByteBoundedLru`, `SingleValueCache`, `single_flight`, `yield_every`, `Metrics`, `TimerSource`, `BoxFuture`, `invariant`, `RedactingSubscriber` and `LogSink` (the port of `createLogger`). Port `__fixtures__/manual-clock.ts` as a test helper |
| `gitaverse-domain` | `crates/gitaverse-domain` | `packages/domain/src/{model,text}` | kernel | Newtypes with `parse_*`, records, trailers, `text` codecs. `refname-vs-git.int.test.ts` becomes a real-git test |
| `gitaverse-patch` | `crates/gitaverse-patch` | `packages/domain/src/{patch,conflicts}` | kernel, domain | `patch-oracle.int.test.ts` and `conflicts-oracle.int.test.ts` become real-git tests. Conflict goldens in `tests/golden/conflicts` (from `domain/src/conflicts/__golden__`) |
| `gitaverse-graph` | `crates/gitaverse-graph` | `packages/domain/src/graph` | kernel, domain | ASCII goldens in `tests/golden/graph/*.txt` (from `domain/src/graph/__golden__`). `graph.bench.ts` is not a parity case; it is re-created with the bench runner in wave 2 |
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

Port consolidation into `gitaverse-ports` (section 3), then `gitaverse-git-fixtures`, `gitaverse-testing`, the engine crates and `gitaverse-xtask` (golden recording, traceability, crate-graph check and a bench runner that replaces `vitest bench`).

`packages/git-cli-engine` is split into one crate per module so that agents can port the modules in parallel without breaking each other's builds: `gitaverse-git-read`, `gitaverse-git-write`, `gitaverse-git-remote` (needs `git-write`), `gitaverse-git-rewrite` (needs `git-read` and `git-write`), `gitaverse-git-blame` (needs `git-read`), and the facade `gitaverse-git-engine`. The split follows the TypeScript cross-imports: `blame` imports `read/internal/context.ts`, `rewrite` imports `write/internal/context.ts`, `remote` imports `PoolRegistry` from `write`, and the tests of `blame`, `remote` and `rewrite` reuse `read`'s and `write`'s `__fixtures__`. The lower crate exposes what its dependants import (an `internal` module, `PoolRegistry`, the `test-support` feature).

Order inside the wave: `gitaverse-git-fixtures` (`real_os` first) and `gitaverse-testing` are dependencies of every engine crate's tests, and `git-read`/`git-write` of the other three, so they start first or the dependants start against their skeletons and integrate last.

Gate: every read, write, remote, rewrite and blame contract suite is green against real git on the Linux matrix (git 2.39, 2.43 and latest; the local gate and the git matrix run by hand, [ci-cd.md](../infrastructure/ci-cd.md#the-git-matrix-by-hand)), and the fakes in `gitaverse-testing` pass the contracts that TypeScript binds to them (the read-engine smoke contract of `InMemoryReadModel`). The engine suites stay in the engine crates' tests, as in TypeScript, so the fakes do not run them.

### Wave 3: adapters

`gitaverse-adapter-os`, `-gpg`, `-credentials`, `-pty`, `-git-bundled` and the six hosting adapters. This wave depends only on wave 1 and `gitaverse-testing`, so it may overlap with the engine port. [ADR-0005](decisions/0005-http-and-watcher.md) decides the HTTP client (`ureq` on the `blocking` pool, rustls with ring and the OS trust store) and the file watcher (`notify`, no debouncer). The scaffold (2026-10-26) created every crate as a skeleton with its `PARITY.md`, and ported `gitaverse-hosting-common`, the helpers the six hosting adapters share, before their porters start. Gate: watcher, spawner and pty integration tests green on Linux, Windows and macOS; the hosting contract suite green for all six providers on recorded fixtures.

### Wave 4: application

`packages/application` is split into one crate per module directory, `gitaverse-app-<module>`, so that agents can port the modules in parallel without breaking each other's builds, plus the facade `gitaverse-application` (the TS barrel `index.ts`) and `gitaverse-application-testing`. The split follows the TypeScript imports between module directories (the §3 rows); the production code has no deep imports between modules. Test code has three kinds: imports of another module's `__fixtures__` (`commands`, `queries`, `local`, `remote`), which move into `gitaverse-application-testing` behind a feature per module; imports of non-barrel files of `commands` and `session` (`backup`, `executor`, `journal`, `registry`, `snapshot-store`, `types`, `repo-lock`), whose items are all in those barrels; and the package barrel (`../index.js`) in three `index.test.ts` files, whose barrel half becomes a test of the facade. Two items outside the TS barrels are needed by the test crate and become `pub` root items of the lower crate: `gitaverse_app_commands::command_engine` and `gitaverse_app_queries::sha256_hex`. The shared rules (crate boundaries, shared state, lock and caches, command handlers and undo entries, zod to serde with versions and migrations, naming) are [rust-coding-standards.md §13](../documentation/rust-coding-standards.md#13-application-layer).

The scaffold (2026-10-26) created every crate as a compiling skeleton with its `PARITY.md` (every TS test file Not started, and where each `__fixtures__` file goes), ported the trivial session types other modules need (`SessionVisibility`, `RefreshCause`, `RepoChanged`, `RepoEvent`, `RepoLockState`, `RepoLockEvent`, `CommitGraphState`), and made the `gitaverse-ports` changes wave 3 flagged (`HostedMergeSpec::delete_branch` and `ProcessSpec::windows_hide` became `Option<bool>`).

Order inside the wave: `session` and `appstate` first; then `commands`, `queries`, `settings` and `terminal`; then `local`, `signing`, `maintenance`, `search` and `rewrite`; then `remote` and `files`; then `integrations`; then `workspaces`. `gitaverse-application-testing` starts with `session` (its root needs only the session), and its `commands`, `queries`, `local` and `remote` modules are written by those modules' porters. A dependant may start against its dependencies' skeletons and integrates after them, as in wave 2.

Gate: lock, cache and refresh interleaving properties green; every command undone and redone against `observable_state`; journal-before-refresh and CAS tests green; line coverage 90% per module crate (ADR-0003, application group).

### Wave 5: API surface and host

`gitaverse-api`, the five method-group crates, `gitaverse-host` and `gitaverse-cli`. The split follows the TS imports: `api` → each group (`api-local`, `api-remote`, `api-rewrite`, `api-hosting`, `api-productivity`; no group imports another) → `host` (`host-node` without `src/cli`) → `cli` (`src/cli` and `bin.ts`, the `gitaverse-core` binary). The shared rules (typed method and event markers, the erased registry, envelope and error mapping, zod to serde plus `Validate`, the event stream, the in-process and channel transports, the typed client, the host's spawner and the CLI) are [rust-coding-standards.md §14](../documentation/rust-coding-standards.md#14-api-layer).

The scaffold (2026-10-26) created the eight crates as compiling skeletons with their `PARITY.md` (every TS test file Not started, and where each `__fixtures__` and `__e2e__` support file goes), and wrote the contract every group needs before the `api` porter finishes: `Method`/`Event` with `api_method!`/`api_event!`, `MethodGroup` and its builder, `RequestContext`, `EventSink`, `Validate`/`Issues` with `decode_params` and `invalid_params`, `Envelope`/`Payload` and `ErrorDto` (with 11 unit tests). The CLI skeleton declares its commands on `clap`. New workspace dependencies: `serde_path_to_error` 0.1.20 and `clap` 4.6.7 (MIT OR Apache-2.0).

Order inside the wave: `gitaverse-api` first (server, client and in-process transport before the rest, because every group's tests run through them); the five groups in parallel against the scaffolded contract; then `gitaverse-host` (it needs every group), then `gitaverse-cli`. A dependant may start against its dependencies' skeletons and integrates after them, as in waves 2 and 4.

Gate: the end-to-end flows of `packages/api/src/__e2e__` and `packages/host-node/src/__e2e__` (46 in Round 2) pass through the in-process client; `gitaverse-core open . graph --json` works on all three operating systems; line coverage 85% per crate (ADR-0003, `api`, `api-*` and `host-node` group). This is the **Rust core parity milestone**: the whole TypeScript core then has a Rust twin.

### Wave 6: GPUI app

`apps/desktop` is split into eight crates so that agents can port the app in parallel (section 2): `gitaverse-ui-model` (the view model, no GPUI), `gitaverse-ui-repo` (the real-repository backend over the core, no GPUI), `gitaverse-ui-theme` (theme, fonts, icons, shared widgets and the store handle), the four view crates `gitaverse-ui-graph`, `-panels`, `-diff` and `-overlays`, and `gitaverse-desktop` (the `gitaverse` binary). The split follows the TS directories; view crates never depend on each other. The shared rules (entities and views, store observation, theme tokens, async work and cancellation, accessibility, tests, naming, the GPUI pin and the Linux build environment) are [rust-coding-standards.md §15](../documentation/rust-coding-standards.md#15-ui-layer).

ADR-0004 decision 6 said that only `gitaverse-desktop` touches GPUI. The split keeps its intent (the core and the view model never see GPUI, and a toolkit swap replaces only the GPUI crates) but spreads the GPUI code over six crates; ADR-0006 amended the ADR text accordingly when the user accepted it (2026-10-27).

The scaffold (2026-10-27) chose and proved the GPUI pin (section "Wave 6 scaffold" below), set up the Linux build environment, created the eight crates as compiling skeletons with lints, dependencies and a `PARITY.md` each (every TS test file Not started, and the owner crate of each whole-window test case), and wrote the contract the crates share before their porters finish: the `gitaverse-ui-model` types (`model/types.ts`, `state/types.ts`), the `GitBridge` contract (`shared/bridge.ts`), the store plumbing (`AppStore::state`, `update`, `subscribe`, `StoreDeps`), the theme tokens of `tokens.css`, the embedded Geist fonts and `StoreHandle`. The desktop skeleton opens a themed window and passes `--smoke-test` under `xvfb-run`.

Order inside the wave: `gitaverse-ui-model` first (every crate renders its state and calls its actions; the view porters start against the scaffold contract and pick up the actions as they land), with `gitaverse-ui-repo` and `gitaverse-ui-theme` in parallel; then the four view crates in parallel; `gitaverse-desktop` integrates last (the window grid, keyboard dispatch, the bridge composition and its window-level test cases). A dependant may start against its dependencies' skeletons and integrates after them, as in waves 2, 4 and 5.

The GPUI revision policy, packaging (cargo-packager) and the updater were decided after the spike (a 100k-commit graph, a large diff view, an accessibility-tree check with Orca) in [ADR-0006](decisions/0006-gpui-spike.md), accepted by the user on 2026-10-27; it amends ADR-0004 decision 2 (exact crates.io pins of the GPUI triple) and the packaging list (rpm through `cargo-generate-rpm`), and adds a `gitaverse-updater` crate that has no row in section 3 yet.

Gate: feature parity with the Electron prototype (`docs/documentation/desktop-ui.md`), every `PARITY.md` row Ported or Waived, the smoke run green on Linux (and the build green on Windows and macOS), line coverage 90% for `ui-model` and `ui-repo` and 70% for `ui-theme`, the four view crates and `desktop` (their window code is also covered by the smoke run), the memory and start-up budgets of ADR-0006 (reported, see its decision 6), and the accessibility gate of ADR-0004 (decision 9) before any release: a release gate, not a wave gate.

#### Wave 6 scaffold

- **GPUI pin.** `gpui-pre` 0.3.9 (the GPUI Kit snapshot of Zed's GPUI at zed@93d7456, published 2026-10-12; crate name `gpui`), `gpui-pre-platform` 0.3.9 (crate name `gpui_platform`; Linux X11 and Wayland, `runtime_shaders`) and `gpui-component` 0.8.0 (GPUI Kit, 2026-10-19, built against exactly `gpui-pre` 0.3.9), all Apache-2.0, exact (`=`) requirements in `[workspace.dependencies]`. ADR-0004 asked for a Zed git revision: GPUI Kit's crates.io releases require the `gpui-pre` snapshot crates, so a git pin of Zed would give two incompatible `gpui` crates next to `gpui-component`. An exact `gpui-pre` version is an immutable snapshot of one Zed revision with a Cargo.lock checksum, which is what the ADR asked the git pin for. Proof: a window opens and draws its first frame under `xvfb-run` (`gitaverse --smoke-test`), and GPUI's headless `TestAppContext` view tests pass (`gitaverse-ui-theme`, `gitaverse-desktop`).
- **Linux build environment.** GPUI's Linux backend links `libxkbcommon` and `libxkbcommon-x11`; their `-dev` packages were missing here and there is no root. `cargo xtask syslibs` creates a gitignored shim under `target/syslibs` (unversioned `.so` links to the runtime libraries, minimal `.pc` files), and `.cargo/config.toml` points `LIBRARY_PATH` and `PKG_CONFIG_PATH` at it for every cargo command; `apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev` makes it unnecessary (CI installs them). Wayland is loaded at run time (wgpu's `dlopen`), Vulkan too.
- **Workspace-wide effects of GPUI.** GPUI turns on serde_json's `preserve_order` and `raw_value`; Cargo unifies features in every build that includes the UI crates (the workspace gate does), so the workspace now enables both for every build (objects keep insertion order, as in JavaScript; this resolves the wave 4 open item "Diagnostics key order"). `ErrorDto` grew past clippy's `result_large_err` threshold with it, which `clippy.toml` raises to 256 bytes. The crate-graph check bans `tokio` and `async-std` in the resolved graph of the desktop platforms only (GPUI Kit pulls tokio for `wasm32`), and `async-trait` only as a direct dependency (GPUI's Linux accessibility and portal stack, `zbus`, uses it internally).
- **Accessibility in tests.** GPUI's test platform never activates accessibility, so `Window::debug_a11y_tree_json` is `None` in view tests (a canary test in `gitaverse-ui-theme` fails when an upgrade changes that). Accessible names are set on every interactive element (rust-coding-standards.md §15.5) and checked on the built app by `cargo xtask check-a11y` ([accessibility.md](../documentation/accessibility.md)) and by the screen-reader pass before a release.

### Status

| Wave | Crates | Status |
|---|---|---|
| 1 | kernel, domain, patch, graph, ports, git-parsers, git-exec, test-support | Ported and integrated (2026-10-25). Gate green on Linux with git 2.43.0, coverage gate met; mutation scores not measured yet. See [Wave 1 status](#wave-1-status) |
| 2 | ports consolidation, git-fixtures, testing, git-read, git-write, git-remote, git-rewrite, git-blame, git-engine, xtask | Ported and integrated (2026-10-25), audit gaps closed. Gate green on Linux with git 2.43.0 and the coverage gate met; the git 2.39 and latest-git runs of the gate are CI jobs that have not run yet (see [Wave 2 status](#wave-2-status), open items) |
| 3 | adapter-os, adapter-gpg, adapter-credentials, adapter-pty, adapter-git-bundled, hosting-common, the six hosting adapters | Done: ported and integrated (2026-10-26), audit gaps closed. Gate green on Linux (the hosting contract suite green for all six providers on recorded fixtures and over loopback; spawner, watcher, HTTP and pty integration tests green) and the coverage gate met. The Windows and macOS test runs are the `rust-os-matrix` CI job, which has not run yet (see [Wave 3 status](#wave-3-status), open items) |
| 4 | the fifteen `app-*` module crates, application (facade), application-testing | Done: ported and integrated (2026-10-26), audit gaps closed. Gate green on Linux with git 2.43.0 (interleaving properties, every command undone and redone against `observable_state`, journal-before-refresh and CAS tests) and the coverage gate met (90% lines per module crate). The undo guarantee rows of the remote and rewrite kinds are missing in TS too, and the git matrix and the Windows and macOS runs are CI jobs that have not run yet (see [Wave 4 status](#wave-4-status), open items) |
| 5 | api, api-local, api-remote, api-rewrite, api-hosting, api-productivity, host, cli | Done: ported and integrated (2026-10-27), audit gaps closed except one test-infrastructure item. Gate green on Linux with git 2.43.0: the 37 end-to-end flows of `packages/api/src/__e2e__` and `packages/host-node/src/__e2e__` (69 runs over their transports) pass through the in-process client, `gitaverse-core open . graph --json` works on this repository, and the coverage gate is met (90% lines for `api`, the groups and `host`, 85% for `cli`). The Windows and macOS runs of the binary are the `rust-os-matrix` CI job, which has not run yet (see [Wave 5 status](#wave-5-status), open items). This is the Rust core parity milestone |
| 6 | ui-model, ui-repo, ui-theme, ui-graph, ui-panels, ui-diff, ui-overlays, desktop | Done: ported and integrated (2026-10-27), audit gaps closed, feature parity with the Electron prototype met on the demo and on real repositories. Gate green on Linux with git 2.43.0: every `PARITY.md` row Ported (146 view model, 25 backend, 42 window and component cases), the workspace gate (fmt, clippy, 10,265 tests twice, crate graph, traceability), the `xvfb-run` smoke run, coverage (90% `ui-model` and `ui-repo`, 70% the GPUI crates) and the start-up budget. Not met: the memory budget on this machine (238 MB PSS for an empty window, about 140 MB of it GPU drivers; see [Wave 6 status](#wave-6-status)). The Windows and macOS builds are the `rust-os-matrix` CI job, which has not run yet. The accessibility gate of ADR-0004 decision 9 is a release gate and is not met (no screen-reader checklist yet). Update 2026-10-28: the memory budget is met with the release profile (239 MB PSS with the 100k repository on a quiet machine, 11 MB under budget); the checklist and `cargo xtask check-a11y` exist, and the Orca pass by a person has not run; the Windows and macOS jobs went green once (`a71a6ea`) before CI was removed, and those platforms are deferred |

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

A crate reaches **parity** when its `PARITY.md` has no row left that is not Ported or Waived, the golden corpora pass, the workspace gate of section 7 is green, and coverage meets the ADR-0003 threshold for its package group.

### When a TypeScript package may be deleted

The rules of the side-by-side period (the retirement that ended it is recorded in [TypeScript retirement](#typescript-retirement)). All of these had to hold, and the deletion is its own pull request:

1. Every crate that ports the package has reached parity. For `packages/domain`, that means `gitaverse-domain`, `gitaverse-patch` and `gitaverse-graph`. For `packages/host-node`, it means `gitaverse-host` and `gitaverse-cli`.
2. The mutation score of ADR-0003 is met for the crates in its scope (`cargo-mutants`): parsers ≥ 80%, patch ≥ 80%, graph ≥ 75%, kernel ≥ 80%, application commands ≥ 75%.
3. No remaining TypeScript package or app depends on it (production or dev dependency). Because `apps/desktop` depends on `host-node`, which depends on every production package, in practice the TypeScript tree is deleted from the top down once the GPUI app replaces the Electron app: `apps/desktop`, then `host-node` and the `api-*` packages, then the application, the adapters and the engine, and finally `ports`, `domain` and `kernel`. Test-only packages go once nothing uses them.
4. Its golden data is moved from `packages/<pkg>/src/<area>/__golden__/` into `crates/gitaverse-<name>/tests/golden/<area>/` (byte for byte), and the Rust tests point at the new paths through `golden_dir(env!("CARGO_MANIFEST_DIR"), area)`. Done for every corpus before the TypeScript tree was retired; see [Golden corpora](#golden-corpora).
5. The root `package.json` workspaces, scripts and configs still work without it, and the docs no longer link to it.

Bug fixes on a TypeScript package during the side-by-side period also land in its crate (with a test) if the crate exists already. Otherwise the porter picks the fix up from the TypeScript test that comes with it.

### Golden corpora

Every corpus the Rust tests read now lives in the crate that owns it, copied byte for byte (same blob ids) from the TypeScript packages, so no Rust code, test, bench, build script, xtask task or CI step reads `packages/` or `apps/`. `.gitattributes` keeps `crates/*/tests/golden/**` out of line-ending conversion (`-text`, `.expected.json` stays `eol=lf`).

| From (`packages/...`) | To (`crates/...`) | Loader |
|---|---|---|
| `git-cli-parsers/src/<dir>/__golden__/` (`diff`, `format`, `log`, `objects`, `refs`, `repo`, `status`) | `gitaverse-git-parsers/tests/golden/<dir>/` | `gitaverse_git_fixtures::parsers_corpus::{corpus_root, corpus_dir}`; `cargo xtask golden-record` writes here |
| `git-cli-exec/src/{command,errors}/__golden__/` | `gitaverse-git-exec/tests/golden/{command,errors}/` | `src/command/tests.rs`, `golden_root()` in `src/errors/tests.rs` |
| `git-cli-engine/src/blame/__golden__/` | `gitaverse-git-blame/tests/golden/blame/` | `root()` in `tests/golden.rs` |
| `git-cli-engine/src/remote/__golden__/` | `gitaverse-git-remote/tests/golden/remote/` | `corpus_dir()` in `tests/progress_golden.rs` |
| `git-cli-engine/src/rewrite/__golden__/` | `gitaverse-git-rewrite/tests/golden/rewrite/` | `corpus_dir()` in `tests/parse_golden.rs` |
| `domain/src/conflicts/__golden__/` | `gitaverse-patch/tests/golden/conflicts/` | `corpus_dir()` in `tests/conflicts_golden.rs` |
| `domain/src/graph/__golden__/` | `gitaverse-graph/tests/golden/graph/` | `golden()` in `src/golden_tests.rs` |
| `application/src/rewrite/__golden__/` | `gitaverse-app-rewrite/tests/golden/rewrite/` | `golden()` in `src/plan_tests.rs` |
| `adapter-gpg/src/__golden__/` | `gitaverse-adapter-gpg/tests/golden/` | `root()` in `tests/golden.rs` |
| `adapter-hosting-<forge>/src/__golden__/` (github, gitlab, gitea, azure, bitbucket-cloud, bitbucket-dc) | `gitaverse-adapter-hosting-<forge>/tests/golden/` | the `golden` helper of each crate's mapper tests (`golden_path` in gitlab's `src/test_harness.rs`) |
| `adapter-hosting-gitlab/src/__fixtures__/payloads/` | `gitaverse-adapter-hosting-gitlab/tests/fixtures/payloads/` | `payload_text` in `src/test_harness.rs` and `tests/support/mod.rs` |
| `adapter-hosting-azure/src/__fixtures__/recorded/` | `gitaverse-adapter-hosting-azure/tests/fixtures/recorded/` | `recorded()` in `src/mappers_tests.rs` |

`gitaverse_test_support::ts_package_dir` is gone. The scenario-order check of `gitaverse-testing` compares with `gitaverse_git_fixtures::scenario_names()` instead of parsing `packages/git-fixtures/src/scenarios.ts`.

### TypeScript retirement

On 2026-10-27, after wave 6, the user decided to retire the TypeScript implementation in one step instead of package by package. Deleted: `packages/` (the 29 npm workspace packages of the headless core, its test packages and `tooling`), `apps/` (the Electron and React prototype), `node_modules/`, `coverage/`, and the Node tooling at the root (`package.json`, `package-lock.json`, `tsconfig*.json`, `vitest.config.ts`, `vitest.setup.ts`, `vitest.shared.ts`, `eslint.config.js`, `stryker.config.json`, `.dependency-cruiser.cjs`, `.prettierrc`, `.prettierignore`, `.nvmrc`), about 690 MB on disk. The CI jobs `check (node 18.20, 22)` and the Stryker workflow went with them, and `.gitignore`, `.editorconfig`, `.gitattributes` and `.github/CODEOWNERS` lost their TypeScript entries (CODEOWNERS now lists one entry per crate). The tree is in the git history up to the retirement commit.

Against the deletion rules above:

1. Parity: met for every crate (waves 1 to 6, every `PARITY.md` row Ported or Waived).
2. Mutation scores: not measured before the deletion. Stryker is replaced by `cargo xtask mutants` (cargo-mutants) over the same scope and thresholds (git-parsers and patch ≥ 80%, graph ≥ 75%, kernel ≥ 80%, app-commands ≥ 75%). Met on 2026-10-28, at the first run: git-parsers 100%, patch 100%, graph 97%, kernel 100%, app-commands 97% (see [Mutation testing](#mutation-testing)).
3. Dependants: moot, since the whole tree went at once.
4. Golden data: moved into the crates before the deletion ([Golden corpora](#golden-corpora)); the Rust workspace was proven to build and pass every test with `packages/` and `apps/` moved aside.
5. Root scripts and docs: the npm scripts are replaced by cargo aliases and `cargo xtask` tasks (the table in [contributing.md](../documentation/contributing.md#3-commands-for-one-crate)); the current docs no longer present the TypeScript tree as current and no longer link into it. Historical records (ADRs, round reports, sprints, research, the wave status sections below) keep their wording; `PARITY.md` files and doc comments keep naming the TypeScript sources as provenance.

With the retirement, integration and end-to-end tests always run (section 4), and `cargo xtask check` is the one-command gate.

### Mutation testing

First run on 2026-10-28 with cargo-mutants 27.1.0, scored as the retired `mutation.yml` did and as `cargo xtask mutants` does: per crate, `--test-workspace=false`, timeouts count as caught, unviable mutants left out.

| Crate | Mutants (caught, timeout, missed, unviable) at the first run | Score before | Score after | Minimum |
|---|---|---|---|---|
| `gitaverse-git-parsers` | 916, 15, 80, 133 | 92% | 100% (18 equivalent mutants excluded; 98% counting them) | 80% |
| `gitaverse-patch` | 446, 6, 0, 55 | 100% | 100% | 80% |
| `gitaverse-graph` | 623, 56, 97, 52 | 87% | 97% (24 equivalent mutants excluded, 16 still missed; 94% counting the excluded ones) | 75% |
| `gitaverse-kernel` | 500, 56, 13, 164 | 97% | 100% (8 equivalent mutants excluded; 98% counting them) | 80% |
| `gitaverse-app-commands` | 372, 10, 22, 434 | 94% (94.6%) | 97% (97.8%; 9 equivalent mutants still missed, not excluded) | 75% |

- New tests closed the gaps the run found: 3 test functions in the kernel, 4 in the graph, 14 in the parsers, and focused tests in `app-commands` (redo keeps the snapshot's ref scope and index choice, a pinned repository id file is never rewritten, `read_refs` with no names, `transition` without index trees, panic text kept as the cause). No production code changed, and no defect was found.
- Equivalent mutants (no test can tell them from the original code) are listed with a reason in `.cargo/mutants.toml` (`exclude_re`); a mutant that a test could catch is never listed. Entries pinned to a line must follow it when the code moves. The 9 equivalent `app-commands` mutants are described in its `PARITY.md` and can go into the file.
- The 16 graph mutants still missed are in the incremental re-layout of `LaneLayout` (`restore`, `sync`, `retarget_pending`, `unregister`, `layout_row`), `emit_edges` and `render_ascii`; killing them needs targeted incremental-layout tests.
- The "after" scores combine each full run with re-runs of the previously missed mutants; a second full run was not done (about 3 hours at `--jobs 3`: patch 41 min, kernel 45, graph 35, git-parsers 56, app-commands 77 at `--jobs 2`).
- Memory: the graph mutant `SlotTable::needs_growth -> true` doubles a table on every insert, so its test allocates without limit. Uncapped, it can exhaust the machine's memory, and the kernel's out-of-memory killer may then stop an unrelated application such as the editor. `cargo xtask mutants` therefore runs each crate in a systemd scope capped at 12 GiB without swap and with `OOMPolicy=continue`, so only the runaway test is stopped and counted as caught. Each mutant's build runs with `CARGO_BUILD_JOBS=2`, and a crate fails when the cap killed a build, because cargo-mutants would record that mutant as unviable and leave it out of the score ([ci-cd.md](../infrastructure/ci-cd.md#mutation-testing)).

## 7. Commands

| Command | What it runs |
|---|---|
| `cargo xtask check [--fix] [--no-test] [--keep-going]` | The whole gate in one command: the next line, plus the crate-graph, traceability and Markdown checks below. The cargo aliases of `.cargo/config.toml` name the steps (`cargo fmt-check`, `cargo lint`, `cargo test-all`, `cargo crate-graph`, `cargo traceability`, `cargo check-docs`) |
| `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace --all-features` | The workspace gate (the local gate, `cargo xtask check`; [ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate)). `cargo test` runs every test: unit, property, golden, and the real-git, process, socket and pty integration and end-to-end tests |
| `GITAVERSE_TEST_GIT=<git> cargo test --workspace` | The same tests with another git (the git matrix: 2.39.5 and 2.56.0 built from source; [ci-cd.md](../infrastructure/ci-cd.md#the-git-matrix-by-hand)) |
| `cargo test -p gitaverse-<name>` | One crate (porters use this, never `--workspace`-wide formatting) |
| `cargo xtask check-crate-graph [--strict]` | The dependency check of section 3 (replaces dependency-cruiser and `package-graph.json`) |
| `cargo xtask check-traceability [--strict] [--max-version 0.6]` | Every feature of `features.md` up to the version has an owner row in the implementation plan (same output as the retired `npm run check:traceability`) |
| `cargo xtask golden-record [--git <binary>] [--out <dir>] [--only parsers\|tests]` | Re-records the git-parsers corpus with that git (in place in `crates/gitaverse-git-parsers/tests/golden/`, or under `<dir>` with the same `<area>/git-<version>/` layout) and runs the `*golden*` test targets with `GOLDEN_RECORD=1` |
| `cargo xtask check-docs` | Every relative link and heading anchor of every Markdown file resolves and `docs/` holds only Markdown (replaces Prettier's check, which ignored the docs) |
| `cargo xtask mutants [-p <crate>]... [--memory-max <GiB>]` | Mutation testing of the ADR-0003 scope of §6, each crate with its own tests and its minimum score, in a memory-capped systemd scope |
| `cargo xtask coverage` | Line coverage per crate against the ADR-0003 minimums (`cargo llvm-cov`) |
| `cargo xtask check-a11y` | The desktop app's accessibility trees in an isolated AT-SPI session under `xvfb-run` ([accessibility.md](../documentation/accessibility.md)) |
| `cargo xtask measure-memory [--scenario all] [--report] [--budget-mb 250]` | Total PSS of the release app under Xvfb on the start screen, the demo, the 100k history and the memory scenarios ([testing.md](../documentation/testing.md#91-memory-scenarios)): whole history, huge diff, open/close cycles, many tabs, refresh soak (ADR-0006 decision 6) |
| `cargo xtask syslibs [--quiet]` | Creates the Linux system-library shim GPUI needs when `-dev` packages are missing (rust-coding-standards.md §15.8) |
| `xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test` | Opens the desktop window on a virtual display, draws one frame and quits |
| `cargo xtask bench [-p <crate>] [--save <file>] [--baseline <file>]` | Runs the `harness = false` bench targets, collects their `gitaverse-bench` protocol lines and fails on a missed target or a regression against the baseline |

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
| `gitaverse-xtask` | 5 | 80 (3) | none | Parity. `check-crate-graph` (strict in the gate), `check-traceability`, `golden-record`, `bench` |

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
| `gitaverse-adapter-hosting-gitlab` | 214 | 246 (26) | 2: TypeScript-only mechanics | Parity (the `delete_branch` tri-state was fixed by the wave 4 scaffold, see open items) |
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
- **GitLab `delete_branch` tri-state.** Resolved by the wave 4 scaffold: `HostedMergeSpec::delete_branch` is an `Option<bool>` in `gitaverse-ports`, GitLab sends `should_remove_source_branch` only when it is set (an explicit `false` too), and the other five adapters delete only on `Some(true)`, as in TS; each adapter has a test for the unset and `false` cases. The same audit made `ProcessSpec::windows_hide` an `Option<bool>` (TS `windowsHide ?? true`).
- **`RecordingLogger` and the tracing callsite cache.** Resolved by the wave 4 integration (`gitaverse_testing::keep_tracing_interest`, see [Wave 4 status](#wave-4-status)). With one registered dispatcher, a callsite first hit on another thread can be cached as "never", so `gitaverse_testing::RecordingLogger` may miss records under parallel tests. `adapter-os` and `adapter-git-bundled` work around it locally; the shared fix belongs in `gitaverse-testing`. No failure was seen in any run.
- **`hosting_provider_contract!` attribute slot.** It cannot take `#[ignore = "real-git"]`, so four hosting crates keep a local binding macro (each with a `CASES` guard). Adding the slot, as was done for `credential_store_contract!`, would remove them. (No longer needed since integration tests always run, see section 4; the local macros remain only as bindings with a `CASES` guard.)
- **ureq internals.** The proxy tunnel uses ureq's `unversioned` connector and resolver API; a ureq upgrade must re-run the proxy tests.

## Wave 4 status

Recorded on 2026-10-26 after the parity audit of the application crates, the fixes that closed its gaps and the final integration. Measured on Linux with git 2.43.0, gpg 2.4.4, OpenSSH 9.6p1 and Rust 1.99.1. Wave 4 is done: every TS test file of `packages/application` and `packages/application-testing` is ported or waived with a reason, and the gate is green. The open items below are TS gaps the port reproduces on purpose, decisions outside the application crates and runs that could not happen on this machine, not missing ports.

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6). Rust tests are the test functions `cargo test -p <crate> -- --list --include-ignored` reports on Linux; in brackets, the tests marked `#[ignore = "real-git"]` (real git, gpg or ssh-keygen in an isolated environment). Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests (real-git) | Waived | Status |
|---|---|---|---|---|
| `gitaverse-app-session` | 290 (211 call sites) | 218 (7) | 11: type tests, JavaScript reflection, throwing listeners, the attach-once step, a `usize` cap | Parity. `RepoLock` interleaving property, cache invalidation with the CAS retry, refresh coalescing during writes |
| `gitaverse-app-appstate` | 106 | 104 (0) | 5: type-level | Parity. Schema versions and the v0-to-v1 migrations match TS; newer versions are refused and never overwritten |
| `gitaverse-app-commands` | 130 | 149 (9) | parts of cases only (TS-only mechanics) | Parity. Executor pipeline order, journal before refresh, transition CAS, the 42 `undo_guarantees` rows of TS (since 2026-10-28 a row for every registered kind, 67; see the open items) |
| `gitaverse-app-queries` | 165 | 157 (7) | none | Parity |
| `gitaverse-app-settings` | 470 | 409 (12) | negative type assertions inside 1 case | Parity |
| `gitaverse-app-terminal` | 71 (60 call sites) | 68 (0) | none (1 case adapted: throwing listener) | Parity |
| `gitaverse-app-local` | 376 | 216 (87) | none | Parity. Every local command run, undone and redone against `observable_state`; the undo model property (`undo_model_int`) |
| `gitaverse-app-signing` | 154 | 117 (8) | 1 row: fractional expiry (`u32`) | Parity |
| `gitaverse-app-maintenance` | 135 | 114 (20) | 2: JavaScript-only | Parity |
| `gitaverse-app-search` | 146 | 149 (8) | none | Parity. Fuzzy matcher bit-exact against TS on 20,000 random cases |
| `gitaverse-app-remote` | 353 (256 call sites) | 257 (33) | 2 rows the Rust types cannot express | Parity |
| `gitaverse-app-rewrite` | 234 | 239 (68) | none (undo cases adapted) | Parity |
| `gitaverse-app-files` | 187 | 198 (42) | none (3 cases partly, with a reason) | Parity. Fingerprint and decoder bit-exact against TS on 5,000 random buffers |
| `gitaverse-app-integrations` | 296 (184 call sites) | 226 (9) | 1: a stale release cannot be expressed (`Release::release` consumes the guard) | Parity |
| `gitaverse-app-workspaces` | 113 | 127 (11) | the TS-only half of 1 line | Parity |
| `gitaverse-application` | 0 (barrel) + the barrel halves of 3 `index.test.ts` | 4 (0) | none | Done (`#![deny(ambiguous_glob_reexports)]`) |
| `gitaverse-application-testing` | 107 | 98 with `--all-features`, 95 without (17) | none (TS-only mechanics adapted) | Parity |

In all: 3,333 TS cases, 2,850 Rust tests (338 real-git) in the seventeen wave-4 crates.

Lower crates changed by the audit and the integration: `gitaverse-kernel` (`Secret::unregistered`, a value that is wrapped but not added to the redaction registry, for askpass user names and the host-key answer), `gitaverse-ports` (doc contract on `MaintenanceExtrasPort`: no work before the future is polled), `gitaverse-testing` (`keep_tracing_interest`, see below).

### Gate results

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets -- -D warnings` | pass |
| `cargo test --workspace -- --include-ignored` (real git 2.43.0, gpg 2.4.4, OpenSSH 9.6p1) | pass twice in a row after the fixes below: 8,564 tests, 0 failures each run. An earlier run failed once in `gitaverse-app-terminal` (`never_logs_terminal_output`, a lost log event, fixed in `gitaverse-testing`, see below) |
| Lock, cache and refresh interleaving properties | pass (`gitaverse-app-session` properties; the failing interleavings the properties found are kept in `proptest-regressions/`) |
| Every command undone and redone against `observable_state` | pass for every local command (`round_trip` in the staging, branch, stash, history and file tests; `undo_model_int`), `signing.configure`, `file.write` and the rewrite and remote real-git tests |
| Journal-before-refresh and CAS tests | pass (`validates_locks_checks_snapshots_executes_journals_refreshes_emits_unlocks`, the transition CAS suite, custom undo `UndoConflict` cases) |
| `cargo xtask check-crate-graph --strict` | pass: 46 crates, 667 dependency declarations, 0 errors, 0 warnings |
| `cargo xtask check-traceability --strict` | pass: 137 features targeted at <= 0.6, 0 without an owner row |
| Line coverage, `cargo llvm-cov` over the workspace with the real-git tests, test-only modules excluded | gate met (90% for the application module crates, ADR-0003): see the table below. The wave-1 (95%), wave-2 (85%) and wave-3 (85%) gates still pass |
| Branch coverage, mutation score | not measured (nightly toolchain; `cargo-mutants` on `app-commands`, ≥ 75%, is required before the TypeScript package is deleted) |
| CI | `.github/workflows/check.yml`: `rust-coverage` gates the fifteen `gitaverse-app-*` crates at 90% lines |

| Crate | Lines | Missed | Coverage |
|---|---|---|---|
| `gitaverse-app-session` | 3,723 | 185 | 95.03% |
| `gitaverse-app-appstate` | 1,170 | 13 | 98.89% |
| `gitaverse-app-commands` | 3,872 | 119 | 96.93% |
| `gitaverse-app-queries` | 3,418 | 139 | 95.93% |
| `gitaverse-app-settings` | 4,867 | 216 | 95.56% |
| `gitaverse-app-terminal` | 846 | 31 | 96.34% |
| `gitaverse-app-local` | 7,489 | 176 | 97.65% |
| `gitaverse-app-signing` | 1,342 | 21 | 98.44% |
| `gitaverse-app-maintenance` | 923 | 66 | 92.85% |
| `gitaverse-app-search` | 2,094 | 128 | 93.89% |
| `gitaverse-app-remote` | 4,271 | 212 | 95.04% |
| `gitaverse-app-rewrite` | 6,342 | 287 | 95.47% |
| `gitaverse-app-files` | 1,329 | 32 | 97.59% |
| `gitaverse-app-integrations` | 4,663 | 240 | 94.85% |
| `gitaverse-app-workspaces` | 3,669 | 144 | 96.08% |
| `gitaverse-application` (facade, not gated) | 3 | 0 | 100.00% |
| `gitaverse-application-testing` (test crate, not gated) | 5,352 | 517 | 90.34% |

Measure after `cargo llvm-cov clean --workspace`: profiles left in `target/llvm-cov-target` by older builds of the same crates are merged into the report and pull the numbers down (a first local run showed app-remote at 86.6% and app-session at 87.6% for that reason).

### Audit gaps closed

- **`RepoLock` held for good.** A panicking `WriteEnd` listener skipped the release in the hold's `Drop`; the release is now an inner guard field, and a listener panic while the body is already unwinding is caught and logged (`repo lock listener threw`) instead of aborting (rust-coding-standards.md §5.6 names this narrow catch).
- **Background tasks.** A panicking task dropped every task taken with it and left the count wrong, so `run_until_idle` never returned; the remaining tasks are put back and the count stays right.
- **Dropped forced refresh.** A `force_refresh` future dropped before it ran now runs its job on the background tasks. A granted, not yet started working-tree read is preempted by a queued writer.
- **Stash undo with `keep_index` (a TS defect too).** The undo checks the kept paths before resetting them and puts them back when `stash apply` fails, so a later edit is never overwritten and a refusal changes nothing (reported for a TS fix).
- **Global secrets.** Askpass user names and the host-key answer `yes` were registered process-wide and masked in every later log and error; they use `Secret::unregistered` now, and the TS assertion is back.
- **Fixtures.** `FakeGit` of `gitaverse-application-testing` built its read model for another repository id, so every config, diff, graph and history read answered `NotARepository`; fixed. Search, maintenance, settings and commands integration tests moved from stand-ins to `open_local_stack`, `create_test_session` and `real_git_engine_factory`; app-rewrite dropped its copy of the rewrite engine and its `git-exec` dev-dependency (the one crate-graph error).
- **Panic boundaries.** rust-coding-standards.md §5.6 now allows listener and unit-of-work boundaries in the application layer (TS catches throwing listeners there), each with a comment and a test; app-rewrite ports its two listener-throw cases. `BannerWatch::run` and `PreventionWatch::run` take a `CancellationToken` like the other long-running components.
- **Parity details.** Signing undo writes in preset order; maintenance `capabilities` calls the optional extras with a cancelled token; stale and wrong `PARITY.md` notes corrected.
- **Dependencies.** Unused or misplaced dependencies removed or moved to dev-dependencies in session, appstate, commands, queries, settings and terminal; the unused `gitaverse-app-local` dependency of app-files removed (its TS code imports only `commands` and `session`); the seventeen §3 rows rewritten from the manifests (with `regex` for maintenance and `unicode-normalization`/`unicode-properties` for search, integrations and workspaces), so `check-crate-graph --strict` has no warnings.
- **Standards.** rust-coding-standards.md §13.1 lists `gitaverse_app_commands::undo_support` (used by app-rewrite's undo tests), §13.3 allows the `RepoLock` built on a short-held `std::sync::Mutex` with its own waker map.
- **Found while integrating: lost log events.** `tracing` caches callsite interest process-wide; a callsite first hit on another thread could be cached as "never", and a test waiting for the event failed (`never_logs_terminal_output`: 7 failures in 60 runs). `RecordingLogger::with_default`/`install` and `capture_raw_logs` now call `gitaverse_testing::keep_tracing_interest()`, which sets once a global subscriber that records nothing but keeps every callsite's interest, then rebuilds the cache (0 failures in 60 runs). This resolves the wave 3 open item; the local workarounds in `adapter-os`, `adapter-git-bundled` and the hosting adapters still work and can go.
- **Found while integrating: incremental cache.** One `cargo test -p` after the workspace runs hit a rustc incremental-compilation panic (`try_mark_previous_green`) in app-integrations; deleting that crate's `target/debug/incremental` directory fixed it. Nothing in the repository was involved.
- **Profiles.** The `.profraw` files the instrumented test children left in the working tree (88 at the root) were deleted; `.gitignore` already ignores them.

### Open items

- **Undo guarantee rows of the remote and rewrite kinds.** Done on 2026-10-28. `undo_guarantees` (`gitaverse-app-commands`) has one row per registered kind: the 42 kinds of TS `commandKinds` plus the 25 of remote, rewrite, `file.write` and `maintenance.run` (TS had no row for them), chosen from what each handler's undo does ([implementation-plan.md §5](implementation-plan.md)). `COMMAND_KINDS` stays the Round 1 list, which `app-local` and `api-local` test against.
  - Push, `push.tags`, `push.delete`, the sequencer steps (`rewrite.continue`, `skip`, `abort`), the conflict steps and `maintenance.run` are not undoable. Undo never touches a remote, so no force push is ever promised. `worktree.prune` and `submodule.update` now say not undoable too, as their handlers are.
  - `fetch` and `remote.*` restore refs only; the remote is never touched.
  - `pull`, merge, rebase, cherry-pick and `gitflow.finish` restore refs and HEAD with compare-and-swap, with files as `reset --keep` leaves them.
  - `file.write` restores the file from its backup commit (`backupOnly`).
  - `UndoGuarantee` gained `undoable`; the index and worktree columns gained `keepLocal`.
  - `undo_guarantee_gaps(registry)` checks a registry against the table: the tests of `app-remote`, `app-rewrite`, `app-files` and `app-maintenance` run it on their handlers, and a `gitaverse-host` test runs it on the fully built core.
  - `gitflow.start` has its own undo and redo. The default undo pointed HEAD back without checking the old branch out, so files only the base branch had stayed behind as untracked files (a real-git test showed it). Undo now checks the old branch out and deletes the new one with compare-and-swap.
  - Run, undo and redo against `observable_state` are added for fetch, pull (with a local edit kept), remote remove and rename, and gitflow start; a test checks that a push is not journaled.
- **Listener panics in session and terminal.** The amended §5.6 lets a module catch a panicking listener where TS catches a throwing one. Remote, integrations, workspaces, rewrite, settings and search do; `gitaverse-app-session` (its TS listener-throw cases, waived or adapted: `repo lock listener threw`, `repo event listener threw`, `registry listener threw` and five more) and `gitaverse-app-terminal` (1 case, adapted) still let listener panics propagate, keeping their state consistent through RAII. Port those cases under the listener boundary so that every module behaves the same.
- **`undo_model_int` one-off failure.** A single failure during the port (`b.txt` back at its committed content) was never reproduced (about 800 cases since, in the audit soak and the fix runs). The `keep_index` stash defect is a candidate; no minimal input was captured.
- **Whole-millisecond stale detection in files.** `FileStat::mtime_ms` in `gitaverse-ports` is an `i64` of whole milliseconds, so two same-size edits within one millisecond are not detected as stale (TS compares fractional `mtimeMs`). Needs a ports change.
- **Diagnostics key order.** `serde_json::Map` is sorted, so the maintenance sanitizer's 100-key cut keeps a different subset than TS for objects with more keys. Matching TS needs serde_json's `preserve_order` workspace-wide. Resolved by the wave 6 scaffold: GPUI turns `preserve_order` on, so the workspace enables it for every build (rust-coding-standards.md §15.8).
- **Feature-gated tests of the test crate.** `cargo test -p gitaverse-application-testing` without `--all-features` skips the 3 tests of `pipeline_runner` and `recorder_ports`; workspace runs and the gate include them.
- **Remaining stand-ins.** The terminal tests open several repositories in one registry (a local session builder), the settings launcher tests are Unix-only (POSIX shell recorder), and `journal_schema_tests.rs` stays a unit test (§13.1).
- **Other platforms and git versions.** The wave-4 crates do no I/O, but their real-git tests have run only on Linux with git 2.43.0; the `rust-git-matrix` and `rust-os-matrix` CI jobs ran them with git 2.39.5, 2.56.0, Windows and macOS (green on `a71a6ea`) before CI was removed on 2026-10-28. The git matrix is now run by hand ([ci-cd.md](../infrastructure/ci-cd.md#the-git-matrix-by-hand)); Windows and macOS are deferred by the user and untested since then.
- **Interest workarounds.** With `keep_tracing_interest` in `gitaverse-testing`, the local copies in `adapter-os`, `adapter-git-bundled`, `hosting-github` and `hosting-bitbucket-dc` are redundant and can be removed.

## Wave 5 status

Recorded on 2026-10-27 after the parity audit of the API and host crates, the fixes that closed its gaps and the final integration. Measured on Linux with git 2.43.0, gpg 2.4.4, OpenSSH 9.6p1, Rust 1.99.1 and cargo-llvm-cov 0.9.1. Wave 5 is done: every TS test file of `packages/api`, the five `packages/api-*` and `packages/host-node` is ported or waived with a reason, and the gate is green. With it the whole TypeScript core has a Rust twin (the Rust core parity milestone of section 5). The open items below are one test-infrastructure gap, observations outside the wave-5 crates and runs that could not happen on this machine.

### Parity

TS test cases count every `it`/`test` call, every `it.each` row and every `fc.assert` property (section 6). Rust tests are the test functions `cargo test -p <crate> --all-features -- --list --include-ignored` reports on Linux (doc tests included); in brackets, the tests marked `#[ignore = "real-git"]`. Each crate's `PARITY.md` has the per-file rows and the reason for every waiver.

| Crate | TS test cases | Rust tests (real-git) | Waived | Status |
|---|---|---|---|---|
| `gitaverse-api` | 186 | 197 (6) | 4 server, 4 transport and 6 type-level cases (Node and MessagePort mechanics, the method tables as types, result-schema stripping) | Parity. Method and event names of the read, app-state and log groups identical to TS (31); `wire-json.test.ts` ported against `envelope_to_json` |
| `gitaverse-api-local` | 340 | 128 (33) | 2: type-level | Parity. 70 method and event names identical, in TS order; `signing.signers.add`/`remove` tested (TS has no test for them) |
| `gitaverse-api-remote` | 222 | 154 (31) | 3: type-level | Parity. 36 names identical |
| `gitaverse-api-rewrite` | 156 | 118 (34) | 2: type-level | Parity. 26 names identical |
| `gitaverse-api-hosting` | 207 | 149 (15, each over both transports) | 3: type-level | Parity. 47 names identical |
| `gitaverse-api-productivity` | 224 | 185 (22) | 3: type-level | Parity. 64 names identical |
| `gitaverse-host` | 202 (the `__e2e__` flows included) | 136 (51) | 13 `config` rows the Rust types cannot express | Parity. `create_core` wiring compared step by step with `core.ts` and `features.ts`; `doctor` field for field |
| `gitaverse-cli` | 101 | 100 (23) | none (the usage-error table identical, 17 rows) | Parity. Output of `open . graph --json` byte-identical to the TS CLI on this repository |

In all: 1,638 TS cases, 1,167 Rust tests (215 real-git) in the eight wave-5 crates. Every TS error key, fallback text, refinement message and log message of the six API packages is present byte for byte, except 3 log messages waived in `gitaverse-api`'s `PARITY.md`.

End-to-end flows (the gate):

| TS file | TS flows | Rust | Transports, as in TS | Runs |
|---|---|---|---|---|
| `api/src/__e2e__/flows.e2e.test.ts` | 4 | `gitaverse-api` `tests/e2e_flows.rs`: 4 | in process, in process through the JSON codec, channel | 12 |
| `api/src/__e2e__/offline.e2e.test.ts` | 2 | `tests/e2e_offline.rs`: 2 | in process | 2 |
| `host-node/src/__e2e__/ui-flows.e2e.test.ts` | 8 | `gitaverse-host` `tests/e2e_ui.rs`: 8 | the first over in process and channel, the other 7 in process | 9 |
| `host-node/src/__e2e__/remote-flows.e2e.test.ts` | 7 | `tests/e2e_remote.rs`: 7 | in process, channel (local bare repositories and a 127.0.0.1 git server only) | 14 |
| `host-node/src/__e2e__/rewrite-flows.e2e.test.ts` | 5 | `tests/e2e_rewrite.rs`: 5 | in process, channel | 10 |
| `host-node/src/__e2e__/productivity-flows.e2e.test.ts` | 7 | `tests/e2e_productivity.rs`: 7 | in process, channel (the terminal flow runs a real pty, which TS skipped without node-pty) | 14 |
| `host-node/src/__e2e__/hosting-flows.e2e.test.ts` | 4 | `tests/e2e_hosting.rs`: 4 | in process, channel (loopback hosting fixtures, no live endpoint) | 8 |

All 37 flows are ported (TS 37 call sites; the "46" of section 5 counted otherwise) and pass in all 69 runs.

### Gate results

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` (and without `--all-features`, as `npm run rust:check`) | pass |
| `cargo test --workspace --all-features -- --include-ignored` (real git 2.43.0) | pass twice in a row: 9,728 tests in 403 test binaries, 0 failures each run (before the 3 host tests added for coverage; the host suite, 136 tests, passed twice more after them) |
| End-to-end flows of `api/src/__e2e__` and `host-node/src/__e2e__` | pass: 37 of 37 flows, 69 runs (table above) |
| `cargo run -p gitaverse-cli -- open . graph --json` on this repository | pass: exit 0, 50 rows of 51 (the default limit), the first a synthetic WIP row; byte-identical to the TS CLI (audit). `--limit 5` also works |
| `cargo xtask check-crate-graph --strict` | pass: 54 crates, 809 dependency declarations, 0 errors, 0 warnings |
| `cargo xtask check-traceability --strict` | pass: 137 features targeted at <= 0.6, 0 without an owner row |
| Line coverage, `cargo llvm-cov` after `cargo llvm-cov clean --workspace`, the eight wave-5 crates' tests with the real-git tests, test-only modules excluded | gate met: 90% for `api`, the five groups and `host`, 85% for `cli` (ADR-0003 asks 85% for the group; CI holds the stricter values). See the table below |
| Branch coverage, mutation score | not measured (nightly toolchain; ADR-0003 runs no mutation testing for this group) |
| CI | `.github/workflows/check.yml`: `rust-coverage` gates the eight wave-5 crates; `rust` builds `gitaverse-core` and runs `open . graph --json --limit 5` on the checkout; `rust-os-matrix` does the same on Windows and macOS |

| Crate | Lines | Missed | Coverage |
|---|---|---|---|
| `gitaverse-api` | 5,779 | 433 | 92.51% |
| `gitaverse-api-local` | 1,558 | 47 | 96.98% |
| `gitaverse-api-remote` | 1,898 | 85 | 95.52% |
| `gitaverse-api-rewrite` | 1,631 | 43 | 97.36% |
| `gitaverse-api-hosting` | 1,492 | 26 | 98.26% |
| `gitaverse-api-productivity` | 2,448 | 101 | 95.87% |
| `gitaverse-host` | 2,000 | 106 | 94.70% (90.05% before the integration added tests for the `Debug` output of the core and feature types and for a JSON-lines file sink flushed on dispose) |
| `gitaverse-cli` | 1,658 | 127 | 92.34% (`main.rs` and the process streams count as uncovered: the process tests run the binary with a cleared environment) |

### Audit gaps closed

- **Parameters read from JSON arrays.** serde read a JSON array as a struct's fields in order, so `repos.close ["r1"]` and similar calls were accepted where zod refuses every non-object. `gitaverse-api` decodes parameters and wire values through a strict deserializer (`src/strict.rs`) that reads structs and internally tagged enums from objects only; `object_only!` moved into `gitaverse-api` for structs inside untagged unions. Every group has a test that every method refuses non-objects. The api-remote credential "decline" answer now accepts only `null`.
- **`null` for an optional parameter.** `wire::present` and `wire::present_keyed` refuse `null` for every zod `.optional()` member in api, api-local, api-productivity and api-hosting, as api-remote and api-rewrite already did.
- **Number text.** `wire::js_number_text` writes numbers as `JSON.stringify` does above 2^53 and for small fractions (`100000000000000000000`, `0.000001`); `envelope_to_json` uses it, and `GraphRowDto.time` uses `wire::num`.
- **`$`-key escaping at every depth.** `wire::json_map`/`opt_json_map` on `ErrorDto.message.params` and the warning details of api-local and api-remote.
- **Transport tests.** The close semantics run over in process, in process through the JSON codec and the channel transport (rust-coding-standards.md §14.6); the event-shaper test asserts delivery order again.
- **CLI `--limit` above `u32::MAX`.** Clamped before `graph.open`, so the server answers `InvalidArgument` `error.api.invalidParams` as TS does, not `Internal`.
- **Askpass of the binary.** `gitaverse-core` is its own askpass helper (`--gitaverse-askpass-helper`, `gitaverse_host::run_askpass_helper_mode`), as TS ran `process.execPath` with its helper script; a sibling `gitaverse-askpass` file is no longer needed.
- **Graph-service dispose.** Asserted in `tests/core.rs` and, on a real repository, in `core_int.rs` (`dispose_stops_the_graph_service_and_closes_its_handles`).
- **Dependencies.** Unused dependencies removed or moved to dev-dependencies in all six API crates; the eight §3 rows rewritten from the manifests (one row per API crate; `getrandom` for the host, `async-signal` and `serde` for the CLI), so `check-crate-graph --strict` has no warnings.
- **Standards.** rust-coding-standards.md §14.1 (the CLI's third-party dependencies, the CI coverage gates), §14.2 to §14.4 (`NoParams` versus `EmptyParams`, `MethodGroupBuilder::task`, escaping at every depth, number text, `present`, objects only) and §14.8 (the root token is cancelled in the `services` step; the operation-state banner is a task of the rewrite group and no conflict-prevention watch is wired, as in TS; the CLI runs each command under `WithSubscriber` instead of installing a process default; the askpass helper mode) now match the code.
- **Found while integrating: disk.** The shared `target/` had grown to 198 GB and the volume was full (422 MB free); the regenerable `target/debug/incremental` (81 GB) and `target/llvm-cov-target` (30 GB) were deleted before the gate runs, which then ran with `CARGO_INCREMENTAL=0`.
- **Profiles.** The `.profraw` files the instrumented test children left in the working tree (9 at the root after each coverage run) were deleted; `.gitignore` already ignores them.

### Open items

- **Askpass in api-remote's credential tests.** `crates/gitaverse-api-remote/tests/credentials_int.rs` is `#![cfg(unix)]` and answers prompts with a script askpass instead of the engine's `AskpassBridge`, because `git-engine` is not an allowed dev-dependency of a group and `gitaverse-application-testing` has no bridge helper. The credential flows are covered through the real bridge by the host's `e2e_remote.rs`, but not on Windows. Fix: a self-askpass helper in `gitaverse-application-testing` (feature `remote`: the real `AskpassBridge` over `current_exe` plus a helper flag, `run_askpass_helper_if_requested()`) and `harness = false` for that test, as `gitaverse-app-remote`'s credentials test does. Not done because of the disk incident.
- **Askpass launcher on Windows.** With helper arguments (the binary as its own helper) the bridge writes an `sh` launcher script, as TS did; the Windows path of that launcher has not run.
- **Strict decoding residual.** Structs nested inside the variants of internally tagged enums are not covered by the strict deserializer (serde buffers those values first); documented in `gitaverse-api`'s `PARITY.md`. A plain `serde_json::Value` still writes `1e20`-style numbers; only the envelope writers use JS number text.
- **CLI number formatting.** `gitaverse-cli` has its own `to_js_json`/`js_number` in `format.rs`; it could use `gitaverse_api::wire::js_number_text`/`to_js_json`.
- **`float_roundtrip`.** `gitaverse-api` enables serde_json's `float_roundtrip`, and Cargo unifies features, so every crate in a build with `gitaverse-api` parses floats that way (exact, slightly slower).
- **Watcher overflow on large ignored trees.** `gitaverse-core open . status --log-level warn` on this repository logs `too many directories to watch; reporting overflow {limit:20000}`: `OsFileWatcher` (backend `fs`) walks the ignored `target/`, where TS used parcel. Behaviour is still correct (overflow means a full refresh); an `adapter-os` item.
- **Other platforms and git versions.** The gate ran on Linux with git 2.43.0 only. `rust-os-matrix` now builds `gitaverse-core` and runs `open . graph --json` on Windows and macOS, and `rust-git-matrix` runs the wave-5 tests on git 2.39 and the latest git; neither job has run yet.
- **Coverage scope.** The local measurement ran the eight wave-5 crates' own tests; CI measures with the whole workspace's tests, which can only raise the numbers.

## Wave 6 status

Recorded on 2026-10-27 for the eight crates, after the parity audits (the two crates without GPUI first, then the theme, view and desktop crates), the fixes that closed their gaps and the final integration (the workspace gate, the app on real repositories, budgets, coverage and CI). Measured on Linux with git 2.43.0, under Xvfb for the window runs.

### Parity

| Crate | TS test cases | Rust tests (real-git) | Waived | Status |
|---|---|---|---|---|
| `gitaverse-ui-model` | 146 (`model.test.ts` 34, `store.test.ts` 58, `keyboard.test.ts` 15, `real.test.ts` 39) | 172 (146 ported, 26 Rust-only: plumbing, the store half of the whole-window flows, cancellation, the copy-on-write list) | none | Parity. Store actions, undo and redo, toasts, selection, palette, tabs, refresh debounce, churn, details, diff keys and the credential flow compared with `store.ts`; deviations in its `PARITY.md` |
| `gitaverse-ui-repo` | 25 (`layout.test.ts` 14, `service.test.ts` 4, `service.int.test.ts` 7) | 42 (13): 28 unit, 2 bridge and store flows over a real core, 4 operation flows (every `RepoOp`, added at the integration for the coverage gate), 7 service flows, 1 doc test | none | Parity. `RepoService`, `RepoBridge` and `build_snapshot` compared with `service.ts`, `main.ts` and `layout.ts` |
| `gitaverse-ui-theme` | 0 (the stylesheet and icons have no tests; theme cycling is a `ui-panels` window case) | 41: 21 unit, 3 view, 17 widget tests | none | Ported. `tokens.css` value by value in all three themes, Kit's theme mapped, `app.css` metrics and component classes, 70 icons, Geist fonts, `StoreHandle`, text helpers for screen readers |
| `gitaverse-ui-graph` | 8 (`tooltip.test.ts` 3, 5 `App.test.tsx` cases) | 48: 30 unit, 18 view tests | none | Parity. Virtualised plan over `GraphIndex` (100,000 commits plan and build only the viewport); deviations (no lane nebulae, accessible names, the glow) in its `PARITY.md` |
| `gitaverse-ui-panels` | 10 (7 `App.test.tsx`, 3 `AppReal.test.tsx` cases; the pull options menu moved here from `ui-overlays`) | 79: 36 unit, 35 view, 8 real-repository view tests | none | Parity. Title bar, toolbar and pull menu, status bar, banner, left and right panels |
| `gitaverse-ui-diff` | 3 (`App.test.tsx` cases) | 43: 23 unit, 20 view tests | none | Parity. Unified and split diff, word highlights, hunk and line staging, the merge tool |
| `gitaverse-ui-overlays` | 12 (6 `App.test.tsx`, 6 `AppReal.test.tsx` cases) | 58: 30 unit, 19 view, 9 real-repository view tests | none | Parity. Palette, menus, screens, toasts, every dialog |
| `gitaverse-desktop` | 9 (`App.test.tsx` cases) | 42: 16 unit, 17 desktop and 9 window tests | none | Parity. The window, keys, core lifecycle, folder picker, dropped folders, command-line paths, `--smoke-test`, `--dump-a11y` |

### Feature parity with the Electron prototype

Each area of [desktop-ui.md](../documentation/desktop-ui.md) ("What the prototype covers" and "Real repositories"), checked through the ported TS cases and by driving the release binary under Xvfb (1440×900, isolated `HOME`) on the demo, on this repository and on the spike's 100,000-commit repository. The screenshots are in `target/screenshots/` (not committed): the start screen, the demo in the three themes, a selected commit, the palette, the shortcut sheet, a conflicted rebase in the merge tool, the create-branch dialog, this repository and the 100k repository. Side by side with the prototype's screenshots (`target/screenshots/prototype/`), the demo window matches it.

| Area | Rust | Checked by |
|---|---|---|
| Window: tabs (repository, loading, start), profile switcher, toolbar, palette trigger, status bar with progress and Cancel, theme cycling | Parity | `ui-panels` and `desktop` window cases; screenshots |
| Graph: stars sized by lines, files or uniformly, edges, lineage on hover, tooltip, search with a match count, Focus HEAD, hide and solo, Ctrl+wheel zoom, drag to pan, working-changes node, stash diamonds, pills, month ticks, Load older | Parity (deviations: no lane nebulae, which the prototype never showed; the glow is a disc) | `ui-graph` (8 TS cases, 18 view tests); screenshots |
| Lanes: double-click checkout, drag onto another lane (fast-forward, merge, rebase, interactive rebase, PR), branch menu, PR and conflict badges | Parity | `ui-graph`, `ui-overlays` cases; conflict badge to merge tool by hand |
| Left panel: branches in folders, remotes, pull requests, tags, stashes, worktrees, submodules, filter, sections, hide and solo | Parity | `ui-panels` |
| Right panel: commit details, working changes and commit form, conflict summary, pull request #42 | Parity | `ui-panels`; screenshots |
| Diff: unified and split, word highlights, hunk and line staging, discard, whitespace, history and external-tool actions | Parity | `ui-diff` (3 TS cases, 20 view tests) |
| Merge tool and rebase banner | Parity | `desktop` window case `resolves in the merge tool and continues`; screenshot |
| Dialogs (confirm, interactive rebase, force push, upstream, reset, checkout with changes, branch, shortcuts, clone, create PR) and the credential prompt | Parity | `ui-overlays` (12 cases) |
| Toasts, errors with fix actions, at most four | Parity | `ui-overlays` |
| Themes: dark, light, high contrast | Parity | `ui-theme` (`tokens.css` value by value); screenshots |
| Real repositories: opening (picker, recents, drop, command line, one tab each), live updates, lanes and merged rows, details, diffs, staging, commit, undo and redo, remotes, credentials, branches, history, operations in progress, stashes, terminal | Parity | `ui-repo` (25 TS cases, 13 Rust-only over real git), `ui-model` `real.test.ts` (39), the 9 `AppReal.test.tsx` window cases; this repository and the 100k repository by hand |
| "Not connected yet" on real repositories (clone, init, interactive rebase, reword, drop, tags, PRs, restore, file history, worktrees, submodules, real 3-pane merge) | Same as TS: the app says so | `ui-model` |

Feature parity is met. The Rust app also virtualises the graph and embeds only the icons it uses (desktop-ui.md "Next steps" 2 and 5 for the prototype).

### Gate results

Final integration, 2026-10-27, Linux, git 2.43.0, the whole workspace:

| Check | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo test --workspace --all-features -- --include-ignored` | pass twice in a row: 10,265 tests in 407 test binaries, none ignored, with `DISPLAY` unset (no test needs a display; an earlier run under `xvfb-run` before the last test file was added: 10,261, also green) |
| `cargo xtask check-crate-graph --strict` | 62 crates, 896 dependency declarations, 0 errors, 0 warnings |
| `cargo xtask check-traceability --strict` | 137 features targeted at ≤ 0.6, 0 without an owner row |
| `xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test` | exit 0, `passed: the first frame was drawn` |
| `gitaverse --dump-a11y <file>` under `dbus-run-session` with `at-spi-bus-launcher`, Xvfb and Openbox, on this repository | exit 0, the tree written (177 nodes with a role) |
| Per crate, before the integration: fmt, clippy with and without `--all-features`, tests twice | pass for all eight crates (172, 38, 41, 48, 79, 43, 58 and 42 tests; `ui-repo` has 42 with `tests/ops_int.rs`, run twice as well) |

The local Linux gate after the integration of 2026-10-28 (CI removed, packaging, accessibility, memory, mutation testing and the undo rows), git 2.43.0:

| Check | Result |
|---|---|
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo test --workspace --all-features --no-fail-fast` | pass: 10,410 tests in 438 test binaries, 0 failed (1 ignored: a doc example in `gitaverse-testing` written as `ignore`) |
| `cargo xtask check-crate-graph --strict`, `check-traceability --strict`, `check-docs` | 62 crates, 897 dependency declarations, 0 errors, 0 warnings; 137 features, 0 without an owner row; 117 Markdown files, 0 problems |
| `xvfb-run -a cargo run -q -p gitaverse-desktop -- --smoke-test`, `gitaverse-core open . graph --json --limit 5` | pass |
| `cargo xtask check-a11y` | 14 screens, 2,272 nodes, 12 rules, 0 problems, 2 known gaps (GPUI Kit `Input` focus) |
| `cargo xtask coverage` | 55 crates, 0 below their minimum; the lowest margin is `gitaverse-desktop` at 74.65% (minimum 70%) |
| `cargo xtask measure-memory` | 239 MB PSS with the 100k repository (see [Budgets](#budgets)) |
| Mutation scores | git-parsers 100%, patch 100%, graph 97%, kernel 100%, app-commands 97% ([Mutation testing](#mutation-testing)) |

Every cargo command of this run was started inside a systemd user scope capped at 14 to 16 GiB without swap, with at most 4 build jobs, so that a runaway build or test could not take the rest of the machine (the editor) down with it.

### Coverage

`cargo llvm-cov` from a clean state, the eight crates' own tests (`--all-features -- --include-ignored`), test-only modules excluded with the CI job's filter. CI measures with the whole workspace's tests, which can only raise the numbers.

| Crate | Lines | Regions | Functions | Gate |
|---|---|---|---|---|
| `gitaverse-ui-model` | 96.86% (7,555 lines) | 96.78% | 97.67% | 90%: met |
| `gitaverse-ui-repo` | 94.78% (1,686 lines) | 93.51% | 93.43% | 90%: met (83.57% before `tests/ops_int.rs`; the `RepoOp` mapping had no real-git test) |
| `gitaverse-ui-theme` | 95.45% (2,131 lines) | 93.81% | 92.10% | 70%: met |
| `gitaverse-ui-graph` | 96.54% (2,569 lines) | 96.32% | 94.62% | 70%: met |
| `gitaverse-ui-panels` | 98.46% (3,965 lines) | 98.42% | 97.26% | 70%: met |
| `gitaverse-ui-diff` | 99.41% (1,352 lines) | 98.72% | 99.40% | 70%: met |
| `gitaverse-ui-overlays` | 96.67% (3,809 lines) | 95.88% | 92.57% | 70%: met |
| `gitaverse-desktop` | 72.97% (1,058 lines) | 72.42% | 77.44% | 70%: met. `app.rs` (start-up, the core's lifecycle, the platform) and `main.rs` run only in the binary (smoke run); the rest is 88 to 100% |

### Budgets

Release build of `gitaverse`, Xvfb at 1440×900, i7-9700 with an RTX 3060 Ti (the spike's machine), isolated `HOME`. The budgets are ADR-0006's (from ADR-0001's spike). Xvfb has no hardware presentation, so frame rates are not measured here (the spike measured them, decision 1).

| Budget | Measured | Result |
|---|---|---|
| First frame ≤ 500 ms warm | `gitaverse --smoke-test` wall time (exec, first frame, clean shutdown of the core): 0.36 to 0.38 s in 5 warm runs, the same with this repository on the command line | Met |
| First frame ≤ 1 s cold | 0.65 s on the first run after the build (the binary was in the page cache; a cold-cache start needs root to drop caches and was not measured) | Met, with that caveat |
| ≤ 250 MB PSS with the 100k repository open | 2026-10-27, before the release profile: 238 MB empty window, 257 MB demo, 263 MB with the 100,000-commit repository (the newest 600 commits load, as in the prototype), 291 MB on this repository (382 changed files), default driver set (wgpu on NVIDIA's Vulkan driver; NVIDIA's GL, Mesa's gallium and LLVM and lavapipe are also loaded). 2026-10-28, `cargo xtask measure-memory --scenario empty --scenario demo --scenario 100k --budget-mb 250`, release profile (thin LTO, stripped), glibc's allocator, median of 3: with no other Gitaverse process running, 229 MB empty window and 214 MB with the 100k repository; with the final code (six stray Gitaverse windows sharing the driver pages), 163 MB empty, 173 MB demo, 178 MB 100k (USS 162.5 MB, RSS 304.6 MB), which understates the cost; with the final code on a quiet machine (the reference figures), 223 MB empty, 234 MB demo, 239 MB 100k (USS 213.5 MB, RSS 297.1 MB). NVIDIA's Vulkan driver only: 163 MB; lavapipe only: 192 MB; no Vulkan driver (GL on llvmpipe, the app still starts): 184 MB (100k, with sharing) | **Met** with the default driver set |

Where the empty window's 238 MB go: our binary's pages 46 MB, heap and anonymous memory 46 MB, NVIDIA's user-mode driver about 93 MB, Mesa's LLVM and gallium 39 MB (loaded only because wgpu also enumerates GL adapters, ADR-0006 decision 6). The spike's empty window was 189 MB; the app adds the core, the fonts, the icons and the window's views. The binary is 117 MB as built (no release profile yet), 83 MB stripped and 20 MB with xz.

Since 2026-10-28 the workspace has a release profile (thin LTO, symbols stripped): the binary is 84 MB, a clean build takes about 12 minutes on 8 shared cores with a peak of 1.4 GB RSS ([packaging.md](../documentation/packaging.md#the-release-build)). PSS divides shared pages (GPU driver, Mesa, LLVM, fonts) among every process that maps them, so it depends on what else runs; `cargo xtask measure-memory` also prints USS (floor) and RSS (ceiling) and warns about other Gitaverse processes. glibc's allocator stays: mimalloc 0.1.52 cost 50 to 78 MB more (transparent huge pages; about 5 MB more anonymous memory with them off, and a C build), and a two-arena cap (`glibc.malloc.arena_max=2`) saved 2.6 MB with the 100k repository and could be set only by the launchers (in-process it needs `unsafe`). Mesa's LLVM and gallium (about 40 MB) are loaded because `gpui-pre-wgpu` 0.3.9 creates its wgpu instance with Vulkan and GL hard-coded and ignores `WGPU_BACKEND`; the upstream issue text is in ADR-0006 (notes on decision 6) and is not filed yet. The spike's arena saving came from loading the whole history; the app loads the newest 600 commits, so re-measure if that changes.

### Accessibility gate (release gate, ADR-0004 decision 9)

Not met: the screen-reader pass by a person has not run. In place on Linux (2026-10-28):

- roles and names on every interactive element, static text exposed through the theme's helpers (commit details, status bar, headings, dialog bodies, toast hints), dialogs with the Dialog role, diff lines named by kind and number, checked by `cargo xtask check-a11y` on 14 screens: the start screen, the demo, the palette, nine dialogs, a confirmation and a toast;
- the commit graph as a virtualised list: its size is the number of loaded commits, each item on screen is named "summary, author, date, refs, lane" and carries its position in the history (from `GraphIndex::ranked_commits_in`), the selected one is the active descendant, and keyboard moves scroll the selection into view (a 100,000-commit view test). ADR-0004 decision 9 was amended on 2026-10-28 to require this list pattern instead of one node per commit of the whole history;
- toasts announced through an AccessKit live region on their message (`gitaverse_ui_theme::widgets::announced`); over AT-SPI, Stash produces exactly one announcement, "Stashed 6 files";
- [accessibility.md](../documentation/accessibility.md): what is exposed, how to check it, the known gaps and the 19-step Orca checklist.

`check-a11y` runs `gitaverse --dump-a11y` under `dbus-run-session` with its own AT-SPI bus and `xvfb-run`, with a private `HOME` and XDG directories under `target/a11y`, and checks data-driven rules. It passes with 0 problems and 2 known gaps: GPUI Kit 0.8.0's `Input` reports no focused node, so focus in the palette's and the branch dialog's text fields is not reported (upstream).

Still missing:

- the Orca pass by a person (the release gate);
- the GPUI Kit `Input` focus fix (upstream; then remove `TEXT_INPUT_FOCUS_GAP` from `crates/gitaverse-xtask/src/a11y.rs`);
- live regions for the status-bar progress and the commit form's error;
- size and position for diff lines;
- GPUI's test platform records no tree, so view tests cannot assert names (upstream);
- NVDA, Narrator and VoiceOver passes, deferred with the Windows and macOS work.

### CI

Removed on 2026-10-28. The jobs below ran green on `a71a6ea` (run 40712527963), then the user dropped GitHub Actions to concentrate on Linux; every check is now a local command ([ci-cd.md](../infrastructure/ci-cd.md), which also records the removed jobs for when CI comes back). What `.github/workflows/check.yml` did for wave 6:

- `rust`: the GPUI `-dev` packages, `xvfb` and the software Vulkan driver are installed, and the desktop smoke run `xvfb-run -a cargo run -q -p gitaverse-desktop -- --smoke-test` follows the workspace gate.
- `rust-git-matrix` and `rust-coverage` install the GPUI `-dev` packages too (every Linux job that builds GPUI); `rust-cross` left the GPUI crates out until 2026-10-28 (see [Windows and macOS from Linux](#windows-and-macos-from-linux)).
- `rust-coverage` gates the wave-6 crates: 90% for `ui-model` and `ui-repo`, 70% for `ui-theme`, the four view crates and `desktop` (now `cargo xtask coverage`).
- `rust-os-matrix` (Windows and macOS): clippy of the GPUI crates, `cargo build -p gitaverse-desktop --bin gitaverse`, and the eight wave-6 crates' tests (headless; `ui-repo`'s over real git).

### Audit gaps closed

- **Real commit path tested.** `tests/bridge_int.rs` ran the demo's `do_commit`; it now runs the store's `commit` (`RepoOp::Commit` through the core), checks the new head commit's 40-hex object id and parent, confirms it with a `refresh` from the bridge, and checks that Undo removes it from the repository.
- **Section 3 row of `ui-repo`.** The row, the rule text and rust-coding-standards.md §15.1 now list `api-local`, `api-remote`, `api-rewrite`, `api-productivity` and `application` (parameter types only; the core is still reached only through the API client).
- **Cancellation (§15.4).** The `GitBridge` methods that reach the core take `CallOptions` last; `RepoBridge` passes them on. The store cancels superseded diff, details and churn loads (per repository for churn, which no longer asks for a commit twice), cancels a closed tab's churn load and, on `dispose`, every call; results of cancelled loads are dropped.
- **`render_message` has one home.** `gitaverse_api::render_message` (next to `MessageDto`) replaces the copies in `gitaverse-cli` and `gitaverse-ui-repo`, which re-export it; values are written as JavaScript's `String(v)` (arrays joined with `,`, objects `[object Object]`).
- **Docs.** The `CredentialAnswer` doc matches the code (the password reaches the core as text in `credential.respond`; the core wraps it in a `Secret`), and the palette-index edge case (`ArrowDown` with no results) is a listed deviation of `ui-model`.

Second audit (the theme, view and desktop crates):

- **Stale graph frame.** The canvas asked for a second frame with `Window::refresh` while painting, which GPUI ignores during a draw, so the first frame after opening a repository or resizing kept a stale viewport (missing stars, pills and labels; the first click on a star only made it appear). The view now defers a `notify`; a view test without any frame drawn by hand covers three window sizes and the first click, and the graph's and the desktop's test harnesses no longer draw or refresh by hand.
- **100,000-commit hover and typing.** `AppState::commits` and `lanes` (and the snapshot and tab fields) are `gitaverse_ui_model::Shared` copy-on-write lists, and the graph recognises an unchanged history by pointer: `AppStore::update` went from about 21 ms to 2 µs per call with 100,000 commits (release, scratch benchmark).
- **Static text for screen readers.** GPUI exposes only elements with an id and a role; the theme's `static_text`, `labelled`, `heading` and `eyebrow_heading` now expose the commit details, the status bar, section headings (`Unstaged 5`), dialog bodies, toast fix hints, the diff and merge headers and the screens' texts (checked in an AT-SPI dump). `gitaverse --dump-a11y <file>` writes GPUI's tree for the AT-SPI job (ADR-0006 decision 5). The graph is a list with one item per visible commit, named by summary, author, date, refs and lane; the working-changes node is exposed once.
- **Focus on bare inputs.** The filter, the graph's search, the start screen's search, the palette and the commit form's summary show the focus ring while focused (`input:focus-visible`).
- **Pull menu.** The overlays' unused `PullMenu` is gone and the `pull options menu sets the default mode` case is ported where the menu is drawn (`ui-panels`).
- **Tab order behind the start screen.** While a start or loading tab is shown the window draws only the title bar and the overlays, so Tab reaches the screen right after the title bar.
- **Visual fidelity.** The graph area takes 62 % of the main column without its header; the header clips as TS; the background's nebulae are smooth; no lane nebulae (TS never drew them: an empty SVG filter region); the light theme keeps the stars' white core; the left panel's list reaches its bottom edge; the description placeholder wraps.
- **No magic numbers in the graph.** `gitaverse_ui_graph::metrics` names the graph's sizes; the conflict pill uses the theme's `PILL_HEIGHT`.
- **Window tests.** `resolves in the merge tool and continues` checks `2 of 2 conflicts unresolved` and `All conflicts resolved`; the first window case checks that the tab is selected.

### Open items

Reviewed on 2026-10-28.

- **Accessibility release gate.** Still open: the Orca pass by a person. The checklist, the virtualised graph list, toast announcements and `cargo xtask check-a11y` (local, in place of the AT-SPI CI job) are done; the remaining items are listed under [Accessibility gate](#accessibility-gate-release-gate-adr-0004-decision-9).
- **Memory budget.** Met, with an 11 MB margin (239 MB PSS with the 100k repository on a quiet machine; see [Budgets](#budgets)); the GL-enumeration fix is the main way to widen it. Still to do: file the GPUI upstream issue for GL enumeration (text in ADR-0006, notes on decision 6), and run `cargo xtask measure-memory --budget-mb 250` on a quiet machine before each release, in place of the nightly lavapipe job while there is no CI.
- **Windows and macOS.** Deferred by the user on 2026-10-28, untested since CI was removed. The `rust-os-matrix`, `rust-cross` and `rust-wine` jobs went green once on `a71a6ea` (run 40712527963); the `cfg(windows)` and macOS code stays in the tree. Dates on Windows show UTC until a Windows time-zone source is added. See [Windows and macOS from Linux](#windows-and-macos-from-linux).
- **CI.** Removed on 2026-10-28. To rebuild it, follow [ci-cd.md, When CI comes back](../infrastructure/ci-cd.md#when-ci-comes-back). ADR-0003's CI matrix and ADR-0006's AT-SPI and `rust-os-matrix` jobs run locally (the first two) or not at all (Windows and macOS) until then.
- **ADR-0006** is Proposed: accepting it amends ADR-0004 decision 2 (exact crates.io pins of the GPUI triple) and its packaging list (rpm through `cargo-generate-rpm`), and adds a `gitaverse-updater` crate without a section 3 row yet. **ADR-0004 decision 6** still says only `gitaverse-desktop` touches GPUI; it is to be amended when the user accepts the six-crate split (section 5, wave 6).
- **Packaging.** Changed: the Linux packages build (2026-10-28). deb (33.2 MB), AppImage (31.1 MB), pacman tarball with PKGBUILD (33.2 MB), rpm through `cargo-generate-rpm` (22.6 MB) and a Flatpak (freedesktop 26.08 runtime, git 2.56.0 built in, home filesystem and the SSH agent) all build; the AppImage and the Flatpak pass `--smoke-test` under Xvfb. The logo is the app icon (a hicolor set from 16 to 512 px, simplified at 16 to 32 px) and the X11 window icon. See [packaging.md](../documentation/packaging.md). Still open: a project OpenPGP key for signing (packages are unsigned), a Flathub from-source manifest with a homepage and screenshots, release builds on the oldest supported glibc (this binary needs 2.39), licence texts for the libraries the AppImage bundles, the project licence (`LicenseRef-Gitaverse-TBD`), the updater, and the Windows and macOS formats and icons. pacman and rpm were built and listed but not installed.
- **`gpui-kit-assets` licence.** Resolved: Lucide's ISC licence (with the Feather MIT part) ships as `LICENSE-LUCIDE` in every package, next to the cargo-about inventory ([third-party-licences.md](../documentation/third-party-licences.md)). Regenerate the inventory when a dependency changes. The `=0.8.0` pin moves with the GPUI triple (rust-coding-standards.md §15.7).
- **Star glow.** GPUI paints a drop shadow under the element, where CSS clips an outer `box-shadow` to the outside of the circle; a star's glow is a soft disc instead of TS's faint ring around its transparent edge.
- **Visual regressions** are checked by hand against the prototype's screenshots; there is no screenshot test.
- **Real-repository features that are demo-only in TS too** (clone, init, interactive rebase, reword, drop, tags, pull requests, restore, file history, worktrees, submodules, the 3-pane merge tool on real conflicts) stay "not connected yet"; connecting them is product work after parity.
- **CLI number formatting** (wave 5 item) is unchanged: `gitaverse-cli`'s `to_js_json` still has its own number normalizer.

## Windows and macOS from Linux

Recorded on 2026-10-28: how far the Windows and macOS CI jobs (`rust-os-matrix`, `rust-cross`) can be exercised from a Linux machine, and what that found. It is a dated record: the jobs were removed later that day, and Windows and macOS are deferred. Rust 1.99.1, zig 0.17.0 as the C cross compiler, Wine 9.0 and MinGW-w64 11 (gcc 13) from Ubuntu 24.04 in a Docker container, Git for Windows MinGit 2.56.0.4 (and 2.43.0 for comparison) inside Wine, both checksum-verified against the release notes.

### Cross clippy (`rust-cross`)

| Target | Result |
|---|---|
| `x86_64-pc-windows-gnu`, whole workspace including the GPUI crates | pass, after fixing unused imports and dead code that only show without `cfg(unix)` (four test files). GPUI's Windows build script embeds its manifest with `windres` (`embed-resource`), which preprocesses with the MinGW gcc, so the job installs `gcc-mingw-w64-x86-64`; no Linux GPUI packages are needed |
| `aarch64-apple-darwin`, whole workspace including the GPUI crates | pass. `gpui-pre-apple`'s build script is gated on the host OS (`#[cfg(target_os = "macos")]` on its `main`), so from Linux it writes neither `scene.h` nor the stitched Metal source that the `runtime_shaders` feature (already on) `include_str!`s. `runtime_shaders` therefore does not help; the job runs clippy once to create the build script's `OUT_DIR`, writes an empty `stitched_shaders.metal` there and runs clippy again. Fixing the build script upstream (test `CARGO_CFG_TARGET_OS`) would remove the step |

### Windows tests under Wine

The test binaries are cross-built for `x86_64-pc-windows-gnu` and run with `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine` and MinGit on `WINEPATH`. CI's `windows-latest` uses the MSVC target, so linking and the CRT differ. Wine 9.0 has no `icuuc.dll` (Windows 10 1903+ ships one); GPUI imports only `u_strlen` from it, so a stub DLL exporting that function is put in the prefix. `LANG=C.UTF-8` is needed, or Wine cannot map non-ASCII file names.

Scope of `rust-os-matrix`: every `adapter-os` test but one passes (244 of 245; the other is a Wine limitation), `adapter-pty` 48 of 51 (three Wine), `adapter-git-bundled` 22 of 23 (one Wine), the eight wave-6 crates every test (GPUI's headless view tests included), the `gitaverse` binary builds, and `gitaverse-core open . graph --json --limit 5` prints the graph of this repository. The new `rust-wine` CI job runs this scope with those five tests skipped, and a sixth: `concurrent_atomic_writes_never_interleave_content` (20 threads replacing one file) failed in one of four Wine runs after the retries, so it is left to `windows-latest`.

Whole workspace: most binaries pass; the failures fall into these groups.

| Group | Classification | Evidence and status |
|---|---|---|
| A missing directory given to the `notify` watch hub was an error, not "vanished" | Windows bug (also seen on `windows-latest`) | notify's Windows backend reports it as a generic error without an errno. Fixed: `watch_failed` in `adapter-os/src/watch/backend.rs` classifies by the directory itself |
| Reading a directory as a file gave `EPERM` instead of `EISDIR` | Windows bug | `CreateFileW` refuses a directory with `ERROR_ACCESS_DENIED`; libuv (TS) reported `EISDIR`. Fixed in `adapter-os/src/fs/ops.rs` |
| `git stash store --end-of-options <oid>` fails ("requires one <commit> argument"), so stash undo failed | git 2.56 (not Windows) | Host git 2.43 accepts the marker. Fixed: `stash store` joins `NO_END_OF_OPTIONS` |
| `error: the branch 'x' is not fully merged` (no period, git 2.45+) was not `PreconditionFailed` | git 2.45+ (not Windows) | Fixed: the `notFullyMerged` pattern no longer needs the period |
| `git fetch` creates `refs/remotes/origin/HEAD` (git 2.48+ `followRemoteHEAD`): fetch outcomes report one more update, fetch undo answers `UndoConflict` | git 2.48+ (not Windows) | `api-remote`, `api-hosting`, `app-workspaces`, `git-remote` contract and `host` e2e tests. With MinGit 2.43 under Wine they pass. Open: affects `rust-git-matrix` with git 2.56 too |
| Tests assuming POSIX paths: the in-memory file system in POSIX mode keyed `/o\d` apart from `/o/d`; `/repo` joined natively in `TestSession::emit_change`; `name_of` split on `/`; `/work/my repo` not absolute on Windows; git's quoted `--show-origin` paths; `C:/` worktree paths from `git worktree list`; raw POSIX errno values; `canonicalize`'s `\\?\` prefix; a `.exe`-less executable; `/usr/share/zoneinfo` joined natively | test portability (would fail on real Windows too) | Fixed in `gitaverse-testing` (`fs.rs`), `application-testing`, `adapter-os`, `api-hosting`, `app-integrations`, `app-workspaces`, `cli`, `desktop` (`tz`), `git-fixtures` and `test-support` tests |
| MSYS2 `sh` (Cygwin runtime) hangs on `fork` (any `$(...)`) | Wine limitation | `sh -c 'x=$(echo a)'` never returns ("Couldn't compute FAST_CWD pointer"). Every git path through `sh` hangs or times out: the rebase editor bridge, hooks, the askpass launcher, `git submodule`, aliases. The rewrite, rebase, cherry-pick and blame suites, most engine contract suites (10-minute runner timeout) and the askpass and credential tests cannot run under Wine |
| `std::fs::remove_dir_all` fails with "Access denied" on read-only files (git objects) | Wine limitation | Probe: a plain tree is removed, a tree with one read-only file is not. Real Windows Rust removes read-only files. Fixture cleanup, `TestSession::dispose` and the synced-folder tests fail on it |
| `ReadDirectoryChangesW` with `bWatchSubtree` reports nothing below the top directory | Wine limitation | C probe: a write in the watched directory is reported, one in a subdirectory is not. One `watcher_int` test |
| ConPTY (`CreatePseudoConsole`) | Wine limitation | C probe: the child cmd.exe writes to the parent's console instead of the pseudo console and exits 0 without reading input. Three `pty_int` tests |
| `mklink /J` | Wine limitation | Wine's `cmd` prints "Failed to open" and creates nothing. One `bundled_git_int` test |
| `read_dir` of a file gives `ERROR_INVALID_NAME` (123) | Wine (probably) | Real Windows is expected to give `ERROR_DIRECTORY`; one `git-fixtures` test |
| `cargo metadata` from a Windows test binary (`xtask` `plan.rs`), a sharing violation renaming a cached large repository, `eventually` (20,000 yields) in one `api-hosting` test, a staged CRLF path and `run.sh`'s mode in the patch oracle | environment or unexplained | No Windows `cargo` in the Wine prefix; the others need a run on real Windows |

### What cannot be verified from Linux

- **macOS: nothing runs.** Apple's licence allows macOS virtual machines only on Apple hardware, so the macOS check is the cross clippy alone: the `cfg(target_os = "macos")` code type-checks and lints, but nothing links (no Apple SDK) and no test runs. FSEvents path translation, `waitid(WNOWAIT)`, the Metal shaders (compiled at run time), the pty and the desktop window were verified only by the removed `rust-os-matrix` job on `macos-latest`; they are not verified now.
- **Windows: what Wine does not implement.** Recursive watches, ConPTY, junctions, the MSYS `sh` (so the rebase editor bridge, hooks, askpass and `git submodule`), deleting read-only files, and the MSVC target itself. These were verified only by the removed `rust-os-matrix` job on `windows-latest`; they are not verified now.

