# ADR-0006: GPUI spike, revision policy, packaging, updater and accessibility

- **Status:** Accepted (2026-10-27, by the user). It amends ADR-0004 decisions 2 and 6
- **Date:** 2026-10-27

## Context

[ADR-0004](0004-rust-and-gpui.md) chose GPUI and GPUI Kit for the desktop app and left four things to the GPUI-app wave (wave 6 of the [Rust port plan](../rust-port-plan.md)): a spike on the hardest views, the GPUI revision policy, packaging and the updater. Its decision 9 also gates every release on a screen-reader checklist. The wave 6 scaffold pinned `gpui-pre` 0.3.9 (a GPUI Kit snapshot of Zed's GPUI at zed@93d7456), `gpui-pre-platform` 0.3.9 and `gpui-component` 0.8.0, and proved that a window opens under `xvfb-run`.

The spike is the example `crates/gitaverse-desktop/examples/gpui_spike` (kept as the UI benchmark). It has four modes:

- **`graph`**: generates a synthetic history, loads it through the real in-process core (`create_core`, `repos.open`, `graph.open`, `graph.rows`, so the lanes come from `gitaverse-graph`), and paints it as the prototype's "Universe". It then pans with wheel events and jumps across the history.
- **`diff`**: our `uniform_list` diff view.
- **`kit-diff`**: GPUI Kit's `Diff` on the same change.
- **`startup`**: the `gitaverse` window, as `gitaverse_desktop::run` opens it.

The accessibility scripts in `a11y/` run Orca and an AT-SPI dump against it.

### Setup

| Item | Value |
|---|---|
| Machine | Intel i7-9700 (8 cores, 3.0 GHz), 46 GB RAM, NVIDIA RTX 3060 Ti (driver 580.178) |
| Software | Ubuntu 24.04, Mesa 25.2.8, git 2.43.0, Rust 1.99.1, release profile with defaults |
| Display | Xvfb 1920×1080×24, window 1280×800, scale 1 (never the real display) |

Two renderers were measured:

- **N (default).** wgpu picks the NVIDIA GPU through Vulkan. Xvfb has no DRI3, so every frame is copied back through the CPU to the X server. This caps the run at about 31 fps (32 ms frames), even for a 50-commit graph. That cap comes from the test environment, not from GPUI.
- **L (lavapipe).** Set with `VK_DRIVER_FILES=.../lvp_icd.json`, this is Vulkan rendered on the CPU. It keeps GPUI's 16 ms refresh: Xvfb reports a 0 Hz mode, so GPUI falls back to 16 ms. It is the worst case for rendering cost, and the CPU it uses competes with the app.

The input was driven as follows:

- **Pan:** a wheel event every 8.3 ms (120 Hz, faster than the refresh), lasting 10 s.
- **Jump:** a random position across the whole content every 16.7 ms, lasting 5 s.
- **Warm-up:** 0.5 s before each measurement.

Two quantities were measured:

- **Interval:** the time between the ends of consecutive drawn frames.
- **Draw CPU:** the time from the root view's `render` to the end of the paint pass. It excludes the GPU submit and present.

### Results: (a) 100,000-commit graph

**The test history.** It has 100,000 commits (`git rev-list --all --count`; an earlier count said 100,001):

- a trunk;
- at most 8 concurrent topic branches, merged back with merge commits;
- a few long-lived branches;
- a tag every 2,000 trunk commits.

This gives 9 lanes and 839,305 band edges. A commit-graph file was written. Generating the repository with `git fast-import` takes 2.5 s.

**Loading through the core:**

| Step | Time |
|---|---|
| `create_core` | 9 to 26 ms |
| `repos.open` | 2 ms |
| First 500 commits (`graph.open` with a limit of 500, then `graph.rows`) | 70 to 77 ms |
| Whole history: `graph.open` | 585 to 600 ms |
| Whole history: 101 `graph.rows` windows | 88 to 111 ms |
| **Whole history: total** | **0.68 to 0.70 s** |
| Data ready to first graph frame | 33 to 45 ms |

**Painting.** The Universe is one custom `Element`:

- it paints only the visible columns;
- lanes are quads, and lane changes are Bézier paths;
- each star is two rounded quads (glow and core);
- the views at 100 % and 50 % zoom draw short ids and ref labels as shaped text;
- it gives one accessible row per visible commit.

**Frame times:**

| Preset (visible commits) | Renderer | Pan fps | Pan interval p50 / p95 / p99 (ms) | Draw CPU p50 / p95 (ms) | Jump fps (interval p95, ms) |
|---|---|---|---|---|---|
| `universe` (prototype at 100 %, about 13) | N | 30.9 | 32.0 / 32.9 / 47.2 | 0.29 / 0.87 | 30.9 (32.4) |
| `universe` | L | **62.2** | 16.0 / 16.2 / 16.5 | 1.19 / 1.31 | 48.3 (32.1; one 287 ms frame) |
| `overview` (50 %, about 26) | N | 30.6 | 32.0 / 33.2 / 46.9 | 0.35 / 0.51 | 30.7 (34.4) |
| `dense` (8 px columns, about 160, every lane) | N | 30.8 | 32.0 / 34.1 / 46.0 | 0.63 / 1.82 | 30.8 (36.2) |
| `dense` | L | 56.2 | 16.0 / 30.9 / 32.0 | 2.76 / 3.94 | 41.6 (33.4) |
| 50 commits (ceiling check) | N / L | 30.3 / 62.5 | | 0.26 / 1.14 | |
| `universe`, accessibility active | L | 62.3 | 16.0 / 16.2 / 16.5 | 1.25 / 1.39 | 48.9 |
| `dense`, accessibility active | L | 53.6 | 16.0 / 32.0 / 32.1 | 1.63 / 4.31 | 53.3 |

### Results: (b) 10,000-line diff

**The test change:**

- 10,000 lines become 10,001;
- 11,378 diff rows, at full context;
- 1,169 changed line pairs, each with word highlights from an LCS over word tokens;
- about 2 % deleted lines and 2 % inserted lines;
- no syntax highlighting.

Building the model, word diff included, takes 10 ms. GPUI Kit's patch parser takes 5 ms.

**Measurements.** "Open to first frame" includes creating the window and the GPU device. An empty window takes 218 to 272 ms (N) or 95 ms (L), so the diff content itself adds about 13 ms.

| View | Renderer | Open to first frame (ms) | Pan fps | Pan interval p50 / p95 (ms) | Draw CPU p50 / p95 / p99 (ms) | Jump fps | PSS (MB) |
|---|---|---|---|---|---|---|---|
| Ours (`uniform_list`, `StyledText` highlights) | N | 274 | 30.6 | 32.0 / 38.3 | 1.54 / 5.46 / 7.76 | 30.6 | 198 |
| Ours | L | 108 | **55.2** | 16.0 / 32.0 | 2.97 / 7.72 / 7.97 | 54.1 | 173 |
| GPUI Kit `Diff` (unified, word emphasis, no syntax) | N | 304 | 30.4 | 32.0 / 41.3 | 2.81 / 8.94 / 12.5 | 31.0 | 210 |
| GPUI Kit `Diff` | L | 109 | 30.5 | 16.1 / 64.5 | 3.75 / 14.1 / 14.4 | 32.7 | 185 |

### Results: (c) accessibility on Linux

The check ran in an isolated D-Bus session: `dbus-run-session` with its own `at-spi-bus-launcher`, and `org.a11y.Status.IsEnabled` set. It used a private Xvfb with Openbox. Orca 46.1 ran with a speech system that does not exist, so it only logs `SPEECH OUTPUT`.

**What GPUI 0.3.9 provides:**

- All four backends create an AccessKit adapter: X11 and Wayland (`accesskit_unix`, AT-SPI), Windows (`accesskit_windows`, UI Automation) and macOS (`accesskit_macos`).
- GPUI activates accessibility only when an assistive technology asks for it (`Window::is_a11y_active`).
- The tree is built during prepaint from elements that have both an id and a role.
- A custom element can add synthetic children (`Element::a11y_synthetic_children`, and the same on `div`).
- `Window::debug_a11y_tree_json` dumps the last tree once accessibility is active.

**What AT-SPI showed:**

- The full tree: frame "Gitaverse graph spike", then toolbar, push buttons, the focusable viewport panel, then a tree table "Commit graph, 100001 commits" with one table row per visible commit. Each row's name is like "Test blame cache (#100000), Developer 19, day 934, refs topic/4, lane 0". A status bar comes last.
- The diff view as a document frame with one table row per visible line, named like "removed line 2: …".
- No measurable frame cost with accessibility active (table above).

**What Orca said.** It announced "Gitaverse graph spike frame", the viewport panel and then every selected commit as the selection moved. The selected commit is a real element over its star, marked `aria_active_descendant` inside the focused viewport. Without a window manager the window never gets focus, and Orca stays silent.

**Gaps:**

1. GPUI's test platform never activates accessibility. The scaffold's canary test records this.
2. The public API cannot point focus or the active descendant at a synthetic node. The real overlay element works around it.
3. Several GPUI Kit widgets have no roles: `Dialog`, `Popover`, `Tooltip`, `Tree`, `Select`, `Switch`, `Radio`, `Slider`, `Notification`, `Accordion`, `VirtualList` and the scroll containers.
4. GPUI Kit widgets that do have roles:
   - `Button` (`Button`/`Link`, toggled);
   - `Input`, `Textarea` and `Editor`, with value and actions;
   - `List`, with `ListItem` position, size and selected state;
   - menus;
   - `Tab`/`TabBar`;
   - table rows;
   - the sidebar menu;
   - the command palette (`ListBox`/`ListBoxOption`);
   - `Diff`, `Checkbox`, `Breadcrumb`, `Alert`, `Stepper` and `Carousel`.
5. GPUI Kit's `Diff` exposes each code line as a label with an empty name. The text is only in the description, and each row has two "Select … line" buttons.
6. Windows (NVDA, Narrator) and macOS (VoiceOver) were not tested here. ADR-0004 cites zed#41138; this snapshot does contain the Windows adapter.

### Results: (d) start-up, memory and size

**Start-up:**

| Measurement | Time |
|---|---|
| `gitaverse --smoke-test`, release binary, wall time from exec to first frame to exit | 0.31 s in 4 of 5 runs, 0.58 s for the first |
| Inside the process: platform init | 15 ms |
| Inside the process: theme, fonts and GPUI Kit | 1.2 ms |
| Inside the process: window to first frame | 218 to 272 ms on N (GPU device and pipeline creation), 95 ms on L |
| Inside the process: `main` to first frame | 234 to 289 ms on N, 110 ms on L |

**Memory of an empty window:**

| Renderer | PSS | RSS |
|---|---|---|
| N | 189 MB | 216 MB (`/usr/bin/time` maximum: 217 MB) |
| N, NVIDIA Vulkan driver only (`VK_DRIVER_FILES`) | 172 MB | |
| L | 138 MB | |

The 189 MB on N breaks down as follows:

- our binary's pages: 29 MB;
- heap: 22 MB;
- NVIDIA user-mode driver: about 75 MB;
- Mesa EGL, gallium and LLVM: 37 MB. They are loaded only because wgpu also enumerates GL adapters.
- the other Vulkan drivers: about 10 MB.

**Memory with the 100k graph open:**

| Allocator setting | PSS | RSS | Peak RSS |
|---|---|---|---|
| Default | 311 to 317 MB | 338 to 344 MB | 361 to 384 MB |
| `MALLOC_ARENA_MAX=2` | 245 MB | 272 MB | 294 MB |

The difference is glibc's per-thread arenas: the background executor's threads keep freed memory. Anonymous PSS falls from 93 MB to 21 MB. Disposing the core gives nothing back. The app's own live data for 100,000 commits is about 20 to 30 MB.

**Size.** The binary is 53 MB as built and 39 MB stripped (9.8 MB with xz). It links only libxcb, libxkbcommon(-x11) and libc. Vulkan, Wayland and fontconfig are loaded at run time.

### Against the budgets

ADR-0001's spike proposed these budgets, and ADR-0004 and the plan carry them as "the memory and start-up budgets":

| Budget | Result |
|---|---|
| First 500 rows < 300 ms | **Met**: 70 to 77 ms |
| Full 100k load < 3 s | **Met**: 0.70 s |
| 60 fps scroll | **Met for the prototype's geometry even on the CPU renderer**: 62 fps at 100 % zoom. The dense stress level reaches 56 fps (p95 31 ms) on the CPU renderer. A GPU on a real display was not measured (the 31 fps ceiling above). |
| ≤ 250 MB total PSS with the 100k repository open | **Missed by default** (311 MB), **met with a two-arena cap** (245 MB), on a machine whose NVIDIA driver alone costs about 75 MB |
| Diff of a large file opens < 200 ms (Electron spike: 20k lines) | **Met**: about 13 ms of content on top of the first frame |
| Start-up | No number existed. This ADR proposes first frame ≤ 500 ms warm and ≤ 1 s cold on the reference machine. **Met**: 0.31 s warm. |

## Options considered

### Diff view

| Option | Pros | Cons |
|---|---|---|
| **Our `uniform_list` view over the ui-model diff model** | Cheapest draw CPU (p95 5.5 ms on N); 55 fps on the CPU renderer; full control of roles and names; the model stays in `gitaverse-ui-model` (rust-coding-standards.md §15.1) | We write folding, selection and copy |
| GPUI Kit `Diff` | Folding, split view, selection, copy, conflict parts | 1.5 to 2× our draw CPU; 30 fps with p95 64 ms on the CPU renderer; its model lives inside the widget; empty accessible names for code lines |

### GPUI revision policy

| Option | Pros | Cons |
|---|---|---|
| Zed git revision (ADR-0004 text) | Any Zed commit | GPUI Kit's releases require the `gpui-pre` snapshot crates, so two incompatible `gpui` crates; no GPUI Kit |
| **Exact `gpui-pre` + `gpui-pre-platform` + `gpui-component` triple from crates.io, bumped on a schedule** | Immutable, checksummed snapshots; GPUI Kit tested against them; `gpui-pre` is published weekly (0.3.0 to 0.3.10 between 2026-09-03 and 2026-10-26), `gpui-component` every 1 to 2 weeks | We depend on GPUI Kit continuing to publish |
| Float on `^0.3` | No bump work | GPUI breaks APIs inside minor versions; non-reproducible builds |

### Packaging

| Option | Pros | Cons |
|---|---|---|
| **cargo-packager 0.11 (CLI in CI only)** | One tool for AppImage, deb, pacman, NSIS, WiX (MSI), .app and dmg; macOS signing and notarisation built in; minisign-signed update artefacts | No rpm (formats: App, Dmg, Wix, Nsis, Deb, AppImage, Pacman); no Flatpak |
| cargo-bundle, cargo-wix, cargo-deb, cargo-generate-rpm separately | Each mature | Four tools and four configurations |
| Velopack (`vpk`) | Delta updates, installers and updates in one tool | .NET packaging CLI in CI; Windows and macOS focus; replaces cargo-packager's formats |

### Updater

| Option | Pros | Cons |
|---|---|---|
| `cargo-packager-updater` 0.2 | Matches cargo-packager's manifest and minisign signatures | Depends on `reqwest`, which brings tokio, which `check-crate-graph` bans (ADR-0004 decision 7) |
| Velopack Rust SDK | Delta updates, rollback | Ties packaging to `vpk`; its own HTTP stack |
| **Our own small updater over `HttpClientPort` with `minisign-verify`** | Runtime-agnostic (ureq, ADR-0005); reuses cargo-packager's manifest format and signatures; small | We implement install and relaunch per format |

### Accessibility checks

| Option | Pros | Cons |
|---|---|---|
| Code review plus a manual screen-reader pass (scaffold) | Nothing to build | Regressions found late; nothing in CI |
| **Headless AT-SPI job on Linux plus manual NVDA, Narrator and VoiceOver passes before releases** | Shown working in this spike (isolated bus, Xvfb, Openbox, Orca log); catches missing roles and names on every PR | Linux only; Orca's log, not a human, judges the speech |

## Decision

1. **GPUI passes the spike and stays.** The gates that can be measured here are met: graph load, first rows, 60 fps for the prototype's geometry even on a CPU renderer, diff open time and start-up. The memory budget is met with the allocator setting of decision 6.
   - **The commit graph** is one custom element. It paints only visible columns, with quads for straight lanes and paths for lane changes. It is never one element per commit.
   - **The diff view** is our own `uniform_list` view over the `gitaverse-ui-model` diff model, with word highlights as `StyledText` highlight ranges. GPUI Kit's `Diff` is not used for the diff view. It is re-evaluated for the 3-way merge editor, because of its conflict parts.

2. **GPUI revision policy.** This amends ADR-0004 decision 2, which asked for a Zed git revision.
   - **What we pin.** The exact (`=`) triple from crates.io: `gpui-pre`, `gpui-pre-platform` and `gpui-component`, with the `gpui-pre` version that `gpui-component` requires. An exact `gpui-pre` version is an immutable snapshot of one Zed revision. Its `Cargo.lock` checksum is what the git pin was meant to give.
   - **When we bump.** Monthly, in the first week of the month, in a dedicated PR. The PR moves to the newest `gpui-component` release that is at least 14 days old (the two-week rule of ADR-0005) and the `gpui-pre` it requires.
   - **Early bumps.** Allowed only for a security fix, a crash or an accessibility fix we need. No bumps in the two weeks before a release.
   - **What the bump PR must pass:**
     - the full workspace gate;
     - every UI view test and the smoke run;
     - the accessibility canary and the AT-SPI job (decision 5);
     - this example's benchmark within a tolerance band against the previous pin on the lavapipe renderer: draw CPU p95 at most +20 %, PSS at most +10 % and first frame at most +20 %, with the numbers in the PR description.
   - **A fix we need before the next snapshot.** A `[patch.crates-io]` entry to a fork tag is allowed for at most one cycle, with a link to the upstream PR.
   - **If GPUI Kit stops publishing** (no release for 8 weeks), we move to a Zed git revision with a vendored GPUI Kit fork. That needs a new ADR.

3. **Packaging with cargo-packager 0.11**, used as a CI tool. It is not a workspace dependency.
   - **Linux:** AppImage, deb and pacman (the AUR's source) from cargo-packager; rpm from `cargo-generate-rpm`. Flatpak is a manifest on Flathub and stays a first-class Linux channel, as ADR-0001 decided.
   - **Windows:** NSIS (per user, the default) and WiX MSI (for managed deployment), x64 and arm64.
   - **macOS:** .app and dmg per architecture, signed with a Developer ID and notarised. Metal shaders already compile at run time (`runtime_shaders`).
   - **Signing:**
     - Windows: Authenticode through the SignPath Foundation programme for open-source projects, or Azure Trusted Signing.
     - macOS: `notarytool`.
     - Update artefacts: minisign (Ed25519), with the secret key held only in the release environment.
   - **Release profile.** The packaging PR adds a `[profile.release]` with `lto = "thin"`, `codegen-units = 1` and `strip = true`, measured with this benchmark. The size today is 39 MB stripped, about 10 MB compressed.
   - **ADR-0004 correction.** ADR-0004's list "deb, rpm, AppImage, dmg, NSIS/MSI" is corrected: rpm comes from `cargo-generate-rpm`.

4. **Updater: our own small updater.** It lives in a host-level crate (`gitaverse-updater`, no GPUI). The core and `gitaverse-desktop` reach it through a port, so tests use fakes.
   - **Fetching and verifying.** It reads a signed JSON manifest in cargo-packager-updater's format through `HttpClientPort` (ureq, ADR-0005). It verifies each artefact with `minisign-verify` against a public key compiled into the binary.
   - **Channels and schedule.** The channels are `stable` and `beta`. It checks at start-up and every 24 h. Users can turn it off in Settings, and nothing is sent beyond the request for the manifest.
   - **Installing:**
     - Windows: after the app quits, run the downloaded NSIS installer in passive mode.
     - macOS: replace the `.app` from a `.tar.gz` atomically, then relaunch.
     - AppImage: replace the file.
   - **Package-manager installs.** deb, rpm, pacman and Flatpak installs never update themselves. They only show that a new version exists.
   - **Not chosen.** `cargo-packager-updater` brings tokio through `reqwest`. Velopack would replace the packaging tool. Delta updates are a later option.

5. **Accessibility gap and plan.** ADR-0004 decision 9 stays the release gate.
   - **Graph pattern.** The graph is a `TreeGrid` with one synthetic `Row` per visible commit. Each row is named "summary, author, date, refs, lane". The selected commit is also a real element, marked `aria_selected` and `aria_active_descendant` inside the focused viewport. The arrow keys, Home and End move it. Orca announced it on every move in this spike.
   - **Diff pattern.** Each visible diff row is a `Row` named "added, removed or unchanged line N: text", built only while `window.is_a11y_active()`.
   - **AT-SPI job on Linux CI:**
     - It runs `dbus-run-session`, `at-spi-bus-launcher` with `IsEnabled`, Xvfb and Openbox.
     - It starts `gitaverse` with a dump flag next to `--smoke-test` (the desktop porter adds it) and reads `Window::debug_a11y_tree_json` and the AT-SPI tree.
     - It asserts the roles and names of the start screen, the graph rows, the panels and every dialog.
     - It replaces "code review only" for Linux.
     - The spike's `a11y/` scripts move into `cargo xtask` when the job is added.
     - An Orca pass that reads the `SPEECH OUTPUT` log runs nightly.
     - CI needs the apt packages `at-spi2-core`, `openbox` and `orca`.
   - **Widgets without roles.** `gitaverse-ui-theme` wraps the GPUI Kit widgets that have none: dialog (`Dialog` role, focus trap, Escape, focus restore), popover, tooltip, tree, select, switch, radio, slider and toast (`Status`/`Alert`). The same fixes go upstream as GPUI Kit PRs.
   - **Upstream GPUI.** We propose two changes: activating accessibility in `TestPlatform`, so view tests can assert names, and a public API that sets focus or the active descendant on a synthetic node.
   - **Windows and macOS.** NVDA, Narrator and VoiceOver passes run on release candidates from the `rust-os-matrix` builds. A platform whose pass fails ships as a preview, per ADR-0004.

6. **Memory.** Two kinds of cost were seen. The GPU driver stack is a large fixed cost outside our control (75 MB for NVIDIA here). Allocator retention is ours to fix.
   - **Allocator retention.** The packaging PR measures two options with this benchmark and keeps the better one: `mimalloc` as `gitaverse-desktop`'s global allocator, or a glibc arena cap set by the launchers (`GLIBC_TUNABLES=glibc.malloc.arena_max=2` in the desktop file, AppRun and Flatpak manifest). Setting it from inside the process would need `unsafe`, which is forbidden.
   - **Upstream GPUI.** We report and propose a change so that GPUI does not enumerate GL adapters when a Vulkan adapter configures the surface (37 MB of Mesa and LLVM here).
   - **The budgets.** They become a nightly benchmark job (ADR-0003 layer B) running this example on lavapipe under Xvfb: ≤ 250 MB PSS with the 100k graph open, and first frame ≤ 500 ms warm. They are reported, never a unit gate, except for the bump band of decision 2. A real-GPU run on a developer machine is recorded before each release.

7. **The spike stays** as `crates/gitaverse-desktop/examples/gpui_spike`, the UI benchmark, with its `a11y/` scripts. It uses only `gitaverse-desktop`'s existing dependencies.

## Consequences

**Positive**

- The hardest views are proven on the pinned GPUI with the real core. The Universe needs about 1 ms of CPU per frame at 100 % zoom and under 4 ms at the dense stress level. A 10,000-line diff adds about 13 ms to opening.
- Loading the whole 100k history through the core takes 0.7 s, and the first 500 commits are ready in 75 ms.
- Linux accessibility works end to end today (AccessKit, AT-SPI, Orca), and it can be tested headless in CI. That closes the scaffold's open question about checking accessible names.
- Pin bumps are routine, reviewable and measured.

**Negative / costs**

| Risk | Impact | Mitigation |
|---|---|---|
| Frame rate on real GPUs was not measured (Xvfb caps GPU presentation at 31 fps) | A GPU-specific stall could go unnoticed | The CPU renderer already meets 60 fps for the prototype's geometry. Record a real-display run on developer machines and before each release |
| Memory over budget without the allocator setting | "Lighter than GitKraken" claim at risk | Decision 6: allocator choice in the packaging PR, nightly PSS benchmark, upstream GL-enumeration fix |
| GPU drivers cost 75 to 110 MB that we cannot control | Budgets differ per machine | Publish numbers per driver (NVIDIA, Mesa, lavapipe) and budget on the reference machine |
| Our own updater | Code to maintain, and security-sensitive | Small surface: signed manifest, minisign-verified artefacts, HTTPS only, contract tests with fakes; package-manager installs never self-update |
| GPUI Kit widgets without roles | Dialogs and menus inaccessible until wrapped | Wrappers in `gitaverse-ui-theme`, the AT-SPI job, upstream PRs |
| Windows and macOS accessibility unverified | Release gate may block those platforms | Manual passes on release candidates; preview status per ADR-0004 |
| Dependence on GPUI Kit's `gpui-pre` snapshots | Stuck if they stop | The 8-week fallback of decision 2 |

**Follow-up**

- **ADR-0004.** Decision 2 points to this ADR (exact `gpui-pre` triple instead of a Zed git revision), and the packaging row of its risk table says rpm comes from `cargo-generate-rpm`.
- **Rust port plan, wave 6.** "Still to decide in the wave" becomes a link to this ADR. The gate adds the AT-SPI job and the benchmark budgets.
- **rust-coding-standards.md §15.5 and §15.6.** Describe the graph and diff accessibility patterns, the active-descendant overlay and the AT-SPI job. §15.7 gets the bump policy and tolerance band.
- **`gitaverse-desktop`.** Add an accessibility dump flag next to `--smoke-test` for the AT-SPI job.
- **CI.** The AT-SPI job (apt: `at-spi2-core`, `openbox`, `orca`) and the nightly benchmark job.
- **Packaging PR.** cargo-packager configuration, `[profile.release]`, allocator measurement, signing secrets.
- **`gitaverse-updater`.** A new crate: plan §3 row, port and contract tests.

## Amendment (2026-10-27, on acceptance)

- **ADR-0004 decision 6.** GPUI is used by `gitaverse-ui-theme`, the four view crates (`-ui-graph`, `-ui-panels`, `-ui-diff`, `-ui-overlays`) and `gitaverse-desktop`, not by `gitaverse-desktop` alone. The intent holds: the core crates, `gitaverse-ui-model` and `gitaverse-ui-repo` never depend on GPUI, so a toolkit swap replaces the theme, view and desktop crates only.
- **JSON key order.** Objects keep insertion order in every crate (serde_json `preserve_order`, enabled workspace-wide), not sorted order. This matches JavaScript objects, so the wire format stays byte-compatible with the TypeScript core and its golden files, and it is the only order that is the same whether a crate is built alone or together with GPUI.

## Notes on decision 6 (2026-10-28, memory budget)

**Measurement.** `cargo xtask measure-memory` replaces the hand-run scripts and the nightly job (GitHub Actions is dropped for now). It builds the release binary (thin LTO, symbols stripped), generates the spike's history once into `target/memory/repo-100k` (the same `git fast-import` stream as `gpui_spike/repo.rs`, 100,000 commits; the head commit matches the spike's repository), and runs the app under `xvfb-run` at 1440×900 with a fresh `HOME`. It waits until the window is viewable, then 8 s, and sums `Pss` from `/proc/<pid>/smaps_rollup` over the app and its child processes. It reports the median of 3 runs, the range, anonymous and file PSS, USS and RSS. `--scenario demo` opens the demo with a click (`xdotool`), `--env` passes an allocator or driver setting, `--breakdown` lists the largest mappings, and `--budget-mb 250` fails the task above the budget.

**PSS depends on the rest of the machine.** Pages of the GPU driver, Mesa and LLVM are shared with every other process that maps them (the X server, the desktop shell, browsers, other Gitaverse windows), and PSS divides each page among them. The same binary read 221 to 230 MB on the empty window with no other Gitaverse process running, and 153 MB with six stray Gitaverse windows of other test runs open. So the task also reports USS (pages only this process maps: the lower bound) and RSS (every page counted in full: the upper bound), and it warns when other Gitaverse processes are running. Allocators are compared on anonymous PSS and USS, which sharing does not move.

**Allocator: glibc's default stays.** Measured on the release binary (i7-9700, RTX 3060 Ti, NVIDIA 580 driver, default driver set, six other Gitaverse processes running, MB, medians of 3 runs):

| Allocator | Empty window PSS | Demo PSS | 100k PSS | 100k anonymous | 100k USS |
|---|---|---|---|---|---|
| glibc, default | 153.5 | 164.2 | 168.7 | 80.8 | 153.4 |
| glibc, `glibc.malloc.arena_max=2` | 153.6 | 164.0 | 166.1 | 78.1 | 150.3 |
| mimalloc 0.1.52 (mimalloc v3) as the global allocator | 205.2 | 208.4 | 246.3 | 152.3 | 230.6 |
| mimalloc, `MIMALLOC_ALLOW_THP=0`, `MIMALLOC_PURGE_DELAY=0` (1 run) | | | 180.0 | 85.9 | 164.3 |

- mimalloc costs 50 to 78 MB more. Most of it is transparent huge pages, which mimalloc v3 allows by default; with them off it is still 5 MB above glibc, and it adds a C build. It was tried and removed.
- The arena cap saves 2.6 MB with the 100k repository (1.5%) and nothing on the empty window or the demo. It cannot be set inside the process without `unsafe` (`mallopt`, or `std::env::set_var` under edition 2024), so it would apply only to launches through the desktop file, AppImage or Flatpak. That gain does not justify a launcher-only setting.
- The spike's retention (anonymous PSS from 93 MB down to 21 MB with two arenas) came from loading all 100,000 commits. The app loads the newest 600, as the prototype did, and its anonymous PSS is about 81 MB with or without a cap. Re-measure with this task if the app starts loading the whole history; `--scenario history-100k` loads it (testing.md, 9.1).
- Start-up was not compared: the machine's load average was about 30 during the runs, so `--smoke-test` wall times were 2.2 to 6.0 s for all three configurations. All 18 smoke runs passed. The chosen option is the existing allocator, so start-up is unchanged.

**Drivers.** These are the same runs with glibc's default allocator and the 100k repository. With the default driver set, PSS is 168.7 MB and USS 153.4 MB. With NVIDIA's Vulkan driver only (`VK_DRIVER_FILES`), PSS is 163.1 MB and USS 149.2 MB. On lavapipe only, PSS is 192.4 MB and USS 183.4 MB, of which lavapipe's device memory (`memfd:allocation`) is 46 MB. With no Vulkan driver at all (`VK_DRIVER_FILES` pointing at a missing file), PSS is 183.8 MB and USS 172.6 MB. In that case wgpu falls back to GL on Mesa's llvmpipe, and `--smoke-test` passes.

**GL enumeration: not fixable here without patching GPUI.** `gpui-pre-wgpu` 0.3.9 creates its instance in `WgpuContext::instance` (`wgpu_context.rs`) with `backends: wgpu::Backends::VULKAN | wgpu::Backends::GL`, hard-coded. It does not read `WGPU_BACKEND` (wgpu's `Backends::with_env` is not called), and GPUI exposes no setting. Creating the GL backend initialises EGL through libglvnd, which loads every vendor's EGL: NVIDIA's EGL and GL core, and Mesa's gallium with LLVM. LLVM and gallium alone were 44 MB PSS with no other Gitaverse process running (11 to 15 MB while six others shared them). Setting an environment variable from `main` needs `unsafe` (edition 2024), which the workspace forbids, and there is no variable to set anyway. We do not fork GPUI (decision 2). (Superseded by the notes of 2026-10-29 below: a safe re-exec sets the loaders' own variables.) The upstream proposal:

> **gpui_wgpu: create the GL backend only when no Vulkan adapter can present.** `WgpuContext::instance` creates every native instance with `Backends::VULKAN | Backends::GL`. On Linux, initialising the GL backend initialises EGL through libglvnd, which loads every installed vendor's EGL implementation. On an NVIDIA machine with Mesa installed, that maps Mesa's gallium driver and libLLVM (about 40 MB PSS) and NVIDIA's EGL and GL libraries into a process that renders with Vulkan. Proposal: (1) build the instance with `Backends::VULKAN` and the display handle; (2) in `select_adapter_and_device`, only if no Vulkan adapter passes the surface configuration test, create a second instance with `Backends::GL` and retry with it; (3) honour `WGPU_BACKEND` through `wgpu::Backends::from_env()` (or `InstanceDescriptor::with_env()`) so users and test rigs can force a backend. Machines without a Vulkan driver keep working through (2). The surface must be created from the instance it is used with, so the renderer recreates the surface when it falls back. Measured with Gitaverse on gpui-pre 0.3.9 (zed@93d7456), Xvfb, an RTX 3060 Ti with the 580 driver, and Mesa 25.2.

**Budget: met on this machine with the default driver set, with a small margin.** On a quiet machine (no other Gitaverse process; median of 3, final code), PSS was 223 MB for an empty window, 234 MB on the demo and 239 MB with the 100k repository: 11 MB under budget. An earlier reading of 178.4 MB was taken with six stray Gitaverse processes sharing the driver pages and understates the cost. The budget is 250 MB. USS is 162.5 MB, the floor whatever else runs. RSS is 304.6 MB, the ceiling if nothing shared a single page, which no desktop session gives. The 263 MB of 2026-10-27 was measured without a release profile. The drop since then comes from thin LTO and stripping and from different sharing on the machine; the two cannot be separated after the fact. Sharing alone moved the result by up to 15 MB between runs. The GL-enumeration fix upstream would lower all of these by about 40 MB on NVIDIA machines with Mesa installed.

## Notes on decision 6 (2026-10-29, GPU drivers by re-exec)

**The 2026-10-28 statements "needs `unsafe`" and "no variable to set" are refuted.** Two loader variables remove the drivers wgpu loads but never renders with. `VK_LOADER_DRIVERS_SELECT` (Vulkan loader 1.3.234 and later) keeps only the Vulkan drivers whose manifest name matches. `__EGL_VENDOR_LIBRARY_FILENAMES` set to a file that does not exist hides every libglvnd EGL vendor, so wgpu's GL backend finds no display and skips GL. Pointing it at NVIDIA's own manifest is not an option: khronos-egl panics on it. A running process cannot set these without `unsafe`, but the binary can run itself again: `std::os::unix::process::CommandExt::exec` on a `Command` with `.env()` is safe Rust, and the PID stays the same.

**Decision: the binary narrows its drivers at start-up** (`gitaverse_desktop::gpu_env`, called in `main` after the askpass branch):

- It reads the PCI vendor of each `/sys/class/drm/card<N>` and maps it to the words of its manifest names: NVIDIA (0x10de) to `nvidia` and `nouveau`, AMD (0x1002) to `radeon` and `amd`, Intel (0x8086) to `intel`, which also covers `hasvk`. It keeps every vendor found, so hybrid laptops keep both GPUs.
- It re-executes only when at least one matching manifest is installed in `/usr/share`, `/usr/local/share` or `/etc` `vulkan/icd.d`. It then sets `VK_LOADER_DRIVERS_SELECT` to `*word*` globs, hides the EGL vendors and sets `GITAVERSE_REEXEC=1`. If the exec fails, the app starts in the first process.
- It leaves the environment alone when it finds no GPU or a vendor it does not know (virtual GPUs among them). It also leaves it alone when the user has already chosen drivers (`VK_DRIVER_FILES`, `VK_ICD_FILENAMES`, `VK_ADD_DRIVER_FILES`, `VK_LOADER_DRIVERS_*`, `__EGL_VENDOR_*`, `__GLX_VENDOR_LIBRARY_NAME`, `__NV_PRIME_RENDER_OFFLOAD`, `DRI_PRIME`, `MESA_VK_DEVICE_SELECT`, `LIBGL_ALWAYS_SOFTWARE`, `WGPU_*`), under Flatpak, AppImage or Snap (their manifests are elsewhere; not measured), and with `GITAVERSE_NO_REEXEC` set.
- **Fallback.** If the narrowed process cannot open its window (`RunOutcome::window_failed`, when no adapter can render it), it runs itself once more. This time it has the inherited environment and `GITAVERSE_REEXEC=fallback`, and nothing is narrowed. This only covers a failure that GPUI returns as an error; a GPUI abort would not trigger it.
- **Children** (git, editors, GPG, the terminal) get the user's environment. `gitaverse_adapter_os::ProcessFacts::live` drops the variables of the re-exec, and the terminal launcher removes them too.

**Measured** on the same release binary, machine and day, with the narrowing switched off by `GITAVERSE_NO_REEXEC=1` for the "before" column. The machine is the i7-9700 with an RTX 3060 Ti, the 580 driver and Mesa 25.2, under Xvfb, with no other Gitaverse process running. Values are MB of PSS, medians of 3 runs:

| Scenario | Before | After | Change |
|---|---|---|---|
| `empty` | 232.0 | 156.9 | −75.1 |
| `demo` | 242.1 | 167.5 | −74.6 |
| `100k` (the budget) | 246.6 | 172.3 | −74.3 |
| `history-100k` settled / peak RSS after a refresh | 655.3 / 791.1 | 579.9 / 670.0 | −75.4 / −121.1 |
| `diff`: big diff / lockfile | 417.7 / 972.3 | 342.2 / 883.6 | −75.5 / −88.7 |
| `cycle` first open | 247.0 | 172.5 | −74.5 |
| `tabs-1` / `tabs-10` / `tabs-25` | 246.0 / 257.8 / 273.1 | 171.2 / 183.7 / 199.0 | about −74 each |
| `soak` first refresh | 247.1 | 172.7 | −74.4 |

The saving comes from three places. GL/Mesa mappings fall from 118.5 to 71.7 MB, the Vulkan driver mappings from 16.5 to 3.2 MB, and `[heap]` from 28.1 to 15.4 MB: lavapipe's and llvmpipe's heaps and threads are gone. Anonymous PSS of the empty window falls from 69.6 to 42.4 MB. The deltas between scenarios (hover storm, cycle slope, MB per tab, soak) did not change. `tabs-25` now meets its 250 MB target. `--smoke-test` start-up is 371 to 381 ms with the re-exec against 413 to 518 ms without it (6 runs each): the exec costs less than loading the drivers it skips. A forced bad selection was tested with a temporary build that selected only `*virtio*`: the window failed, the fallback process ran with the inherited environment, and the smoke test passed. `cargo xtask measure-memory` measures the shipped path and prints, for each run, whether the app narrowed its drivers.

Only one machine (NVIDIA plus Mesa, X11) was measured. Machines with one vendor and no Mesa gain less. Wayland, PRIME offload and AMD or Intel machines were not tested here. The upstream proposal above still stands: it would give the same saving without a re-exec.

## Notes on decision 6 (2026-10-29, capped file diffs and a kept diff frame)

**The diff view no longer scales with the file.** Two causes made `diff` the worst scenario. The view called `build_frame` on every render, so each hover, scroll or unrelated store change rebuilt every row of the selected file with its segments (+87.6 MB after 200 hover events on the 500k-line diff). And `RepoService::diff` asked for the whole patch, so a rewritten lockfile reached 901 MB.

**Decision:**

- `RepoService::diff` passes `max_bytes: MAX_DIFF_BYTES` (4 MiB) unless the caller asks for the whole diff. The core's parser keeps only the complete hunks before the cut, so their indexes match the whole diff, and hunk and line staging (which the core resolves against its own diff) stay correct on a cut diff. `FileDiff::truncated` reports the cut. The note reads "Diff truncated" and a "Show full diff" button (`AppStore::show_full_diff`) reloads the file whole; later reloads of the same file and side (watcher refreshes) stay whole until another file is selected. A diff whose first hunk is already past the cut (a lockfile rewritten in one hunk) shows the note and the button only.
- `DiffView` keeps its frame while a `FrameKey` is unchanged: the diff (compared by `Arc` identity), the selected file, the layout, the selected lines, the demo's staged flags and the monospace advance. The rows depend on nothing else; theme colours are resolved per visible row.
- `DiffState::data` is an `Arc<FileDiff>`, so copies of the state (store updates through `Arc::make_mut`, tab slices) share the diff instead of copying its lines.
- `Segment` colours are `&'static str` theme tokens instead of two `String`s per segment.

**Measured** (same machine and day, release build, medians of 3 runs, MB of PSS; before is the tree with the GPU re-exec):

| Scenario | Before | After |
|---|---|---|
| `diff`: 500k-line diff | 341.7 | 264.5 |
| `diff`: growth after the hover storm | +87.6 | +2.9 |
| `diff`: rewritten 300k-line lockfile | 901.2 | 247.1 |
| `empty` / `demo` / `100k` | 157.7 / 168.3 / 171.7 | 157.3 / 167.4 / 172.2 |
| `history-100k` settled | 575.7 | 539.8 (run-to-run range 515 to 642) |
| `cycle` slope / last close | 0.35 / 2.86 | 0.30 / 3.24 |
| `tabs-25` / `soak` idle | 198.8 / +6.4 | 199.2 / +6.6 |

The scenarios without a large diff are unchanged within run-to-run noise. The 500k-line diff still costs about 92 MB over `100k` for its first 4 MiB of patch: the core's diff cache, the wire copy, `FileDiff` and the frame's rows each hold the text once. Building rows only for the visible range would remove the last of these.

## Notes on decision 6 (2026-10-29, commit details beside the history)

**Loading a commit's details or size no longer copies the history.** The commit list is a copy-on-write `Shared<Commit>`, and the published state shares it. `merge_into_commits` wrote the details of a selected commit and each chunk of background sizes (ten chunks after an open or a refresh) into that list, so `Arc::make_mut` copied the whole history each time. The graph view then found a new list, compared it item by item and rebuilt its `GraphIndex`.

**Decision:** what a real repository loads for a commit after its history (files, body, co-authors, size, signature: `CommitExtra`) goes into `AppState::extras`, a copy-on-write map by commit id (`Extras`, `Arc<HashMap<String, Arc<CommitExtra>>>`). An edit copies the map's ids and pointers (a few hundred entries at most: 400 sizes per repository plus the selected commits) and only the entries it changes. The map is part of the tab slice, so background tabs keep theirs. A refresh keeps the entries of the commits that are still there and drops the others (this replaces `merge_commits`). Readers go through `AppState::detailed` (one commit with its extras, borrowed when there are none: the details panel, `select`) and `AppState::loaded_churn` (the graph passes it to `node_size`, `churn_known`, `size_class` and `demo::churn` for each star, so a frame copies nothing). The `Commit` fields of the same names still hold what the list itself carries: the demo, and commits made in the demo. A selection or a size load now leaves the list pointer-equal, so the graph keeps its index after a pointer compare.

**Measured** (same machine and day, the binaries of the tree before and after, release build, medians of 3 runs, MB of PSS):

| Scenario | Before | After |
|---|---|---|
| `history-100k` settled | 537.2 | 286.1 |
| `history-100k` anonymous / `[heap]` / arenas+anon | 417.2 / 99.3 / 310.2 | 165.8 / 49.9 / 105.8 |
| `history-100k` peak RSS after a refresh | 608.4 | 411.0 |
| `history-100k` per 1000 commits (vs `100k`) | 3.66 | 1.15 |
| `soak` slope, second half (MB per 100 refreshes) | 3.14 | 0.25 |
| `empty` / `demo` / `100k` | 160.0 / 168.1 / 173.4 | 158.3 / 168.3 / 171.9 |
| `diff` 500k-line diff / hover / lockfile | 265.6 / +2.9 / 252.2 | 265.3 / +2.9 / 253.0 |

The ten history copies per open were freed, but glibc kept their pages in its arenas, so most of the saving is retained memory, not only the peak. `history-100k`'s "growth after a refresh" reads higher (+98 against +45) because it starts from the lower settled value; the state after the refresh is about 200 MB lower than before (384 against 582). The other scenarios are unchanged within run-to-run noise.

## Notes on decision 6 (2026-10-29, bounded and released core caches)

**Decision:** caches no longer keep a closed repository's data, and the desktop's ceiling is lower.

- The desktop gives the core a 64 MiB cache budget for diffs and blobs (`DESKTOP_CACHE_BYTES` in `gitaverse-desktop/src/app.rs`), shared by all sessions. The host's default of 256 MiB, more than the desktop's whole memory budget, stays for the server and the CLI. With many tabs open this means more cache misses, and the "Show full diff" of a very large file may not fit in the cache at all.
- The commit-details LRU is bounded by bytes as well as by count: 512 entries and `DETAILS_MAX_BYTES` (4 MiB) of estimated size. A single larger record is not cached.
- On `RegistryEvent::Closed` the host now forgets the repository's search index and invalidates its blame cache, which until now was never invalidated outside tests.
- Closing a tab drops its churn requests (`churn_asked`) and prunes the authors that no commit of an open tab still names.

**Measured** with the `cycle` scenario (open and close the 100k repository 10 times, 5 runs each). The two release builds were measured one after the other on the same day, one of the current tree and one of the same tree with only these changes taken out:

| | Without | With |
|---|---|---|
| PSS after the first open | 170.5 | 171.3 |
| PSS slope per close | 0.38 | 0.44 (0.40 in an earlier set) |
| Last close minus first open | 3.88 | 4.42 (4.21 in an earlier set) |

The difference is about 0.5 MB, within the scenarios' run-to-run noise. The binary's own pages account for 0.8 MB of the first-open difference. `cycle` uses neither blame, search, large commit details nor many diffs, so it cannot show what these bounds save; they cap worst cases rather than the measured scenarios. They are kept for that reason. Both builds still leave about 0.4 MB per cycle behind (target 0.2), so that remaining growth has some other cause.

## Notes on decision 6 (2026-10-30, malloc arena cap by re-exec)

**The 2026-10-28 rejection of an arena cap is reversed.** It was rejected because it "cannot be set inside the process without `unsafe`" and would apply only to launcher starts. The GPU re-exec of 2026-10-29 removes that premise: the narrowed process now also gets `MALLOC_ARENA_MAX=2` (`gitaverse_desktop::gpu_env::plan`), unless the user set `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES`. `GITAVERSE_REEXEC_MALLOC=1` records that the relaunch added it, so children (git, editors, the terminal) get the user's allocator settings back (`gitaverse_adapter_os::relaunch_only_env`). A process that is not narrowed (Flatpak, AppImage, Snap, unknown GPU, the user's own driver choice, `GITAVERSE_NO_REEXEC`) keeps glibc's default.

**Cause of the `cycle` growth.** An `LD_PRELOAD` probe logged `mallinfo2` at every step of `cycle` (HEAD f6b3dc4): bytes in use grew 1.0 MB over the ten cycles (0.5 MB in the first, then about 40 KB per cycle, slowing down), while free bytes kept by glibc grew from 6.8 to 10.8 MB. Per-step `smaps` put the growth in anonymous thread arenas (21.1 to 25.0 MB), not in `[heap]` (+0.5 MB). `malloc_trim(0)` after every step brought the cycle to 0.13 MB per cycle and 1.6 MB, so the growth was memory freed but kept by the arenas of the background threads, not a leak. The remaining ~40 KB per cycle in use was not traced to an owner.

**Measured** (`cycle`, `--runs 2` for the variants, MB): HEAD 0.41 per cycle / 4.37 last close minus first open; `MALLOC_ARENA_MAX=2` 0.13 / 1.94; `MALLOC_ARENA_MAX=4` 0.24 / 2.66; `mmap_threshold=128K` 0.25 / 2.76; that plus `trim_threshold=128K` 0.32 / 3.30; two arenas plus `mmap_threshold` 0.21 / 2.39. Two arenas alone is the best. The shipped path, release builds of the same tree with and without the change, 3 runs each, medians, no other Gitaverse process:

| Scenario | Without | With |
|---|---|---|
| `cycle` slope per close / last close minus first open | 0.40 / 4.17 (misses) | 0.17 / 2.12 (meets) |
| `cycle` first open | 173.7 | 172.5 |
| `empty` | 160.6 | 160.5 |
| `100k` (the budget) | 173.8 | 172.6 |
| `soak` first refresh / idle minus first refresh / slope | 173.8 / 2.69 / 0.02 | 172.6 / 2.02 / 0.01 |
| `history-100k` settled / peak RSS | 285.8 / 316.9 | 263.8 / 312.3 |

`history-100k` still misses its 250 MB target. Its load took the same time (40.6 against 40.5 s for the three runs), and the live-update latency harness (2 runs each, 20 terminal actions) showed no slower refresh: the git bursts ended within 15 ms of the runs without the cap, with the same app CPU and idle CPU (2.0 to 2.2%).
