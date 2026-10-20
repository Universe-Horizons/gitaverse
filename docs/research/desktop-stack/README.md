# Desktop Stack Research

- **Date:** 2026-10-20
- **Status:** Research complete. Feeds [ADR-0001: Tech stack](../../management/decisions/0001-tech-stack.md), which is still **Proposed**. The team makes the decision.

## Question

Which language and UI stack should Git-Averse use for a desktop Git GUI that runs on Windows, Linux and macOS (x64 + arm64), is fast on very large repositories, and can be built and maintained by a volunteer open-source community? Which Git engine approach should sit underneath it?

## Requirements

Taken from [GitKraken technical & market research](../gitkraken/07-technical-and-market.md) and the [feature catalogue](../../documentation/features.md).

| Area | Requirement | Brief priority |
|---|---|---|
| Platforms | Windows, Linux, macOS on x64 and arm64; Linux packages include Flatpak, AppImage, deb, rpm and AUR | P0 (arm64 P1) |
| Commit graph | Smooth with 100k+ commits: virtualised rows, canvas/GPU drawing, lane layout off the UI thread | P0 |
| Diff / merge | Fast syntax-highlighted diffs, hunk and line staging, a 3-way merge-conflict editor | P0 |
| Git access | git CLI as the engine ("Git Executable"), bundled or system git; libgit2/gitoxide only for read hot paths | P0 |
| Terminal | Embedded multi-tab terminal (PowerShell/cmd, bash/zsh) | P2 |
| Integrations | OAuth to GitHub/GitLab/Bitbucket/Gitea/Azure DevOps; tokens kept in the OS keychain | P0/P1 |
| UX | Command palette, rebindable keys, JSON themes, light/dark/high contrast | P0/P1 |
| Accessibility | Screen reader, keyboard-only and high-contrast support, including for the graph | P1 |
| Distribution | Installers, code signing and notarisation, auto-update (Linux can use the package manager) | P0/P1 |
| Footprint | Visibly "lighter than GitKraken" (GK docs advise "restart daily to clear accumulated memory") | Differentiator |
| Project health | Permissive OSI licence, large contributor pool, mature and long-lived stack | Survival |

## Candidates

| File | Candidates | One-liner |
|---|---|---|
| [01-electron.md](01-electron.md) | Electron + TypeScript (React/Svelte/Solid/Vue) | Lowest risk and fastest to build, with the best editor/terminal/packaging ecosystem and Git-GUI precedent (GitKraken, GitHub Desktop); heaviest footprint. |
| [02-tauri.md](02-tauri.md) | Tauri 2 (Rust + TS web frontend) | Best Rust Git backend and tiny installers, but WebKitGTK on Linux has documented rendering and packaging problems. |
| [03-rust-native.md](03-rust-native.md) | GPUI + GPUI Kit, iced, Slint, egui, Dioxus Native, Makepad | GPUI is the only Rust toolkit with editor-grade text and diff building blocks; it is pre-1.0. The others lack editors, accessibility or stability. |
| [04-qt-gtk.md](04-qt-gtk.md) | Qt 6 C++, Qt 6 via PySide6, GTK4 + libadwaita | Qt C++ has the best performance and memory profile, a 5-year LTS and GitAhead/Gittyup as precedent; development is slower. GTK is weak off Linux. |
| [05-dotnet-jvm.md](05-dotnet-jvm.md) | Avalonia, Compose Multiplatform, JavaFX/Swing, .NET MAUI | Avalonia is proven by SourceGit. The JVM options are heavy and have weak Linux accessibility. MAUI has no Linux support. |
| [06-flutter-go.md](06-flutter-go.md) | Flutter desktop, Wails, Fyne/Gio | Wails is "Tauri with Go", but v3 is still beta. Flutter has no diff/merge editor. Fyne/Gio would need everything built from scratch. |

## Weighting

Scores are 1-5 per criterion. The weighted total is Σ(weight × score) / 100. The weights below are the **final** ones, after the challenge (see [What the challenge changed](#what-the-challenge-changed)).

| Criterion | Weight | Draft | Rationale |
|---|---|---|---|
| Performance on large repos | 15 | 15 | GitKraken users' top complaint. A smooth graph at 100k+ commits is a P0 promise. |
| UI components (editor, diff, merge, terminal) | 15 | 15 | The diff view, 3-way merge editor and terminal cost the most to build from scratch. |
| Contributor pool | 12 | 12 | A volunteer project survives only if many people can contribute. GitAhead was abandoned for lack of maintainers. |
| Memory and binary size | **10** | 8 | Supports the "lighter than GitKraken" pitch. Raised after the challenge. It is also enforced as a go/no-go gate in the spike rather than by weight alone. |
| Git library ecosystem | 10 | 10 | The brief already picks the git CLI as the engine, so in-process libraries are a bonus for read hot paths. |
| Cross-platform packaging / update / signing | 10 | 10 | Three OSes on two architectures are P0. DIY installers drain a small team. |
| Maturity / longevity | 10 | 10 | Stack churn costs volunteers time; the project needs a stack that will still be maintained in 5+ years. |
| Native feel / accessibility | 7 | 7 | Accessibility is P1. It depends more on ARIA/AccessKit discipline than on the toolkit. |
| Dev velocity | **6** | 8 | Lowered after the challenge because it overlaps with the contributor pool and components criteria. |
| Licensing | 5 | 5 | Almost every candidate is permissive. This only separates the GPL/LGPL/attribution cases (Slint, Qt). |
| **Total** | **100** | 100 | |

## Weighted score matrix

Columns: Perf = performance on large repos, Git = Git library ecosystem, UI = editor/diff/merge/terminal components, Pkg = packaging/update/signing, Mem = memory and binary size, A11y = native feel/accessibility, Vel = dev velocity, Contrib = contributor pool, Mat = maturity/longevity, Lic = licensing. Weights are in the header row. \* = score changed by the challenge.

| # | Candidate | Perf (15) | Git (10) | UI (15) | Pkg (10) | Mem (10) | A11y (7) | Vel (6) | Contrib (12) | Mat (10) | Lic (5) | **Final** | Draft |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | [Electron + TypeScript](01-electron.md) | 3 | 3 | **4**\* | 5 | 2 | 3 | 5 | 5 | 5 | 5 | **3.91** | 4.12 |
| 2 | [Qt 6 with C++](04-qt-gtk.md) | 5 | 4 | 3 | 4 | 4 | 4 | 2 | 3 | 5 | 4 | **3.86** | 3.82 |
| 3 | [GPUI (Zed) + GPUI Kit](03-rust-native.md) | 5 | 5 | 4 | 3 | 4 | 3 | 3 | 3 | 3 | 5 | **3.85** | 3.83 |
| 4 | [Tauri 2 (Rust + TS)](02-tauri.md) | 3 | 5 | 4 | 3 | 4 | 3 | 3 | 4 | 4 | 5 | **3.77** | 3.75 |
| 5 | [egui (eframe)](03-rust-native.md) | 3 | 5 | 3 | 3 | 4 | 3 | 4 | 4 | 4 | 5 | **3.68** | 3.68 |
| 6 | [Wails (Go + system webview)](06-flutter-go.md) | 3 | 4 | **4**\* | 3 | 4 | 3 | 4 | 4 | 3 | 5 | **3.63** | 3.78 |
| 7 | [Avalonia UI (C#/.NET 10)](05-dotnet-jvm.md) | 4 | 3 | 4 | 4 | 4 | 3 | 4 | 3 | **3**\* | 4 | **3.61** | 3.71 |
| 8 | [iced (+ libcosmic)](03-rust-native.md) | 4 | 5 | 3 | 3 | 4 | 2 | 3 | 3 | 4 | 5 | **3.58** | 3.56 |
| 9 | [Qt 6 via PySide6 + pygit2](04-qt-gtk.md) | 3 | 4 | 3 | 3 | 3 | 4 | 4 | 4 | 4 | 4 | **3.50** | 3.52 |
| 10 | [Slint](03-rust-native.md) | 3 | 5 | 2 | 3 | 5 | 4 | 4 | 2 | 4 | 3 | **3.36** | 3.34 |
| 11 | [Compose Multiplatform Desktop](05-dotnet-jvm.md) | 4 | 3 | 3 | 3 | 2 | 2 | 4 | 4 | 4 | 5 | **3.36** | 3.40 |
| 12 | [Flutter desktop](06-flutter-go.md) | 4 | 3 | 3 | 3 | 4 | 2 | 4 | 3 | 3 | 5 | **3.34** | 3.34 |
| 13 | [JavaFX / Swing](05-dotnet-jvm.md) | 3 | 4 | 3 | 3 | 2 | 3 | 3 | 3 | 4 | 4 | **3.15** | 3.17 |
| 14 | [GTK4 + libadwaita](04-qt-gtk.md) | 4 | 3 | 3 | 2 | 4 | 2 | 3 | 2 | 3 | 5 | **3.06** | 3.04 |
| 15 | [Dioxus Native (Blitz)](03-rust-native.md) | 2 | 5 | 2 | 3 | 4 | 2 | 3 | 3 | 1 | 5 | **2.83** | 2.81 |
| 16 | [Makepad](03-rust-native.md) | 4 | 5 | 2 | 2 | 4 | 1 | 2 | 1 | 2 | 5 | **2.76** | 2.72 |
| 17 | [Fyne / Gio](06-flutter-go.md) | 2 | 4 | 2 | 3 | 4 | 1 | 3 | 2 | 3 | 5 | **2.74** | 2.72 |
| 18 | [.NET MAUI](05-dotnet-jvm.md) | 3 | 3 | 2 | 1 | 3 | 3 | 2 | 2 | 2 | 5 | **2.47** | 2.45 |

### Sensitivity

The top three are within 0.06 of each other, so **the numbers alone do not pick a winner**. How the order changes with the weights:

| Weight set | 1st | 2nd | 3rd | 4th |
|---|---|---|---|---|
| Final (above) | Electron 3.91 | Qt C++ 3.86 | GPUI 3.85 | Tauri 3.77 |
| Draft weights, corrected scores | Electron 3.97 | GPUI 3.83 | Qt C++ 3.82 | Tauri 3.75 |
| All criteria equal (10 each) | Electron 4.00 | Qt C++ / GPUI / Tauri / egui 3.80 (tie) | | |
| Skeptic's set (memory 15, contributors 8, velocity 6, components 12; normalised) | Qt C++ 3.93 | GPUI 3.89 | Tauri / Electron 3.77 (tie) | |

Electron leads in three of the four sets. It loses its lead only when memory is weighted above contributor pool. That is why the recommendation is **conditional**: the memory question is settled by measurement in the spike, not by tuning weights.

## Recommendation

**Electron (current even-numbered stable major) + TypeScript, adopted conditionally: the memory/footprint gate in the validation spike must pass.**

**UI stack**
- Electron with a hardened config: `contextIsolation`, `sandbox`, no `nodeIntegration`, strict CSP, Electron fuses set, and a typed IPC allowlist over MessagePort.
- A lightweight reactive UI: Solid or Svelte. React is acceptable if it brings more contributors.
- **Commit graph:** custom Canvas2D renderer (WebGL if needed) drawn outside the UI framework, with row virtualisation. Never React/DOM rows. An off-screen ARIA `treegrid` mirror of the visible rows makes it accessible.
- **Diff and blame:** CodeMirror 6 (`@codemirror/merge` two-pane and unified views) with syntax highlighting. Use CodeMirror 6 rather than Monaco to save memory.
- **3-way merge editor:** a **custom component** (base/ours/theirs + result), built from several CodeMirror 6 instances with synchronised scrolling and conflict-chunk actions. Budget several weeks for it. No web library ships one, and the same is true on every other stack.
- **Terminal:** xterm.js 6 + node-pty, lazy-loaded.
- **Secrets:** `safeStorage`, with a hard rule: if `getSelectedStorageBackend()` returns `basic_text` (Linux without a secret store), refuse to store the token. Offer the user the libsecret/git-credential-manager path, the Flatpak secret portal, or session-only tokens instead.
- **OAuth:** system browser with PKCE via loopback redirect or deep link, or the device flow.
- **Packaging:** electron-builder (NSIS/MSI, notarised DMG, AppImage/deb/rpm) + electron-updater on Windows/macOS. Flatpak is a first-class Linux channel; Linux package managers handle their own updates.

**Git engine: a hybrid with the git CLI first**
- The real `git` binary does every write and network operation and is the source of truth. It is bundled through dugite (portable Git 2.53+ with LFS), with a setting to use the system git instead.
- git runs in an Electron `utilityProcess` worker pool that streams parsed output: NUL-delimited `log --format`, `diff --raw -z` / `--patch`, `status --porcelain=v2 -z --branch`, long-lived `cat-file --batch`, `for-each-ref --format='%(ahead-behind:HEAD)'`.
- Behind a clean engine interface sits an **optional** Rust read-path accelerator: gitoxide (`gix`) as a napi-rs addon or sidecar, used for graph walking, lane layout and status on 100k+ commit repos. It ships only where the spike shows the CLI path is too slow.
- Keep the domain/engine layer independent of Electron APIs, with adapters for fs, process, keychain and windowing. Keep the parser golden-file corpus independent of language, so it can be reused if a native fallback is ever needed.

**Why**
1. **Top of the corrected ranking (3.91) in three of four weight sets.** It is the only candidate that scores 5 on packaging, dev velocity, contributor pool, maturity and licensing at the same time.
2. **Direct precedent:** GitKraken (Electron + bundled git CLI) and GitHub Desktop (Electron + TS + dugite) ship this architecture on all three OSes and both architectures.
3. **Components:** syntax-highlighted diff, two-pane merge view, terminal, command palette and theming come from mature libraries (CodeMirror 6, xterm.js). The 3-way merge editor is custom on every stack, so this does not count against Electron relative to the others.
4. **One rendering engine:** a single bundled Chromium. Tauri and Wails use WebKitGTK on Linux, and GitButler's LINUX.md documents NVIDIA/Wayland blank screens, the `WEBKIT_DISABLE_COMPOSITING_MODE=1` workaround that turns off GPU rendering, and high CPU. That directly threatens the commit graph for the Linux-first audience.
5. **A git-CLI-first engine matches the brief (P0 "Git Executable").** GitKraken's own move to the CLI fixed LFS, SSH config, hooks and signing, and gave speed-ups of 100-480%. Node's weak in-process libraries (stale NodeGit, slow isomorphic-git) therefore matter little.
6. **Largest contributor pool** (TypeScript + web). This addresses the main long-term risk for a volunteer GitKraken alternative.
7. **Licensing:** the whole stack is MIT/Apache and Electron is under the OpenJS Foundation.

**The cost, stated openly:** Electron's footprint is the worst of the leading options. The median Electron app is about 400 MB on disk versus about 26 MB for Tauri (Desktop Insights, June 2026), and GitHub Desktop 3.5.6 is about 427 MB on macOS arm64. If the stack is adopted, the pitch becomes **"lighter than GitKraken, under published budgets"** rather than "light". If the spike cannot show that, the recommendation flips to the runner-up.

## Runner-up

**Qt 6 with C++ (Widgets for the graph and lists, QML where useful; an optional Rust core via cxx-qt) — 3.86.**

- It has the best combined performance (5) and memory (4) of the top group, a 5-year LTS (6.8 to 2029, 6.12 LTS in September 2026), mature accessibility (UIA/NSAccessibility/AT-SPI), and Git-GUI precedent in GitAhead, Gittyup, QGit and GitQlient.
- Its gaps are a cross-platform terminal (ptyqt/anytermqt are small projects; QTermWidget has no Windows support), a custom merge editor (the web stack needs one as well), slow C++ iteration, a smaller contributor pool, LGPL compliance, and no built-in updater (Sparkle/WinSparkle/Velopack).
- **When to switch:** the Electron memory gate fails by a wide margin (see the spike), or the team decides footprint outranks contributor reach.
- **Watch option: GPUI + GPUI Kit (3.85).** It has the best raw performance, a native Rust Git stack, and rgitui already has a 3-way merge view. It is pre-1.0, crates.io is stuck at 0.2.2, packaging is DIY, and AccessKit support is on a branch. Re-evaluate it once GPUI has a tagged release with AccessKit and stable APIs.
- **Why not Tauri 2 (3.77) as the fallback:** it reuses the web frontend, but it does not solve the problem a fallback would exist for. RAM savings over Electron are small (109 vs 128 MB in one July 2026 same-app test). Linux WebKitGTK problems are confirmed. The CEF runtime that would fix Linux is only in Tauri 3 alpha (3.0.0-alpha.7, May 2026), lacks basic webview APIs, and gives back most of the footprint savings. Tauri stays an option only if *disk/installer size* alone becomes the issue and the WebKitGTK risk is accepted.

## What the challenge changed

A skeptic reviewed the draft. The verdict was **upheld with changes**: Electron stays the recommendation, but the margin shrank from 0.29 to 0.05 and the recommendation is now conditional.

| # | Objection | Outcome | Why |
|---|---|---|---|
| 1 | Weights go against the brief's "lighter than GitKraken" pitch; memory should be 15 and contributor pool 8 | **Partly accepted** | Memory raised 8 → 10 and dev velocity lowered 8 → 6 (it overlaps with contributors and components). Contributor pool kept at 12: the brief itself allows "Electron with strict budgets" (07, line 119), and project survival depends on contributors (GitAhead). The skeptic's weight set is shown in [Sensitivity](#sensitivity), and memory is turned into a hard spike gate instead of being settled by weights. |
| 2 | "3-way merge almost for free" is false: `@codemirror/merge` only has a two-pane and a unified view, standalone Monaco is two-way only, and VS Code's merge editor belongs to the workbench | **Accepted, and applied more widely** | Electron UI 5 → 4. **Wails UI 5 → 4 as well** for consistency (same web components; the skeptic did not flag it). A custom 3-way merge editor is budgeted on every stack. GPUI stays 4 (rgitui has a 3-way view). |
| 3 | Footprint is worse than stated (about 400 MB on disk; "80-150 MB" is the compressed installer only) and the < 200 MB RSS budget is unproven | **Accepted** | Memory stays 2. The "risk can be bounded" claim is now a hypothesis tested by a go/no-go gate measuring total RSS/PSS across all processes, plus on-disk size. |
| 4 | "GitButler is hedging with Electron" is overstated: `apps/lite` has no release and is partly on an experiment branch | **Accepted** | Reworded as an experiment. The WebKitGTK problems in LINUX.md are confirmed, so Tauri's Linux scores are unchanged. |
| 5 | A Tauri/CEF fallback "without a rewrite" is weaker than stated: CEF is Tauri 3 alpha only, lacks basic APIs and loses the footprint gain | **Accepted** | Tauri is no longer the runner-up. |
| 6 | safeStorage `basic_text` on Linux needs a hard rule; `isEncryptionAvailable()` may still return true there | **Accepted** | Hard rule added: check `getSelectedStorageBackend()` and refuse to store on `basic_text`. The `isEncryptionAvailable()` behaviour is still to be verified (see gaps). |
| 7 | GPUI accessibility is on a branch, not a tagged release | **Accepted, no score change** | Stays 3; this is listed as a re-evaluation trigger. |
| 8 | Qt C++ is undervalued against this brief and should be the fallback | **Accepted** | Qt 6 C++ is now the runner-up and the named fallback. Its score rose to 3.86 under the final weights. |
| 9 | Avalonia maturity is generous (paid TreeDataGrid/Pro, 11 → 12 breaking migration, Wayland only in preview) | **Accepted** | Maturity 4 → 3 (3.71 → 3.61). Ranking otherwise unchanged. |
| — | The draft's arithmetic | **Confirmed** | The skeptic recomputed the draft totals and they were correct. The final totals here come from the corrected scores and final weights. |

**Nothing was rejected outright.** The only part not adopted was the skeptic's full weight set, because it cuts the contributor pool below what a volunteer project needs. Its result is still published above.

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| **Footprint** undermines the core pitch (Electron median about 400 MB on disk; multi-process RSS) | Go/no-go memory gate in the spike, then CI budgets on every PR. One BrowserWindow, CodeMirror 6 instead of Monaco, lazy-loaded terminal and integrations, graph and parsing kept out of the renderer. Publish benchmarks against GitKraken. Fallback: Qt 6 C++. |
| **Large-repo jank** (GitKraken and GitLens both needed graph rewrites) | Git spawning and parsing in a `utilityProcess` pool. Paged, compact typed-array payloads over MessagePort. Incremental lane layout off the main thread. Canvas/WebGL graph with virtualised rows. Optional gix addon for hot reads. |
| **git CLI parsing fragility and spawn overhead on Windows** | NUL-delimited porcelain formats, long-lived `cat-file --batch`, `commit-graph write --reachable --changed-paths`, opt-in `core.fsmonitor` / `core.untrackedCache`, golden-file parser tests across git versions. |
| **3-way merge editor effort** underestimated | Treat it as a planned work item (several weeks), not a library feature. Prototype it in the spike on a real conflicted rebase. |
| **Electron upgrade treadmill** (8-week majors, 3 supported lines) | Pin an even-numbered major, Renovate plus a smoke-test matrix, avoid deprecated APIs, one upgrade PR every 8 weeks. |
| **Accessibility** of a canvas graph and custom editors | ARIA treegrid mirror with roving focus, CodeMirror 6 accessibility features, axe-core in CI, manual NVDA/VoiceOver/Orca passes each release. |
| **Plaintext tokens on Linux** (`basic_text` backend) | Hard failure: never store on `basic_text`. Offer the secret portal, libsecret/GCM or session-only tokens, and tell the user why. |
| **Code-signing costs** for an unfunded project | SignPath Foundation (free for OSS) or Azure Trusted Signing on Windows. Fund the Apple Developer ID through OpenCollective/GitHub Sponsors. Notarise from GitHub Actions macOS runners. |
| **Electron security** (remote content, IPC) | contextIsolation + sandbox, no nodeIntegration, strict CSP, typed IPC allowlist, OAuth in the system browser with PKCE, hardened fuses. |
| **Lock-in if the stack must change later** | The engine/domain layer sits behind adapters, the gix accelerator is a reusable Rust crate, and the parser golden files do not depend on the language. A Qt/cxx-qt or GPUI fallback could reuse the Rust core and the test corpus. The UI would still need a rewrite, and that cost is accepted. |

## Validation spike

A 10-day spike. Items marked **GATE** are go/no-go: if one fails by a wide margin, the team re-runs the decision with Qt 6 C++ as the fallback. The budget numbers are proposals for the team to confirm.

- [ ] **Days 1-2. Scaffold.** Electron + TypeScript + Solid/Svelte (Vite), hardened security config, typed IPC over MessagePort, `utilityProcess` git worker using dugite-bundled git plus a system-git toggle.
- [ ] **Days 2-4. Commit graph.** Stream `git log --topo-order -z --format=...` for the Linux kernel (about 1.3M commits) and a 100k-commit repo. Compute lanes incrementally in the worker. Render with Canvas2D (WebGL variant if needed) and virtualised rows.
  - [ ] Pass: first 500 rows in < 300 ms, full 100k load in < 3 s, 60 fps scroll on a mid-range laptop and on a Linux iGPU, renderer heap < 100 MB.
- [ ] **Day 4. GATE: memory, measured early.** Record the **total RSS and PSS across all processes** (main, renderer, GPU, utility, git children) on Windows 11, macOS arm64 and Ubuntu 24.04, with the 100k-commit repo open. Run GitKraken 12.x on the same repo on the same machines.
  - [ ] Proposed pass: ≤ 250 MB total PSS with the graph open (the target in brief 07) **and** at least 30% below GitKraken. A result > 350 MB, or no clear margin over GitKraken, fails the gate.
  - [ ] Record installer size **and on-disk installed size** for each OS.
- [ ] **Days 3-5. gix accelerator (in parallel).** A napi-rs addon prebuilt for win/mac/linux on x64 + arm64, doing the same log walk and lane layout. Benchmark it against the CLI parser and decide whether the hybrid read path is worth its build complexity.
- [ ] **Days 5-7. Diff and merge.**
  - [ ] CodeMirror 6 side-by-side and inline diff with syntax highlighting on a 20k-line file; opens in < 200 ms with smooth scrolling.
  - [ ] Hunk and line staging through `git apply --cached`.
  - [ ] **Prototype of the custom 3-way merge editor** (base/ours/theirs + result) on a real conflicted rebase. Estimate the full build effort from it.
- [ ] **Days 6-8. Integrations.**
  - [ ] xterm.js 6 + node-pty terminal tab (PowerShell/cmd on Windows, zsh/bash elsewhere), with its memory cost measured.
  - [ ] GitHub OAuth (PKCE loopback and device flow) in the system browser.
  - [ ] **GATE:** `safeStorage` on each OS. Verify that `basic_text` is detected through `getSelectedStorageBackend()` and that storing is refused. Check how `isEncryptionAvailable()` behaves on `basic_text`. Test the Flatpak secret portal.
  - [ ] Command palette with rebindable shortcuts.
- [ ] **Days 8-10. Packaging.** GitHub Actions matrix building signed NSIS/MSI (x64 + arm64), a notarised DMG, and AppImage/deb/rpm/Flatpak (x64 + arm64). electron-updater runs an end-to-end update from v0.0.1 to v0.0.2 on Windows and macOS.
- [ ] **Days 9-10. Measurements, accessibility and report.**
  - [ ] Automated memory/CPU benchmark (idle, 100k graph open, terminal open) on all three OSes, including Wayland + NVIDIA. This becomes the CI budget.
  - [ ] NVDA, VoiceOver and Orca pass over the graph's ARIA mirror and the diff view.
  - [ ] Go/no-go report against every gate, posted to ADR-0001.

## Research gaps

- **No measured multi-process RSS** for any Electron Git GUI (GitHub Desktop, GitKraken) on a common large repo. The memory gate is the first time this will be measured.
- **Tauri vs Electron RAM** rests on one informal same-app test (109 vs 128 MB).
- **`safeStorage.isEncryptionAvailable()` on `basic_text`**: inferred from an Electron commit diff, not confirmed against current docs.
- **No off-the-shelf web 3-way merge component** was confirmed. A wider search (for example, extracting VS Code's merge editor) was not done. Either way the effort estimate comes from the spike prototype.
- **Qt runner-up details** were not prototyped: a Windows terminal widget, the auto-update path, and LGPL distribution on all OSes.
- **GPUI accessibility** is confirmed only on a branch, and the Windows screen-reader issue #41138 is still open.
- **Free OSS code-signing eligibility** (SignPath Foundation, Azure Trusted Signing) has not been checked for Git-Averse.

## Sources

Each claim above is sourced in the candidate files:

- [01-electron.md](01-electron.md): Electron, dugite, electron-builder/updater, safeStorage, CodeMirror/Monaco, xterm.js, GitKraken and GitHub Desktop precedent
- [02-tauri.md](02-tauri.md): Tauri 2/3, WebKitGTK issues, GitButler, gix/git2
- [03-rust-native.md](03-rust-native.md): GPUI/GPUI Kit, rgitui, iced, Slint, egui, Dioxus/Blitz, Makepad
- [04-qt-gtk.md](04-qt-gtk.md): Qt 6 C++/PySide6, GitAhead/Gittyup, GTK4/libadwaita
- [05-dotnet-jvm.md](05-dotnet-jvm.md): Avalonia/SourceGit, Compose Multiplatform, JavaFX/Swing, .NET MAUI
- [06-flutter-go.md](06-flutter-go.md): Flutter desktop, Wails, Fyne/Gio
- [GitKraken technical & market research](../gitkraken/07-technical-and-market.md): product requirements, the git CLI engine rationale, the footprint target

Additional sources cited in the challenge:

- https://github.com/codemirror/merge (two-pane and unified views only; repository archived and moved to code.haverbeke.berlin)
- https://dev.to/this-is-learning/resolving-merge-conflicts-with-visual-studio-code-1mn1 (the 3-way merge editor is part of the VS Code workbench)
- https://desktopinsights.com/blog/state-of-desktop-app-runtimes-2026 and https://desktopinsights.com/apps/github-desktop (on-disk footprint)
- https://upd.dev/gitbutlerapp/gitbutler/src/branch/master/LINUX.md and https://upd.dev/gitbutlerapp/gitbutler/src/branch/commit-graph-experiment/apps/lite (GitButler)
- https://buttondown.com/thewang/archive/rust-daily-digest-2026-05-24/ and https://hub.harborframework.com/tasks/abundant/tauri-apps__tauri-14661 (Tauri 3 CEF status)
- https://electronjs.org/docs/latest/api/safe-storage (safeStorage backends)
- https://upd.dev/longbridge/gpui-component/compare/main...accessbility (GPUI Kit AccessKit branch)
