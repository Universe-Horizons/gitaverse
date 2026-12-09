# ADR-0004: Rust and GPUI

- **Status:** Accepted (2026-10-25, by the user); decisions 2 and 6 amended by [ADR-0006](0006-gpui-spike.md) (2026-10-27); decision 9 amended on 2026-10-28 (what "one accessible row per commit" requires of a virtualised graph)
- **Date:** 2026-10-25
- **Supersedes in part:** [ADR-0001](0001-tech-stack.md) (the Electron + TypeScript choice). [ADR-0002](0002-core-architecture.md) and [ADR-0003](0003-testing-strategy.md) still apply, translated to Rust as described below.

## Context

[ADR-0001](0001-tech-stack.md) chose Electron + TypeScript with the git CLI as the engine. Two rounds later, the headless core is complete in TypeScript: 28 packages under `packages/`, the 0.1 to 0.6 core milestones and the 1.0 backend modules ([Round 2 report](../../archive/round-2-report.md)). The Electron app in `apps/desktop` implements the UI prototype and opens real repositories through the core.

The user has now decided to move the whole product to Rust, with GPUI (Zed's UI framework) for the desktop UI. The reasons come from ADR-0001 and the [Rust native research](../../research/desktop-stack/03-rust-native.md):

- **Footprint.** ADR-0001 accepted about 400 MB on disk and multi-process RAM, and had to turn the "light footprint" pitch into "light under published budgets", backed by a memory gate that the UI phase still had to pass. A native GPU-rendered binary has no browser runtime and removes that risk.
- **Performance where it matters.** The 100k-commit graph, large diffs and the 3-way merge editor are the hardest UI parts. GPUI renders on the GPU and comes with editor-grade text building blocks (Zed's editor, GPUI Kit's code editor, virtualised lists and tables). An existing GPUI Git client already has a lane graph, a 3-way conflict resolver and hunk staging.
- **One language.** The core was designed to stay free of UI and Node dependencies (ADR-0002), so its structure carries over. One toolchain replaces Node, npm, Electron, Vite and native Node add-ons (`@parcel/watcher`, `node-pty`).
- **Score.** GPUI scored 3.85 against Electron's 3.91 in the research. ADR-0001 itself called the lead small and said footprint should settle it.

Constraints:

- The TypeScript code is the reference implementation, with more than 8,000 test cases. It must keep working until each Rust crate has proven parity.
- Several agents port crates in parallel, as in Rounds 1 and 2, so crate boundaries must be disjoint and the rules mechanical.
- The git CLI stays the engine. The ADR-0001 reasons still hold: hooks, SSH, signing, LFS, credential helpers and `includeIf` behave as they do in the terminal. The research also confirms that gitoxide still lacks push and rebase.

## Options considered

### Product stack

| Option | Pros | Cons |
|---|---|---|
| Stay on Electron + TypeScript (ADR-0001) | Working core and prototype; largest contributor pool; mature editor, terminal and packaging libraries | About 400 MB install; memory gate still open; 8-weekly Electron upgrades; the merge editor and graph renderer are custom work anyway |
| Tauri 2 (Rust core + web UI) | Reuses the React prototype; small installer | WebKitGTK on Linux (NVIDIA and Wayland breakage, slow canvas); small RAM gain; two languages and an IPC boundary remain |
| **Rust everywhere, GPUI (+ GPUI Kit) for the UI** | Native GPU rendering; editor-grade text stack; one language; no browser runtime; Apache-2.0 | Pre-1.0 with frequent breaking changes; accessibility young; packaging DIY; thin docs; smaller contributor pool |
| Rust core, iced or Slint UI | iced: COSMIC proves maturity. Slint: polished, accessible | iced: no upstream accessibility, basic text editor. Slint: no editor, diff or terminal widgets, licence wrinkle |

### Git engine

| Option | Pros | Cons |
|---|---|---|
| **git CLI, with the runner and porcelain parsers ported from TypeScript** | Same behaviour as the user's terminal; existing golden corpora and contract suites carry over; no new Git semantics to learn | Process spawn cost; output parsing (already solved and tested in TS) |
| `git2` (libgit2) or `gix` (gitoxide) for reads, CLI for writes | Faster reads in-process | Two code paths; libgit2 lags git (LFS, SSH, hooks); gix lacks push and rebase; the existing corpora would not cover them |

### Async model of the core

| Option | Pros | Cons |
|---|---|---|
| tokio | Largest ecosystem (`reqwest`, `tokio::process`) | Its I/O types need a tokio reactor in context, so a GPUI app would run a second runtime on its own threads and hop between executors; `tokio::process` panics when polled outside a runtime |
| **Runtime-agnostic: std futures + the smol family** (`futures-lite`, `async-process`, `async-channel`, `async-lock`, `async-io`, `event-listener`) | Works on any executor, including GPUI's foreground and background executors; Zed itself uses these crates with GPUI; small and dependency-light; `smol` is enough to drive tests | Smaller ecosystem; an HTTP client must be chosen with care (no `reqwest`) |
| Synchronous core with threads | Simplest code | No cancellation of in-flight work without extra plumbing; would rewrite every streaming and scheduling design of ADR-0002 |

## Decision

1. **Rust for everything.** The core, the adapters, the API surface and the desktop app are rewritten in Rust (edition 2024, toolchain pinned in `rust-toolchain.toml`). The workspace is at the repository root (`Cargo.toml`, members `crates/*`); each crate is named `gitaverse-<name>` and lives in `crates/gitaverse-<name>`.
2. **GPUI for the desktop UI**, with GPUI Kit (gpui-component) for widgets. GPUI is pinned to an exact `gpui-pre` snapshot of one Zed revision (amended by ADR-0006; originally a Zed git revision), upgraded on a fixed schedule in its own pull request.
3. **The git CLI stays the engine.** The TypeScript runner (`git-cli-exec`) and porcelain parsers (`git-cli-parsers`) are ported, not replaced. No `git2`/libgit2 and no `gix`/gitoxide. The deferred `adapter-gix` (M-51) is dropped. Reconsidering it needs a new ADR backed by benchmarks against the `GraphSourcePort` contract.
4. **Side by side until parity.** The TypeScript packages stay in place and untouched while their Rust crates are built. A TypeScript package is deleted only when its crate passes the parity gate in the [Rust port plan](../rust-port-plan.md). Golden corpora are read in place from the TypeScript packages until then.
5. **Architecture carries over.** ADR-0002's layers (kernel, domain, ports, application, adapters, api, hosts), the record-of-ports engine, the error model, the concurrency model, undo storage and the env amendment of 2026-10-21 all still apply. Crates replace packages, and Cargo's dependency graph replaces dependency-cruiser. ADR-0003's test layers, thresholds and principles still apply. The tools change from Vitest and fast-check to `cargo test` and `proptest`. See [rust-coding-standards.md](../../documentation/rust-coding-standards.md).
6. **The UI is isolated behind a view-model layer.** The core crates never depend on GPUI. A UI-agnostic `gitaverse-ui-model` crate (the port of `apps/desktop/src/{model,state}`) holds state, commands and keyboard maps. Only the theme, view and desktop crates touch GPUI (amended by ADR-0006; originally `gitaverse-desktop` alone). Swapping the toolkit (iced, Slint) would then replace those crates, not the product.
7. **Async model: runtime-agnostic.** The core uses standard futures and the smol family of crates. It never depends on tokio and never assumes a particular executor:
   - Library code does not spawn tasks on a global executor. Long-lived work is a future (or a struct with an `async fn run`) that the host spawns: the GPUI app on `cx.background_executor()`, tests on `smol`.
   - Futures returned by the core are `Send`, so they can run on GPUI's background executor. Port traits are object-safe, because the `GitEngine` record, the composite engine and the fakes hold them as `Arc<dyn Port>`: their async methods return the kernel's `BoxFuture<'_, T>` (one allocation per call, negligible next to a process spawn). Other traits use native return-position `impl Future<Output = T> + Send` (no `async-trait` crate). Plain `async fn` is fine in inherent methods and free functions.
   - Time comes from the `ClockPort`/`TimerSource` ports. The OS adapter implements them with `async-io` timers, and a GPUI host may implement them with GPUI timers.
   - Processes are spawned with `async-process` behind `ProcessSpawnerPort`. Channels and locks come from `async-channel` and `async-lock`.
   - CPU-heavy work (lane layout, large parses) stays cooperative (`yield_every`) or is moved to a thread by the host. The core never blocks inside a future.
   - If a later adapter truly needs tokio (for example an HTTP client), it owns a private runtime on its own thread and exposes runtime-agnostic futures. That is decided per adapter, in the port plan.
8. **Errors, logging and cancellation.** One `AppError` type in `gitaverse-kernel`, with the same `ErrorCode` set as TypeScript (`thiserror` is allowed for crate-internal error enums that convert into it). Logging uses the `tracing` facade, and only hosts install subscribers. Cancellation uses a kernel `CancellationToken`, the port of `AbortSignal` and the kernel signal helpers. Details are in the coding standards.
9. **Accessibility gate.** No release ships until the GPUI app passes `cargo xtask check-a11y` and a screen-reader checklist run by a person (Orca on Linux, NVDA and Narrator on Windows, VoiceOver on macOS) covering the commit graph, the file lists, the diff view and every dialog. Both are described in [accessibility.md](../../documentation/accessibility.md). If GPUI's AccessKit support is not good enough on a platform by then, the release waits or that platform ships as a preview.
   - **The commit graph is a virtualised list.** It reports the number of loaded commits as its size. Each commit on screen is an item named by its summary, author, relative date, refs and lane, with its position in the history. Moving through the history with the keyboard scrolls the graph, so the selected commit always has its item and is the list's active descendant.
   - **Not one node per commit of the whole history.** Amended on 2026-10-28; the decision first asked for "one accessible row per commit". Read literally, that means 100,000 accessibility nodes built on every frame for a large history. GPUI builds the tree each frame from laid-out elements, so this would spend the 60 fps budget of ADR-0006 decision 1 on nodes a screen reader does not use: it reads the focused item and its position, not off-screen rows. This is the WAI-ARIA pattern for virtualised lists (`aria-setsize` and `aria-posinset`), which AccessKit carries as size and position in set and AT-SPI and UI Automation pass on to the screen reader.

### What still stands from ADR-0001

- The **git-CLI-first engine**, with every write and network operation done by the real `git` binary. Only the optional gitoxide accelerator is dropped.
- The **phasing rule**: core logic first, headless and tested, then the UI.
- The product requirements: Windows, Linux and macOS on x64 and arm64, a 100k+ commit graph, a 3-way merge editor, an embedded terminal, OS-keychain credentials, OAuth in the system browser, theming, keyboard-driven UX, accessibility, auto-update, signed installers.
- **Security rules** that do not depend on Electron: OAuth in the system browser, no plaintext secret storage, the `Secret` type and redaction, and the allowlisted git environment.

What no longer applies: Electron, the renderer sandbox, CSP, the IPC allowlist and fuses, `utilityProcess`, `safeStorage`, electron-builder and electron-updater, CodeMirror, xterm.js, node-pty and `@parcel/watcher`. Their Rust replacements are listed in the port plan.

## Consequences

**Positive**

- No browser runtime, so installs and memory should be a fraction of Electron's. The memory gate becomes a regression budget rather than a go/no-go risk.
- One language and one toolchain. Native add-ons (watcher, pty) become ordinary crates.
- The ported core keeps its tested design. Parsers keep their golden corpora, and ports keep their contract suites.
- Rust's type system enforces what TypeScript enforced by lint: newtypes instead of brands, exhaustive `match` instead of `assertNever`, and `Result` everywhere.

**Negative / costs, and the risks recorded in ADR-0001 and the research**

| Risk | Impact | Mitigation |
|---|---|---|
| GPUI is pre-1.0. Most users pin a Zed git tag, and breaking changes are common | Upgrade churn, or getting stuck on an old revision | Pin GPUI and GPUI Kit to one git revision in `[workspace.dependencies]`. Upgrade on a fixed schedule, in a dedicated PR. Keep GPUI types inside `gitaverse-desktop`, behind the `gitaverse-ui-model` layer. The core never sees GPUI |
| Zed reprioritises GPUI for its own needs | Bus factor | GPUI is Apache-2.0, so it can be forked. Third-party maintenance exists (GPUI Kit, Longbridge). The UI-agnostic core keeps a toolkit swap to one crate |
| Accessibility: AccessKit only since May 2026, screen-reader support missing on Windows (issue #41138) and partly on branches | Screen-reader users locked out, which misses a stated P1 goal | Accessibility gate before any release (decision 9). Give the graph a row-per-commit accessibility tree. Contribute fixes upstream. Track the upstream issues in the backlog |
| Packaging, auto-update and signing are DIY | Release friction | cargo-packager (deb, rpm, AppImage, dmg, NSIS/MSI) plus a signed updater (`cargo-packager-updater` or Velopack), and a Flatpak manifest. Notarise on macOS. Sign through SignPath or Azure Trusted Signing on Windows. Decided in the GPUI-app wave |
| Thin docs ("read the Zed source") and long compile times | Slower UI work | Write our own `desktop-ui.md` patterns as we learn them. Keep crates small for incremental builds. Keep UI logic in `gitaverse-ui-model`, which is testable without GPUI |
| GPU and driver problems (DX11 required on Windows, old Linux GPUs, VMs) | The app does not start for some users | Document the requirements. Smoke-test in VMs in CI. Show a clear error at start-up |
| Smaller contributor pool than TypeScript | Slower community growth | Good architecture docs. `good first issue` labels in the non-UI crates (parsers, adapters). The coding standards keep crates uniform |
| A long side-by-side period: two implementations to keep consistent | Double maintenance | Feature work on the TypeScript core stops except for bug fixes, which also get a Rust test. Shared golden corpora. Packages are deleted as soon as parity is proven |
| Runtime-agnostic async excludes tokio-only crates (`reqwest`, some OAuth and HTTP stacks) | More work for HTTP and hosting adapters | Choose runtime-agnostic HTTP (for example `ureq` on a blocking thread pool, or `isahc`) in the adapters wave. An adapter-private tokio runtime is the documented fallback |

**Follow-up**

- [Rust port plan](../rust-port-plan.md): the crate map, the dependency graph, the waves and the parity rules.
- [Rust coding standards](../../documentation/rust-coding-standards.md): the rules for `crates/`.
- `architecture.md`, `coding-standards.md` and `testing.md` describe the TypeScript core and stay valid for it. They are rewritten for Rust as each layer reaches parity.
- CI: add a Rust job (`npm run rust:check`, then `npm run rust:test:int` on the OS × git matrix) next to the TypeScript jobs.
- A later ADR records the GPUI revision policy, the packaging and updater choice, and the HTTP client choice, when those waves start.
