# Rust native GUI (GPUI, Slint, iced, egui, Dioxus)

Purpose: decide whether Git-Averse should use a pure-Rust, GPU-rendered GUI toolkit (GPUI, Slint, iced, egui, Dioxus Native/Blitz or Makepad) on Windows, Linux and macOS (x64 and arm64), and if so which one. Researched 2026-10-20.

## Summary

- **The Git side is the strongest part of this stack.** Rust has the best Git library choice of any language: `git2` 0.21.0 (libgit2 bindings, 2026-05-18) and `gix` 0.89.0 (gitoxide, pure Rust, 2026-10-08). Both are actively released. gitoxide's own crate status still lists **push and rebase as unimplemented**, and merge only partly done. That fits the plan in `07-technical-and-market.md`: use the **git CLI as the engine** and use `gix` for fast read paths (log/graph walk, status, blobs). This holds for every Rust GUI below, and also for Tauri.
- **GPUI (Zed's toolkit) is the only candidate with a proven, editor-grade text stack and a shipped Git UI.** Zed ships it on macOS, Linux and (stable since about October 2025) Windows. It has had a real **AccessKit integration since 2026-05-27** (PR #56065), followed by landmarks and menu work in July–September 2026. Longbridge's **GPUI Kit / gpui-component** (Apache-2.0, about 18k stars) adds 75+ widgets: a code editor it claims stays smooth at 200K lines with Tree-sitter and LSP, virtualised lists and tables, and a dock layout. **rgitui**, an MIT Git client built on GPUI with a lane graph, three-way conflict resolver and hunk/line staging, shows the stack works for this kind of app. The catch: GPUI is **pre-1.0 and driven by Zed's own needs**. The crates.io `gpui` sits at 0.2.2 (Oct 2025) while most users pin a Zed git tag. Its docs say "read the Zed source or ask on Discord". Breaking changes are common.
- **iced** is the most mature general-purpose Rust toolkit in production terms: COSMIC Epoch 1 shipped on it on 2025-12-11. iced 0.14 (Dec 2025) added IME, `table`/`grid`, headless testing and hot reload. But **upstream iced still has no accessibility** (issue #552 is open; the AccessKit work lives in System76's `pop-os/iced` fork). Its `text_editor` is basic next to an editor-grade component.
- **Slint** has the most polished release process (1.14 → 1.18 between Oct 2025 and Sep 2026), native-looking styles (Fluent, Cupertino, Material, Qt) and working screen-reader support (1.18 added text-input content and selection). Its licence is **GPLv3, or a royalty-free licence that requires an AboutSlint attribution, or commercial**. It is built for declarative forms and embedded HMIs, and has no code editor, terminal or large-graph widget.
- **egui** is the fastest to prototype in, has AccessKit (improved again in 0.37, Oct 2026) and very frequent releases. But it is immediate-mode, the default look is "tool-like" rather than native, and polished complex text editing or a GitKraken-level UI takes a lot of custom work. It suits internal tools more than a consumer Git client.
- **Dioxus Native/Blitz** (0.3 betas, Dioxus 0.8 alpha) and **Makepad** (2.0 rewrite on a dev branch, no published releases) are **not ready** for a product starting now.
- **Ecosystem gaps that apply to all of them** have to be filled with crates rather than a framework: terminal (`alacritty_terminal`, plus `iced_term`/`egui_term` or Zed's terminal crate), keychain (`keyring`), OAuth (`oauth2`, device flow), auto-update (`cargo-packager-updater` with signed updates, or Velopack) and installers (cargo-packager / cargo-dist). Each OS still needs its own CI work for signing and notarisation.
- **Contributor pool** is the biggest structural risk. Rust GUI developers are far fewer than web or TypeScript developers, and each toolkit has its own small community.

## Evaluation against Git-Averse needs

Scores are 1 (poor) to 5 (excellent) for building Git-Averse specifically. The Git library score is shared, because every candidate uses the same Rust crates.

### GPUI (Zed) + GPUI Kit / gpui-component

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 5 | Retained/immediate hybrid on the GPU (Metal, DX11, Vulkan via Blade). Zed is known for large-file editing. GPUI Kit claims 120 FPS, a 200K-line editor and virtualised tables of hundreds of thousands of rows. rgitui claims smooth 60 fps graphs on large repos (not benchmarked). |
| git_library_ecosystem | 5 | `git2` 0.21 and `gix` 0.89 are native. Zed's own Git panel, Git Graph (added Jan 2026, still behind a feature flag in early 2026) and history view are real code to learn from. |
| ui_components_editor_terminal | 4 | Zed's editor and `alacritty_terminal`-based terminal show what is possible. GPUI Kit gives an app a code editor (Tree-sitter, LSP), dock, tables, virtual lists and markdown. A three-way merge editor must be built (rgitui has one). |
| cross_platform_packaging_update | 3 | Zed ships macOS, Linux and Windows builds (Windows stable since about Oct 2025; needs a DX11 GPU). There is no framework-level packager or updater, so use cargo-packager or Velopack and per-OS signing in CI. |
| memory_and_binary_size | 4 | Native binary with no browser runtime. Zed itself is large because of its feature set, and a Git client would be much smaller. No independent RSS benchmark for a GPUI Git client was found. |
| native_feel_accessibility | 3 | Custom-drawn, not native widgets. AccessKit merged 2026-05-27 (#56065), landmarks and menus (#60397, Jul 2026), accessibility IDs (#61926, Aug 2026). "Windows: screen reader accessibility missing completely" (#41138) is still open, and there were macOS a11y crash fixes in Jul–Sep 2026. It is young but moving. |
| dev_velocity | 3 | Productive once learned, and GPUI Kit removes a lot of widget work. Docs are thin ("read the Zed source"), APIs break often, and compile times are high. |
| contributor_pool | 3 | Rust is popular, and Zed (and GPUI Kit at about 18k stars) draw developers who already know GPUI. Still small next to web stacks. |
| maturity_longevity | 3 | Backed by a funded company (Zed Industries) and used in Longbridge Pro. But it is pre-1.0, mostly consumed by git tag, and its roadmap follows Zed's needs, not third parties'. |
| licensing | 5 | `gpui` crate and GPUI Kit are Apache-2.0. `git2`/`gix` are MIT/Apache. Fine for a GPL or MIT app. (Zed the editor is GPL/AGPL, so do not copy its app code into a permissively licensed project.) |

### iced (+ COSMIC's libcosmic as an option)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | wgpu renderer with a tiny-skia software fallback. 0.14 added reactive rendering. A `canvas` widget suits a custom virtualised graph. There are fewer published large-data benchmarks than for GPUI. |
| git_library_ecosystem | 5 | Same `git2`/`gix`. slio-git (iced, Meld/IntelliJ-inspired) exists as a small reference. |
| ui_components_editor_terminal | 3 | `text_editor` (since 0.12; indent and line endings in 0.14), `markdown`, `rich_text`, `table`, `grid`, `pane_grid` with drag and drop. `iced_term` 0.8 gives a terminal on Win/Mac/Linux. There is no editor-grade diff or merge component, so that would be a big custom build. |
| cross_platform_packaging_update | 3 | COSMIC proves Linux and Flatpak. Windows and macOS work but are less used in production. No built-in packager or updater. |
| memory_and_binary_size | 4 | Native, small binaries. COSMIC apps run on modest hardware. |
| native_feel_accessibility | 2 | Upstream has **no accessibility** (issue #552 open, latest comments Dec 2025). AccessKit exists only in the `pop-os/iced` fork. IME arrived in 0.14 (Dec 2025). |
| dev_velocity | 3 | The Elm architecture is clean and testable (0.14 added headless tests and time-travel debugging). Breaking releases arrive about every 9–12 months, and the docs are modest. |
| contributor_pool | 3 | The largest pure-Rust GUI community after egui, helped by COSMIC. |
| maturity_longevity | 4 | COSMIC Epoch 1 (stable, 2025-12-11) and System76 investment make long-term survival likely, though still pre-1.0. |
| licensing | 5 | MIT. |

### Slint

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | Fast renderers (FemtoVG, Skia, software, experimental Vello in 1.18). 1.18 made large-text rendering and editing "much faster". Large custom visuals (a 100k-commit graph) mean drawing into images or custom rendering, which is less natural than in GPUI or iced. |
| git_library_ecosystem | 5 | Same Rust crates, and the business logic lives in Rust. |
| ui_components_editor_terminal | 2 | Good standard widgets in Fluent, Cupertino, Material and Qt styles, plus FlexboxLayout in 1.18. No code editor, syntax-highlighted diff, merge editor or terminal widget. All of those would be custom. |
| cross_platform_packaging_update | 3 | Win/Mac/Linux plus embedded. Steady release train (about every 2–4 months). No updater. |
| memory_and_binary_size | 5 | Designed for MCUs and embedded systems, so the runtime is very lean. 1.18 also produces smaller binaries. |
| native_feel_accessibility | 4 | Native-style themes, including a Qt backend, and AccessKit-based screen-reader support. 1.18 lets screen readers read text-input content and selection. |
| dev_velocity | 4 | Declarative `.slint` DSL with live preview, an LSP and a VS Code extension. Productive for forms. Less so for highly custom canvases. |
| contributor_pool | 2 | A company-led project with a modest outside community. The DSL is one more thing contributors must learn. |
| maturity_longevity | 4 | Post-1.0 since 2023, funded company (SixtyFPS), regular releases (1.14 Oct 2025 to 1.18.1 Sep 2026). |
| licensing | 3 | GPL-3.0-only **or** Royalty-free 2.0 (desktop/mobile/web; requires the AboutSlint widget or a badge) **or** commercial. Fine for a GPL project. An MIT/Apache Git-Averse would carry a non-OSI attribution term. |

### egui (eframe)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | Immediate mode redraws the visible UI each frame. It is fine with virtual scrolling (`ScrollArea::show_rows`), but big text layouts need careful caching. 0.34.2 fixed an O(n²) selection scan on large documents. |
| git_library_ecosystem | 5 | Same Rust crates. |
| ui_components_editor_terminal | 3 | `TextEdit` with CompletionPopup (0.37), `egui_extras` tables, syntax highlighting via syntect, `egui_dock`, `egui_term` (0.1, not tested on Windows). No editor-grade or merge component. |
| cross_platform_packaging_update | 3 | Runs everywhere, web included. No packager or updater. |
| memory_and_binary_size | 4 | Small and light, but continuous redraw while interacting costs CPU and battery. |
| native_feel_accessibility | 3 | AccessKit integrated for a long time and improved in 0.34–0.37 (menus, popups, splitters; tests fail on unnamed inputs). IME improved in 0.35. The look and feel is clearly non-native. |
| dev_velocity | 4 | Fastest to prototype. Grows harder for a large, polished, themeable app. |
| contributor_pool | 4 | The most popular Rust GUI crate, with many Rust developers already familiar with it. |
| maturity_longevity | 4 | About monthly releases (0.33 to 0.37 between Dec 2025 and Oct 2026), backed by Rerun. Still 0.x with frequent breaking changes. |
| licensing | 5 | MIT/Apache-2.0. |

### Dioxus Native (Blitz)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 2 | The Dioxus 0.7 post (Sep 2025) says performance "hasn't been a focus". Incremental rendering only arrived in the 0.8 alpha. |
| git_library_ecosystem | 5 | Same Rust crates. |
| ui_components_editor_terminal | 2 | HTML/CSS subset with no JS, so web editor components (CodeMirror, Monaco, xterm.js) cannot run. Text inputs are basic. |
| cross_platform_packaging_update | 3 | `dx` CLI bundles for every OS. Native renderer is unproven in production. |
| memory_and_binary_size | 4 | No webview, so small in principle. |
| native_feel_accessibility | 2 | Lists "accessibility integration" (AccessKit) without detail. Still pre-alpha or beta. |
| dev_velocity | 3 | React-like model, but working around a CSS-engine-in-progress slows real work. |
| contributor_pool | 3 | Dioxus is popular and familiar to React developers, but Blitz itself is niche. |
| maturity_longevity | 1 | blitz 0.3.0-alpha/beta (Apr–May 2026), Dioxus 0.8.0-alpha. READMEs say not yet recommended for building apps. |
| licensing | 5 | MIT/Apache-2.0. |

### Makepad

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | Shader-driven, very fast rendering demos. Has its own code-editor crate. |
| git_library_ecosystem | 5 | Same Rust crates. |
| ui_components_editor_terminal | 2 | `makepad_code_editor` exists. Few general widgets and no terminal. |
| cross_platform_packaging_update | 2 | Mac (Metal), Windows (DX11), Linux (OpenGL), web and mobile, but no published releases on GitHub. |
| memory_and_binary_size | 4 | Small native binaries. |
| native_feel_accessibility | 1 | No accessibility mentioned in the README. |
| dev_velocity | 2 | Custom DSL, and the 2.0 rewrite (runtime scripting) changes the architecture under existing users. |
| contributor_pool | 1 | About 7k stars and a small core team. |
| maturity_longevity | 2 | Rewrite in progress on a dev branch (migration guide updated 2026-03). |
| licensing | 5 | MIT. |

## Reference apps

- **Zed (GPUI).** A shipped, high-performance editor on macOS, Linux and Windows. Lessons: (1) owning the renderer means owning every platform. The Windows port took a long time ("everything is different on Windows", The Register, Aug 2025). They abandoned Blade on Windows for DX11 because of ARM64 problems, and now maintain three sets of shaders. (2) Accessibility was missing for years and only got AccessKit in May 2026, with a Windows screen-reader issue still open. (3) Zed's Git panel (staging per hunk, stash picker, worktrees, conflict buttons), file history (Dec 2025), Git Graph (Jan 2026, behind a feature flag) and branch history view (v1.3.0, May 2026) show GPUI can do a Git UI. Zed has taken years to get to a graph.
- **rgitui (GPUI, MIT, 2026).** The closest analogue to Git-Averse: lane graph with Bezier edges, side-by-side diff, three-way conflict resolver with syntax highlighting, line-level staging, interactive rebase, bisect, worktrees, GitHub device-flow auth. Uses **`git2` for local operations and the git CLI for network operations**, the same hybrid that `07-technical-and-market.md` recommends. macOS builds are still "experimental". AppImage and tar.gz on Linux, and an AUR package. Early development, about 270 stars.
- **Longbridge Pro (GPUI + GPUI Kit).** A commercial trading desktop app. Proves that GPUI works for data-heavy UIs outside Zed and pays for the component library.
- **COSMIC desktop (iced via libcosmic).** Epoch 1 shipped 2025-12-11 with Pop!_OS 24.04 LTS (x86_64 and ARM). It is a whole desktop (files, terminal, editor, settings) on iced. Lessons: System76 had to **fork iced** to add AccessKit and other needs, and LWN still called some apps "a bit bare-bones". Expect to contribute upstream or carry a fork.
- **Lapce (Floem).** Lapce left its earlier toolkit and built its own (Floem). 38.9k stars, but no releases are listed on its GitHub page, and the 2025 Rust GUI survey flagged Floem for weak IME and accessibility. This is a warning about building a toolkit and an app at the same time.
- **slio-git (iced).** A small iced Git GUI (Meld/IntelliJ style, about 110 stars). Shows iced can host a Git client, but it is not evidence of scale.
- **gitui (Rust TUI).** Not a GUI, but proves `git2`/`gix` give very fast startup and low memory on huge repos.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| GPUI is pre-1.0, pinned to Zed git tags, breaking changes | Upgrade churn, stuck on old versions | Depend through **GPUI Kit** (it pins a matching GPUI). Wrap GPUI behind a thin internal UI layer. Upgrade on a fixed schedule. Keep all Git and domain logic in toolkit-free crates. |
| Zed reprioritises GPUI (it serves Zed first) | Bus factor | Apache-2.0 allows a fork. GPUI Kit (Longbridge) and the `gpui-pre`/community crates show third-party maintenance already exists. The domain-crate split keeps a toolkit swap possible. |
| Accessibility gaps (GPUI young, iced none upstream) | Screen-reader users locked out, a stated P1 goal missed | Pick a toolkit with AccessKit (GPUI, egui, Slint). Give the commit graph a row-per-commit AccessKit tree. Test with NVDA, Narrator, VoiceOver and Orca in CI or a release checklist. Contribute fixes upstream. |
| No editor-grade diff or merge component outside GPUI | Months of custom work on iced, Slint or egui | Choose GPUI + GPUI Kit's editor, or budget for a custom editor built on `cosmic-text` with Tree-sitter. |
| Terminal embedding | Feature gap | `alacritty_terminal` + `portable-pty`. Widgets exist for iced and egui. For GPUI, port Zed's terminal-view approach. |
| Packaging, auto-update, signing are DIY | Release friction | cargo-packager (deb, rpm, AppImage, dmg, NSIS/MSI) + `cargo-packager-updater` (signed updates) or Velopack. Flatpak manifest for Linux. Leave Linux updates to package managers. Notarise on macOS and sign with Azure Trusted Signing or SignPath (free for OSS) on Windows. |
| GPU or driver problems (DX11 required, old Linux GPUs, VMs) | App will not start for some users | Pick a toolkit with a software fallback (iced tiny-skia, Slint software renderer). For GPUI, document requirements and test in VMs. |
| Small contributor pool, steep Rust learning curve, long compiles | Slower community growth | Good architecture docs, `good first issue` labels in non-UI crates (Git parsing, integrations), plugin or extension points in a scripting layer later. |
| gitoxide lacks push and rebase | Need for a fallback | Use the git CLI for writes and network operations (as planned) and `gix`/`git2` for reads. |

## Verdict for Git-Averse

A pure-Rust native stack is a **credible, high-performance option**, and its Git library story is the best available. Among the toolkits, **GPUI with GPUI Kit is the only one that gives editor-grade text, diff and merge building blocks, a GPU-fast virtualised graph, and (since May 2026) AccessKit**. rgitui and Zed show it can carry a GitKraken-class Git UI. **iced** is the safer bet on maturity (COSMIC), but has no upstream accessibility and a basic text editor. **Slint** is polished and accessible but has the wrong widget set and a licence wrinkle. **egui** suits tools rather than a consumer product. **Blitz** and **Makepad** are not ready. If Git-Averse chooses Rust native, choose **GPUI + GPUI Kit**, keep the toolkit behind an internal UI boundary, and accept a smaller contributor pool and pre-1.0 churn in exchange for low memory and top performance. Weigh that against Tauri, which uses the same Rust and Git core but a web UI and a far larger contributor pool.

## Sources

- https://github.com/longbridge/gpui-component (redirects to longbridge/gpui-kit)
- https://github.com/noahbclarkson/rgitui
- https://aur.archlinux.org/packages/rgitui-bin
- https://crates.io/api/v1/crates/gpui
- https://docs.rs/crate/gpui-pre/0.3.9
- https://github.com/zed-industries/zed/issues?q=accesskit (PRs #56065, #60397, #61926, #64143; issue #41138)
- https://zed.dev/docs/git
- https://zed.dev/releases/preview/1.3.0
- https://zed.dev/releases/preview/0.216.0
- https://git.secluded.site/zed/commit/7ba0bda2c1f6302f120073aa39499df44b30a500 (git graph, #44434)
- https://git.secluded.site/zed/commit/13eb0f68327177a859131e375cfadd056321dc69 (#50027)
- https://zed.dev/docs/windows.html
- https://www.theregister.com/2025/08/22/everything_is_different_on_windows/
- https://www.neowin.net/news/windows-1011-users-have-a-reason-to-rejoice-as-microsofts-rival-gains-platform-support/
- https://github.com/iced-rs/iced/releases
- https://github.com/iced-rs/iced/issues/552
- https://habr.com/ru/post/974728 (iced 0.14)
- https://github.com/slint-ui/slint/releases
- https://slint.dev/blog/slint-1.18-released
- https://unpkg.com/slint-ui@1.12.0/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md
- https://components.espressif.com/components/slint/slint/versions/1.16.1/license
- https://github.com/emilk/egui/releases
- https://newreleases.io/project/github/emilk/egui/release/0.35.0
- https://dioxuslabs.com/blog/release-070
- https://github.com/DioxusLabs/dioxus/releases
- https://lib.rs/crates/blitz-html
- https://cdn.jsdelivr.net/gh/dioxuslabs/blitz@main/README.md
- https://github.com/makepad/makepad
- https://skillselion.com/skills/zhanghandong/makepad-skills/makepad-2.0-migration
- https://github.com/lapce/lapce
- https://redlib.hackliberty.org/r/rust/comments/1jyy8u2/2025_survey_of_rust_gui_libraries
- https://lwn.net/Articles/1050268/
- https://www.theregister.com/2025/12/22/popos_2404_cosmic_epoch_1/
- https://blog.system76.com/post/pop-os-letter-from-our-founder
- https://crates.io/api/v1/crates/git2
- https://crates.io/api/v1/crates/gix
- https://newreleases.io/project/github/GitoxideLabs/gitoxide/release/v0.56.0
- https://awesome.ecosyste.ms/projects/github.com%2Fgitoxidelabs%2Fgitoxide
- https://docs.rs/crate/iced_term/latest
- https://docs.rs/crate/egui_term/latest
- https://docs.crabnebula.dev/packager/updater/
- https://docs.velopack.io/getting-started/rust
- https://gittrend.io/repo/sk-wang/slio-git
