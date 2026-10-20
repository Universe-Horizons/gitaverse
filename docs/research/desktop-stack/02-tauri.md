# Tauri 2 (Rust + web frontend)

Can a Rust core with a TypeScript UI in the system webview carry a fast, accessible, cross-platform Git GUI for Git-Averse? Researched 2026-10-20.

## Summary

- **What it is.** Tauri 2 runs a Rust process (the "core") and draws the UI in the OS webview: **WebView2** (Chromium/Edge) on Windows, **WKWebView** (Safari's WebKit) on macOS and **WebKitGTK** on Linux. The project is active and well funded: 2.0 shipped in October 2024, and 2.9 (Oct 2025), 2.10 (Feb 2026), 2.11 (Apr 2026) and 2.12 (Sep 2026) followed, with 2.12.4 out on 2026-10-14. The repo has about 112k stars and is licensed **MIT/Apache-2.0**. A **Tauri 3 alpha** line exists (3.0.0-alpha.5, Oct 2026) next to an experimental **`tauri-runtime-cef`** crate that renders through a bundled Chromium (CEF) instead of the system webview.
- **Main strength.** The backend is native Rust, so Git work runs at native speed. Spawning the `git` CLI is easy, and **git2-rs** (libgit2) and **gitoxide (`gix`)** are first-class options for read-heavy hot paths like the graph walk, ref listing and diffs. Installers are small, a few MB plus the app. The frontend can use the same parts as Electron apps: CodeMirror 6 or Monaco for diffs and merges, xterm.js for the terminal, and canvas or WebGL for the graph.
- **Main weakness: three browser engines, and the Linux one is weak.** WebKitGTK is the main source of trouble:
  - With NVIDIA drivers it can show a blank window, flicker or crash on Wayland.
  - Canvas and WebGL can drop silently to a slow path. WebKitGTK hides the real renderer ("Apple GPU" on every Linux machine), so the app cannot detect this.
  - The WebKit process can use a lot of CPU.
  - Each distro ships a different WebKitGTK version. Tauri 2 needs `webkit2gtk-4.1`, which in practice means Ubuntu 24.04 or newer if you want modern CSS.

  GitButler, the flagship Tauri Git client, keeps a whole `LINUX.md` of these workarounds.
- **IPC cost.** Commands go through a JSON-RPC-like layer over a custom protocol; events are JSON-evaluated JavaScript. Raw binary responses and **Channels** exist for bulk data. A maintainer-cited informal benchmark (Dec 2024) put **10 MB of binary IPC at about 5 ms on macOS and about 200 ms on Windows**. The fix is in the design: page and lay out the graph in Rust, and send only the visible window of rows in a compact binary form.
- **Warning sign.** In 2026 GitButler started building **"GitButler Lite"**, a second, "next generation" client on **Electron + React** that reuses its Rust SDK through native bindings (scaffolded Feb 2026, about 4,300 commits by Oct 2026). Its Tauri/Svelte desktop app is still maintained. In 2025 its developers listed the reasons: WebKit hurts the developer experience, "having to support many browsers", harder Linux packaging because Tauri does not bundle a browser, and text-input bugs (Ctrl+Z, stray characters).
- **Bottom line.** Tauri 2 is a strong choice if Git-Averse plans for the Linux webview risks from day one: a non-WebGL fallback for the graph and terminal, Flatpak/AppImage with a known-good WebKitGTK, and a Rust core kept free of Tauri-specific code. That last point keeps a switch to Electron or CEF cheap if Linux does not improve.

## Evaluation against Git-Averse needs

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | **Backend: excellent.** Rust can stream `git log -z`, or walk the graph with `gix` and its commit-graph support, and do lane layout off the UI thread. GitButler compiles `gix`, `gix-diff` and `gix-merge` at `opt-level = 3` for its hot paths. **Front end: depends on the engine.** Canvas and WebGL are fast in WebView2 and WKWebView. On WebKitGTK, canvas and WebGL can silently drop to a slow path, and GitButler had to document a high-CPU WebKit process (#11602, Dec 2025–Jan 2026). **IPC:** about 200 ms for 10 MB on Windows (informal, 2024). Send small visible pages of rows, not the whole graph. |
| git_library_ecosystem | 5 | Spawning the `git` CLI is trivial from Rust (`std::process` or `tokio::process`), which matches GitKraken's lesson that the CLI is the right engine. `git2` 0.21 (libgit2) is mature. `gix` is MIT/Apache: status, diff, revwalk, commit-graph and blob/tree merge are "usable", blame is early, and push and rebase are not done. GitButler uses `gix` 0.89 plus a fork of `git2`, and gitoxide's author works at GitButler, where GitButler's needs drive gitoxide's priorities. |
| ui_components_editor_terminal | 4 | The whole web ecosystem is available: CodeMirror 6 or Monaco for diff and 3-way merge, xterm.js plus a Rust PTY (`portable-pty`) for the terminal, and any virtual-list library. Minus points: you must test on three engines. Tauri's own docs say WebGL-heavy views (terminals, editors) can be slow on Linux and advise a non-WebGL fallback. One WebKit bug reports xterm.js artifacts in a Tauri app. GitButler developers report Ctrl+Z and arrow-key text-box bugs under WebKit. |
| cross_platform_packaging_update | 3 | The bundler makes MSI and NSIS (Windows), .app and DMG (macOS, with signing and notarization), and AppImage, deb, rpm, Flatpak, Snap and AUR (Linux). `tauri-action` runs this in GitHub CI. `tauri-plugin-updater` **requires signed updates**, but it only updates **AppImage, .app, MSI and NSIS**, not deb or rpm (fine, since the requirements already leave Linux updates to package managers). In practice GitButler has struggled on Linux: deb is official only on Ubuntu 22.04/24.04, rpm and AppImage are "experimental", glibc and WebKitGTK version mismatches block Ubuntu 22 and RHEL 8, the community Flatpak stalled at v0.13.8, and rpm auto-update fails without sudo (#8411). |
| memory_and_binary_size | 4 | Installers are very small (a few MB, against roughly 85–320 MB for Electron in 2026 comparisons). Idle RAM is lower, but less so than often claimed. In one controlled same-app test (Better Stack, Jul 2026), Tauri used 109 MB against Electron's 128 MB. The webview still runs separate processes, and WebView2 is a full Chromium. |
| native_feel_accessibility | 3 | Native menus, tray, dialogs and window chrome come through plugins. Accessibility comes from the engine: WebView2 exposes UIA, WKWebView exposes NSAccessibility, and WebKitGTK exposes ATK/AT-SPI. So an ARIA `treegrid` mirror of the canvas graph works everywhere, but behaviour differs between engines and needs testing with NVDA, VoiceOver and Orca. Fonts, scrolling and form controls look slightly different on each OS. |
| dev_velocity | 3 | The TS/Vite front end hot-reloads. Rust builds are slower, and the type boundary needs codegen (`specta`/`tauri-specta`, or GitButler's `but-sdk`). Three engines mean three-way QA, plus Linux GPU and driver triage. End-to-end testing is weaker than Playwright-on-Electron: it relies on WebDriver via `tauri-driver`, which historically had no macOS support. |
| contributor_pool | 4 | TypeScript is the largest contributor pool. Rust is popular and many open-source developers want to learn it. Contributors need both to touch backend code, but UI-only contributors need just TS. Tauri's own community is large (about 112k GitHub stars). |
| maturity_longevity | 4 | Two years of stable v2, a regular release cadence (2.9 → 2.12 within a year), a v3 alpha, and backing from the Tauri Programme within the Commons Conservancy and from CrabNebula. Risk: the flagship Git client is now hedging with Electron. Linux depends on WebKitGTK's pace, which Tauri does not control. CEF is still alpha. |
| licensing | 5 | Tauri, wry and tao are MIT/Apache-2.0. `gix` is MIT/Apache-2.0. `git2-rs` is MIT/Apache, and libgit2 is GPLv2 with a linking exception, which works for any OSI licence. WebView2 is redistributable. Nothing conflicts with an open-source licence. |

## Reference apps

- **GitButler** (Tauri 2.11 + SvelteKit + Rust; FSL-1.1-MIT, source-available). The best evidence there is for building a Git GUI on Tauri.
  - **Git layer:** `gix` for most hot paths, a fork of `git2` for the rest, and `git2-hooks`. Byron, gitoxide's author, works at GitButler, and its checkout is moving to a gitoxide "reset" implementation.
  - **Plugins used:** updater, deep-link (for OAuth callbacks), single-instance, window-state, store, shell, fs, dialog and clipboard, plus a custom macOS traffic-light positioner.
  - **Lessons:** Linux is the hard part. `LINUX.md` lists high WebKit CPU (fix: `WEBKIT_DISABLE_COMPOSITING_MODE=1`), NVIDIA blank screens and Wayland "Error 71" crashes (fix: `__NV_DISABLE_EXPLICIT_SYNC=1`), and blurry text under NVIDIA FXAA. Issue #8411 (2025–2026) records failures from distro-dependent `webkit2gtk-4.1` and glibc versions. In July 2025 Byron called this "a huge issue" with "no tauri-based solution in sight". The keyring login did not persist on Linux until a contributed fix.
  - **Hedge:** In July 2025 an "Experiment: GitButler Electron" PR (#9482) listed WebKit dev pain, multi-browser support, Linux packaging and text-input bugs. Its work was then merged in smaller pieces. In February 2026 GitButler began **GitButler Lite** (`apps/lite`, Electron + React 19, built with electron-builder, tested with Playwright). It calls the same Rust SDK through native bindings and is described as "the next generation". So the Rust core proved reusable, while the webview layer is what they are hedging.
- **Smaller Tauri Git clients** (2025–2026): **Gitmun** (React + TS; AUR, winget, Microsoft Store), **gitwave** (Tauri 2 + Vue 3, git CLI backend, hunk and line staging), **Git Commander** (React + Rust, needs system git), and **GitLite/gitty-desktop** (MIT). They show the stack works for hobby-scale clients. None publishes benchmarks for 100k+ commits.
- **Outside Git:** the GeoLibre map app documented main-thread raster jank in WebKitGTK during map panning, the same class of problem a canvas-heavy graph would hit on Linux.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| WebKitGTK canvas or WebGL slow path, high CPU, NVIDIA/Wayland crashes | Laggy graph and terminal on Linux, our key differentiator platform | Use a **Canvas2D graph renderer by default**, with WebGL opt-in, and draw only the visible rows. Use xterm.js's DOM renderer on Linux. Add a "Rendering" setting and a startup check that measures frame time. Document the env-var workarounds and set them automatically only when a known-bad GPU or driver is detected. |
| Distro WebKitGTK and glibc variance | Breakage on older or LTS distros | Make **Flatpak (GNOME runtime with a current WebKitGTK)** the primary Linux channel, and AppImage second. Build deb and rpm for Ubuntu 24.04+ and Fedora current. State a CSS baseline equal to the oldest supported WebKitGTK. |
| Three engines, plus differences in text input, fonts and scroll | QA load, subtle bugs (GitButler saw Ctrl+Z and arrow-key issues) | Use CodeMirror 6 (good cross-engine support) for every text input that matters. Run CI e2e with WebDriver on Linux and Windows, plus Playwright against a WebKit browser build. Keep a browser-agnostic CSS subset. |
| IPC throughput, especially on Windows | Slow loading of graph pages or big diffs | Do layout in Rust and return **binary row pages** (`tauri::ipc::Response` / ArrayBuffer) for the visible window only. Use **Channels** for streams (log, fetch progress). Never send whole diffs: send hunks lazily. Benchmark on Windows early. |
| Strategic: the flagship Git app is hedging toward Electron; CEF runtime only alpha | A future rewrite of the shell | Keep the core in a **framework-free Rust crate** (as GitButler's `but-sdk` is) with a thin Tauri adapter. This keeps the CEF runtime or Electron plus napi-rs open as a later switch without rewriting Git logic. Watch `tauri-runtime-cef` and Tauri 3. |
| Updater does not cover deb or rpm; signing costs | Update gaps, SmartScreen and Gatekeeper warnings | Leave Linux updates to package managers, as already planned. Sign Windows builds with Azure Trusted Signing or the SignPath OSS programme, and macOS builds with an Apple Developer ID plus notarization in `tauri-action`. Keep the updater key in CI secrets, because losing it blocks updates. |
| Keychain and OAuth | Tokens lost on Linux, OAuth redirect issues | Use `keyring-core` (keyring-rs 4.x split it out) with explicit Secret Service, Keychain and Credential Manager stores, and test headless and Flatpak cases. For OAuth use the device flow (GitHub/GitLab) or a loopback redirect. Use `tauri-plugin-deep-link` only where the provider allows custom schemes. |
| Rust compile times and contributor ramp | Slower onboarding | Split into a cargo workspace with small crates, use `sccache` in CI, generate TS bindings, and write a "UI-only contributor" guide that needs no Rust edits. |

## Verdict for Git-Averse

Tauri 2 suits Git-Averse's principles of small, fast, open and permissively licensed, and its Rust side is arguably the best Git backend of any GUI stack: the git CLI plus `gix` and `git2`. The weak point is the webview layer, and above all WebKitGTK on Linux, which is where Git-Averse most wants to beat GitKraken. GitButler's 2025–2026 history (its Linux workarounds file, the distro failures, and the Electron "Lite" client built on the same Rust SDK) is direct evidence of that cost. **Recommendation:** Tauri 2 is a strong option, but only with a **shell-agnostic Rust core**, a **Canvas2D-first graph**, **Flatpak as the main Linux channel**, and early Linux and Windows performance gates (100k-commit scroll at 60 fps, idle RSS under 250 MB). If Linux rendering misses those gates, the same core can move to CEF or Electron without a rewrite.

## Sources

- https://v2.tauri.app/develop/debug/linux-graphics/ (updated 2026-06-15)
- https://v2.tauri.app/develop/calling-frontend/
- https://v2.tauri.app/concept/inter-process-communication/
- https://v2.tauri.app/reference/webview-versions/
- https://v2.tauri.app/plugin/updater/
- https://v2.tauri.app/distribute/
- https://v2.tauri.app/distribute/sign/windows/
- https://v2.tauri.app/release/tauri/
- https://github.com/tauri-apps/tauri/releases (tauri-v2.12.4, tauri-v3.0.0-alpha.5, tauri-runtime-cef-v3.0.0-alpha.6, Oct 2026)
- https://github.com/tauri-apps/cef-rs
- https://github.com/tauri-apps/tauri/issues/9394
- https://github.com/tauri-apps/tauri/discussions/5690
- https://github.com/orgs/tauri-apps/discussions/11915 (IPC benchmark, Dec 2024 / Sep 2025)
- https://v2.tauri.app/release/tauri/v2.0.0-rc.3/
- https://github.com/gitbutlerapp/gitbutler/blob/master/LINUX.md
- https://github.com/gitbutlerapp/gitbutler/issues/11602
- https://github.com/gitbutlerapp/gitbutler/issues/8411
- https://github.com/gitbutlerapp/gitbutler/pull/9482
- https://github.com/gitbutlerapp/gitbutler/pull/12405
- https://github.com/gitbutlerapp/gitbutler/tree/master/apps (apps/lite/README.md, apps/lite/package.json, apps/desktop/package.json, crates/gitbutler-tauri/Cargo.toml, Cargo.toml)
- https://blog.gitbutler.com/tag/but
- https://github.com/GitoxideLabs/gitoxide/blob/main/README.md
- https://packagehub.suse.com/packages/gitoxide/0_56_0-bp160_1_1/
- https://github.com/byron/gitoxide/issues/1319
- https://docs.rs/crate/keyring/4.2.0
- https://github.com/HuakunShen/tauri-plugin-keyring
- https://www.lib.rs/crates/tauri-plugin-oauth
- https://bugs.webkit.org/show_bug.cgi?id=264268
- https://instagit.com/opengeos/GeoLibre/how-to-debug-webkitgtk-performance-linux/
- https://betterstack.com/community/guides/scaling-nodejs/tauri-vs-electron-vs-deno-vs-electrobun/ (Jul 2026)
- https://tech-insider.org/tauri-vs-electron-2026/
- https://github.com/ginuim/gitwave
- https://wingetgui.com/apps/cst8t-gitmun
- https://aur.archlinux.org/packages/gitty-desktop
- https://awesome.ecosyste.ms/projects/github.com%2Frmalik777%2Fgit-commander
