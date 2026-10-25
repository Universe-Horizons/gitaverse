# ADR-0001: Tech stack

> **Superseded in part by [ADR-0004](0004-rust-and-gpui.md) (2026-10-25).** The product moves to Rust, with GPUI for the desktop UI. Electron, TypeScript and the optional gitoxide accelerator no longer apply. The git-CLI-first engine, the headless-core-first phasing and the product requirements below still stand.

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-20

## Context

We need a cross-platform desktop app (Windows, Linux and macOS on x64 and arm64) with a high-performance commit graph (100k+ commits) and solid Git operations. It also needs a syntax-highlighted diff view, a 3-way merge editor, an embedded terminal, OS-keychain credential storage, OAuth to Git hosts, theming, keyboard-driven UX, accessibility, auto-update, signed installers for every OS, and a footprint visibly lighter than GitKraken. As a volunteer open-source project, it also needs a stack that many contributors can work on.

Full research: [Desktop Stack Research](../../research/desktop-stack/README.md) (2026-10-20).

## Options considered

18 candidates were scored on 10 weighted criteria. The weighted totals below are out of 5. See the [full score matrix](../../research/desktop-stack/README.md#weighted-score-matrix).

### UI shell

| Option | Score | Pros | Cons |
|---|---|---|---|
| Electron + TypeScript | 3.91 | Mature; same stack as GitKraken and GitHub Desktop; CodeMirror 6, xterm.js, electron-builder/updater; largest contributor pool; one rendering engine on every OS | Heaviest memory and disk footprint (about 400 MB on disk); 8-week upgrade cadence; 3-way merge editor still custom |
| Qt 6 with C++ | 3.86 | Best performance and memory profile; 5-year LTS; strong accessibility; GitAhead/Gittyup precedent | Slow C++ iteration; smaller contributor pool; custom terminal and merge editor; no built-in updater; LGPL obligations |
| GPUI (Zed) + GPUI Kit (Rust) | 3.85 | Fastest GPU rendering; editor-grade text components; native gix/git2; rgitui precedent | Pre-1.0 churn; AccessKit only on a branch; DIY packaging; thin docs |
| Tauri 2 (Rust + TS web UI) | 3.77 | Tiny installers; best Rust Git backend; reuses the web components | WebKitGTK on Linux (NVIDIA/Wayland breakage, slow canvas paths); small RAM gain over Electron; CEF runtime only in Tauri 3 alpha |
| egui, iced, Slint, Dioxus, Makepad (Rust native) | 2.76-3.68 | Lean binaries; native Rust Git | Missing editor/diff/terminal widgets, accessibility or stability |
| Wails (Go + webview) | 3.63 | Same web components; small binary | v3 still beta; WebKitGTK risk; small core team |
| Avalonia (C#) | 3.61 | SourceGit precedent; low memory | Paid Pro components; Wayland in preview; young terminal |
| PySide6, Compose, Flutter, JavaFX, GTK4, Fyne/Gio, .NET MAUI | 2.47-3.50 | Varies | Performance (Python), accessibility (Compose/Flutter), weak off Linux (GTK4), no editor (Flutter/Fyne), no Linux support (MAUI) |

### Git engine

| Option | Pros | Cons |
|---|---|---|
| `git` CLI wrapper | Full feature coverage; matches the user's git config, hooks, SSH and signing; GitKraken's move to it gave 100-480% speed-ups | Process spawn overhead; output parsing |
| libgit2 (`git2-rs`, NodeGit, LibGit2Sharp) | Fast, in-process | Lags CLI git (LFS, SSH, hooks); NodeGit is stale |
| gitoxide (`gix`) | Pure Rust; fast reads | Still maturing for write operations; no official Node bindings |
| Hybrid | CLI for writes and network, library for read hot paths | Two code paths |

## Recommendation (from research, 2026-10-20)

_This is the research recommendation, not a decision. The team decides._

- **UI stack:** Electron (an even-numbered stable major) + TypeScript with Solid or Svelte (React acceptable). The commit graph is a custom Canvas2D/WebGL renderer with an ARIA mirror. CodeMirror 6 provides diff and blame. The **3-way merge editor is a custom build**. xterm.js 6 + node-pty provide the terminal. `safeStorage` holds secrets and **refuses to store them on the `basic_text` backend**. electron-builder + electron-updater handle packaging, with Flatpak as a first-class Linux channel.
- **Git engine:** a hybrid with the git CLI first. The bundled (dugite) or system `git` does all writes and network operations, running in a `utilityProcess` worker pool with NUL-delimited porcelain parsing. An optional gitoxide accelerator (napi-rs addon) handles graph walking, lane layout and status, and ships only if the spike shows the CLI is too slow.
- **Condition:** adopt only if the [validation spike](../../research/desktop-stack/README.md#validation-spike) passes its gates. The main gate: total PSS across all processes ≤ 250 MB with a 100k-commit repo open, and at least 30% below GitKraken 12.x on the same machine. These figures are proposed and the team should confirm them.
- **Runner-up / fallback:** Qt 6 with C++ (optional Rust core via cxx-qt), if the memory gate fails by a wide margin. GPUI is the option to watch once it has a tagged release with AccessKit.
- **Why:** Electron is first in three of four weight sets, has direct Git-GUI precedent, the largest contributor pool and a single rendering engine on Linux. Its lead is only 0.05, so the footprint question is settled by measurement, not by weights. See [What the challenge changed](../../research/desktop-stack/README.md#what-the-challenge-changed).

## Decision

Accepted on 2026-10-20: adopt the recommendation above — **Electron + TypeScript**, with the **git CLI** as the Git engine (optional gitoxide accelerator later). The memory gate stays as a validation step for the UI phase.

Phasing: the core logic (Git engine, domain, services) is built and tested first, headless, before any UI work.

## Consequences

_If the recommendation is adopted:_

**Positive**
- The fastest path to an MVP. Mature libraries cover the diff view, terminal, command palette, theming and packaging. Patterns proven by GitKraken and GitHub Desktop can be reused.
- The most potential contributors (TypeScript + web). Setup is just Node and a package manager; a Rust toolchain is needed only for the optional accelerator.
- The real git CLI means hooks, SSH config, signing, LFS, credential helpers and `includeIf` work the same way they do in the terminal.
- One Chromium engine behaves the same on all OSes, which avoids WebKitGTK problems on Linux.

**Negative / costs**
- **Footprint:** installs of about 400 MB on disk and multi-process RAM use. The "lighter than GitKraken" pitch becomes "lighter than GitKraken, under published budgets". It has to be backed by CI memory budgets and public benchmarks.
- **Maintenance:** one Electron major upgrade every 8 weeks (a pinned even major, Renovate and a smoke-test matrix).
- **Custom work** remains for the canvas commit graph and its accessibility mirror, the 3-way merge editor (several weeks), and git output parsers with golden-file tests across git versions.
- **Security discipline:** sandboxed renderers, a strict CSP, a typed IPC allowlist, hardened fuses, OAuth in the system browser.
- **Linux secrets:** no token storage without a real secret store (portal, libsecret or GCM). Some users will have to set one up.
- **Signing:** Apple Developer ID costs money (needs funding). Windows signing goes through a free OSS programme or Azure Trusted Signing.

**Follow-up**
- [Architecture](../../documentation/architecture.md) adopts the module layout (engine behind adapters, workers off the renderer).
- A later ADR picks the UI framework (Solid / Svelte / React).
- A later ADR decides whether to ship the gix accelerator, based on the spike benchmark.
- If a spike gate fails, this ADR is re-opened with Qt 6 C++ as the leading option.
