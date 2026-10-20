# Electron (TypeScript)

Whether Electron with TypeScript and a web UI framework (React, Svelte, Solid or Vue) is the right shell for Git-Averse. Researched 2026-10-20.

## Summary

- **Proven for this exact product.** The three best-known Electron developer tools are GitKraken Desktop (Electron v41 in 12.1.0), GitHub Desktop (Electron, TypeScript and React, MIT) and VS Code. Electron is the only stack where a full-featured GitKraken-class Git GUI already exists and has shipped for a decade.
- **Platform currency.** Electron puts out a new major every 8 weeks and supports the latest 3 stable lines. On 2026-10-19 those were **44.9.1** (Chromium 152, Node 24.22), **43.8.1** (Chromium 150) and **42.11.16** (Chromium 148). Each line has roughly 6 months of support, so the team has to upgrade continuously. GitKraken's own history shows these bumps sometimes fix platform performance bugs, such as v36 for slowness on macOS Tahoe.
- **Git engine.** The best route is the real `git` CLI, spawned from Node or a `utilityProcess`. **dugite** (MIT, from GitHub Desktop) wraps it and bundles a portable Git plus Git LFS. Its v3.2.3 (Aug 2026) ships Git 2.53 via dugite-native, and `LOCAL_GIT_DIRECTORY` switches it to the system git. **NodeGit** (libgit2) is effectively stale: it still targets libgit2 0.28.3, its last stable release was in 2020 and prebuilds are missing for current Node. Only a Figma fork is active. **isomorphic-git** is pure JS and slow on large packfiles. GitKraken left libgit2 for the git CLI in 2023 and measured big speed-ups (see the 07 research note).
- **UI components are best in class.** Monaco (the VS Code editor, with a built-in diff editor), CodeMirror 6 (a modular `@codemirror/merge` package, roughly 10x smaller than Monaco), xterm.js 6 plus node-pty (the VS Code terminal stack, also used by GitKraken 12), and canvas, WebGL or WebGPU for the graph. Every piece Git-Averse needs exists, is MIT-licensed and is used in production by the reference apps.
- **Packaging and updates are mature.** electron-builder builds NSIS, MSI, DMG, ZIP, AppImage, deb, rpm, pacman, Snap and Flatpak for x64 and arm64. Its `electron-updater` auto-updates NSIS, DMG+ZIP, AppImage, DEB, RPM and Pacman. v27 requires an Ed25519-signed update manifest. Electron Forge is the officially maintained alternative, with Squirrel and update.electronjs.org (free for public GitHub repos).
- **The main weakness is footprint.** Installers run about 80–150 MB. Idle RAM is about 100–300 MB, and more once several renderers and Monaco are loaded. The comparison numbers come from blogs, not rigorous benchmarks. This is exactly the pain point users cite against GitKraken ("restart daily to clear accumulated memory").
- **Bottom line.** Electron is the lowest-risk, highest-velocity option and has the deepest contributor pool. Git-Averse can reach a sub-250 MB idle target on Electron, but only through strict architecture discipline: git CLI in worker processes, a virtualised canvas graph, CodeMirror rather than Monaco, a single renderer and measured memory budgets. Even then it starts at a structural disadvantage to Tauri or native stacks on the "lighter than GitKraken" pitch.

## Evaluation against Git-Averse needs

Candidate: **Electron + TypeScript + (React | Svelte | Solid | Vue)**, git CLI via dugite or a custom spawner, CodeMirror 6 or Monaco, xterm.js + node-pty, and electron-builder.

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | The heavy work (log, status, diff) happens in the `git` process, not in JS. Electron's docs say to keep the main process free of heavy work, and `utilityProcess` lets parsing and lane layout run off the UI thread (used for this purpose by AFFiNE and WordPress Studio). Chromium's canvas, WebGL and WebGPU can draw a 100k-commit virtualised graph smoothly. But GitKraken's own React performance series found "time tied up in React processes" as repos grew, its help page still tells users to lower "Max Commits in Graph", and GitLens v19 (2026) needed a full graph-engine rewrite to fix speed and memory. Achievable, but not free: JS parsing, GC and IPC serialisation costs are real. |
| git_library_ecosystem | 3 | Strong for the recommended CLI approach: dugite bundles Git 2.53 and LFS, is updated regularly (v3.2.0–3.2.3, Feb–Aug 2026) and is battle-tested by GitHub Desktop. Weak for in-process libraries: NodeGit is stale (libgit2 0.28.3, last stable release 2020, no current prebuilds), the @figma/nodegit fork is niche, and isomorphic-git is slow because it re-parses packfiles without an explicit cache. There are no official gitoxide bindings for Node. A custom napi-rs module wrapping `gix` is possible but adds a Rust toolchain. |
| ui_components_editor_terminal | 5 | Monaco (VS Code's editor, with a built-in side-by-side and inline diff editor), CodeMirror 6 with `@codemirror/merge` (Sourcegraph moved from Monaco to CM6 and cut 43% of its JS), xterm.js 6 (synchronized output, OSC52, ESM; used by VS Code and GitKraken 12) with node-pty, plus mature virtual-list libraries and the DOM for theming. No other stack has equally good editor and terminal components. |
| cross_platform_packaging_update | 5 | electron-builder targets every format Git-Averse wants (NSIS/MSI, DMG/ZIP universal or arm64, AppImage, deb, rpm, pacman, Snap, Flatpak), on x64 and arm64. electron-updater supports NSIS, DMG+ZIP, AppImage, DEB, RPM and Pacman, with signature validation on Windows and macOS and an Ed25519 manifest signature in v27. Forge plus update.electronjs.org is free for open-source GitHub projects. macOS notarisation and Windows Authenticode are documented. Wayland is the default since Electron 38.2. Downside: Electron's macOS and Windows auto-update docs leave Linux out, but electron-builder covers it. |
| memory_and_binary_size | 2 | Installers are about 80–150 MB (a hello-world bundle is about 85 MB vs about 3 MB for Tauri). Idle RAM is about 120–300 MB (Better Stack measured 128 MB for Electron vs 109 MB for Tauri; other blog measurements show a 3–4x gap). VS Code totals about 400 MB across its processes with no extensions. Monaco alone is about 2.4–2.9 MB of JS. Users already complain about this in GitKraken. |
| native_feel_accessibility | 3 | Chromium's accessibility tree maps to UIA/MSAA, NSAccessibility and AT-SPI, and VS Code shows Electron apps can work with NVDA, JAWS, VoiceOver and Orca when the team invests in it. GitLens v19 improved screen-reader access to its graph. The look and feel is not native: custom controls, menus that only partly use OS menus, and no native widgets. Accessibility depends on the team's ARIA discipline, especially for a canvas graph, which needs a DOM/ARIA mirror. |
| dev_velocity | 5 | TypeScript end to end, hot reload, Chrome DevTools in every process, a huge npm ecosystem (OAuth via a loopback or custom-protocol flow, `safeStorage` for OS-keychain-backed encryption, i18n, test runners like Playwright for Electron). A single UI codebase for three OSes with no WebView differences to test, unlike Tauri. |
| contributor_pool | 5 | TypeScript and React or Svelte form the biggest developer pool there is. GitHub Desktop (22k stars, ~10.6k forks) shows that open-source contributors will work on an Electron Git client. The barrier to entry is lower than Rust, C++ or Qt. |
| maturity_longevity | 5 | OpenJS Foundation project with a steady 8-week cadence through Electron 44 (Oct 2026). Used by VS Code, Slack, Teams, Discord, Figma, GitKraken and GitHub Desktop. There is no realistic risk of abandonment. The ongoing cost is the forced upgrade treadmill (about 6-month support windows). |
| licensing | 5 | Electron is MIT, as are Monaco, CodeMirror 6, xterm.js, node-pty, dugite, electron-builder and Forge. The bundled Git is GPLv2 but runs as a separate executable, which is compatible with any OSI licence for Git-Averse (ship the Git source or offer, as GitHub Desktop does via dugite-native). Chromium's third-party notices must be included. |

## Reference apps

- **GitKraken Desktop** (Electron, proprietary). Started on NodeGit/libgit2 so that no system git was needed. In August 2023 it announced a move to the Git executable because "there is an order of magnitude difference in development between Git and libgit2" and libgit2 focuses "on features required for Git hosts, not clients". The move fixed LFS performance, SSH config and signing, and 11.5 reported commits and checkouts more than 100% faster, large repos opening up to 480% faster and up to 20% less RAM. Its React performance series found React re-renders dominating as repos grew. It still advises users to cap graph commits and restart daily. Lessons: use the git CLI, keep the graph out of the React reconciliation path, budget memory explicitly, and keep up with Electron (v34 to v41 in about a year).
- **GitHub Desktop** (Electron + TypeScript + React, MIT, 22k stars). Built on **dugite**, a bundled portable Git maintained by GitHub (dugite-native). Linux is "not officially supported" upstream and comes from the community fork `shiftkey/desktop`. It has no full commit graph and only basic rebase. Lessons: dugite is a solid, reusable foundation, and a simple, approachable UX attracts contributors. Linux needs first-class ownership from day one.
- **VS Code** (Electron, MIT core). The source of Monaco and of the xterm.js integration patterns. It has a multi-process architecture (extension host, shared process, pty host in utility processes) and real screen-reader support (accessible view, accessibility help dialogs, tested with NVDA, JAWS, VoiceOver and Orca). Moved from keytar to its own SecretStorage. Lessons: Electron can be fast and accessible at scale, but only with a lot of architectural engineering, and a VS Code window still uses about 400 MB in all.
- **GitLens Commit Graph** (a webview inside VS Code). v19 (2026) brought "an all-new high-performance rendering engine" for the graph: faster load, render and scroll, much lower memory, and better keyboard and screen-reader access. Lesson: a web-tech graph can hit the target, but the first version is rarely good enough.
- **MongoDB Compass, Ray, Joplin** (Electron). Moved from the archived **keytar** to Electron **safeStorage** for credentials. Lesson: use `safeStorage` (now with an async API and a Flatpak Secret portal provider), and detect the plaintext `basic_text` fallback on Linux.

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| High RAM and large installers undercut the "lighter than GitKraken" pitch | One renderer per window and tabs inside it. CodeMirror 6 instead of Monaco. Lazy-load the terminal and merge editor. Bounded LRU caches. A CI memory benchmark on a 100k-commit repo (target < 250 MB idle). Publish the numbers. |
| Main-process or renderer jank on huge repos | All git spawning and parsing in `utilityProcess` or Worker threads. Stream `git log -z` in pages, with incremental lane layout off-thread. Transfer typed arrays instead of large JSON over IPC. Draw the graph on canvas or WebGL outside React. Use Sentry ANR or event-loop-block detection in development. |
| Weak in-process Git libraries in Node | Treat the git CLI as the engine (dugite or a thin custom spawner using porcelain v2 and `-z`). If a read-only hot path needs it later, add a small napi-rs `gix` addon rather than NodeGit. |
| Electron upgrade treadmill (8-week majors, about 6-month support) | Automate Electron bumps with Renovate, keep native modules to a minimum (node-pty and, optionally, one napi addon), and track the latest-minus-one stable line. |
| Security surface (Node in the renderer, remote content in OAuth flows) | `contextIsolation`, `sandbox: true`, no `nodeIntegration`, a strict CSP, typed preload IPC, OAuth in the system browser with PKCE and a loopback or custom-scheme redirect, Electron Fuses enabled, and an ASAR integrity check. |
| Linux credential storage falls back to plaintext | Check `safeStorage.getSelectedStorageBackend()`. Warn the user and fall back to git credential helpers when it returns `basic_text`. Prefer the async API with the Secret portal in Flatpak. |
| Canvas graph invisible to screen readers | Mirror the visible rows in an ARIA `treegrid` (as recommended in 07). Follow VS Code's accessibility guidelines and test with NVDA, VoiceOver and Orca. |
| Code-signing cost and complexity | SignPath Foundation or Azure Trusted Signing for open-source Windows signing, an Apple Developer ID for notarisation, and a GPG-signed apt or rpm repo plus Flathub for Linux. |

## Verdict for Git-Averse

Electron is the **safe, fast-to-ship choice**. It has the best editor, terminal and packaging ecosystem, the largest contributor pool and the most proven precedent (GitKraken and GitHub Desktop are both Electron with a git CLI engine). Its scores are excellent everywhere except **footprint** and, to a lesser degree, large-repo performance and native feel. Footprint is the very thing Git-Averse wants to beat GitKraken on.

Recommendation: keep Electron as the strong fallback or baseline candidate. Choose it only if the team commits to a strict performance architecture: git CLI in utility processes, a canvas graph outside the framework, CodeMirror 6, and CI memory budgets. If a lighter shell such as Tauri can offer comparable editor and terminal components (it can reuse the same web UI, CodeMirror and xterm.js), that shell likely fits Git-Averse's "fast and light" positioning better.

## Sources

- https://releases.electronjs.org/ (Electron 44.9.1 / 43.8.1 / 42.11.16, 2026-10-19)
- https://endoflife.date/electron
- https://electronjs.org/docs/latest/tutorial/electron-timelines
- https://www.electronjs.org/docs/latest/tutorial/updates
- https://electronjs.org/docs/tutorial/performance
- https://www.electronjs.org/docs/latest/api/safe-storage
- https://electronjs.org/blog/tech-talk-wayland
- https://releases.electronjs.org/pr/53293
- https://www.electron.build/docs/features/auto-update
- https://www.electron.build/docs/features/electron-forge
- https://blog.openreplay.com/packaging-distributing-electron-apps/
- https://github.com/desktop/desktop
- https://github.com/desktop/dugite/releases
- https://cdn.jsdelivr.net/npm/dugite@3.2.2/README.md
- https://gittrend.io/repo/desktop/dugite-native
- https://github.com/nodegit/nodegit
- https://snyk.io/advisor/npm-package/nodegit
- https://www.npmjs.com/package/@figma/nodegit
- https://mscord.duckdns.org/libgit2/www.libgit2.org/issues/117 (mirror of libgit2 issue on NodeGit status)
- https://isomorphic-git.org/docs/en/cache
- https://gitkraken.com/blog/gitkraken-client-migrating-from-libgit2-to-git-executable
- https://gitkraken.com/blog/performance-solutions-react-js-pt-1
- https://help.gitkraken.com/gitkraken-desktop/performance-issues/
- https://newreleases.io/project/github/gitkraken/vscode-gitlens/release/v19.0.0
- https://newreleases.io/project/npm/@xterm/xterm/release/6.0.0
- https://sourcegraph.com/blog/migrating-monaco-codemirror
- https://www.pistack.xyz/posts/2026-08-22-browser-code-editors-monaco-codemirror-ace-comparison/
- https://www.pkgpulse.com/guides/monaco-editor-vs-codemirror-6-vs-sandpack-in-browser-2026
- https://betterstack.com/community/guides/scaling-nodejs/tauri-vs-electron-vs-deno-vs-electrobun/
- https://tech-insider.org/tauri-vs-electron-2026/
- https://blog.openreplay.com/comparing-electron-tauri-desktop-applications/
- https://levelup.gitconnected.com/one-megabyte-lite-xl-instead-of-heavyweight-visual-studio-code-f35d12efb09e
- https://chromium.googlesource.com/chromium/src/+/56ed97b900f0943480077ee4fa1b94de137e97ff/docs/accessibility/overview.md
- https://vscode-docs-arc.readthedocs.io/en/latest/editor/accessibility/
- https://jira.mongodb.org/browse/COMPASS-6437
- https://freek.dev/2103-replacing-keytar-with-electrons-safestorage-in-ray
- https://github.com/laurent22/joplin/issues/8829
- https://www.sqlservercentral.com/?p=4447694 (WordPress Studio utilityProcess)
- https://docs.affine.pro/docs/development/architecture/electron-architecture
- https://docs.sentry.io/platforms/javascript/guides/electron/configuration/event-loop-block/
- https://github.com/IsmaelMartinez/teams-for-linux/issues/2508
