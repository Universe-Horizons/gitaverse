# Flutter (Dart) and Go (Wails, Fyne)

How Flutter desktop, Wails (Go + system webview) and Fyne/Gio (pure-Go GUI toolkits) fit the Git-Averse requirements. Researched 2026-10-20.

## Summary

- **Flutter desktop (Dart)** is the most capable of the three for a custom-drawn, GPU-rendered UI. Flutter 3.47 (stable 2026-08-12) made **Impeller the default renderer on Windows, Linux and macOS** (Metal / Vulkan), and Google handed desktop stewardship to **Canonical** at Google I/O 2026 (May 2026). Weak points for a Git GUI: **multi-window is still not public on stable** (3.44.8 kept the windowing API internal and behind a `main`-channel flag; the community `desktop_multi_window` plugin runs one engine per window), **Linux screen-reader support is known to be poor** (Ubuntu's own docs say the Flutter engine "has compatibility issues with AT-SPI"), the code-editor and diff/merge widgets are small community packages, and Git bindings are thin (git2dart, a libgit2 FFI fork). We found **no shipped Flutter desktop Git GUI**.
- **Wails (Go + system webview)** gives a Tauri-like architecture with a Go backend instead of Rust. It can reuse the whole web ecosystem: **Monaco or CodeMirror 6** for diffs and merges, **xterm.js** for the terminal (the same stack GitKraken uses), and DOM/ARIA for accessibility. The Go side has a good Git story: **spawn the git CLI** (the engine strategy recommended in our GitKraken research, and the one lazygit uses), with **go-git** for read-only helpers. The catch is maturity: **v2 (v2.17.0, Oct 2026) is the stable line but has no multi-window or built-in updater**. **v3 adds multi-window, an updater, DMG/AppImage/NSIS/MSIX packaging and GTK4/WebKitGTK 6, but it is still in beta** (beta.2 on 2026-08-02, beta.33 by 2026-10-19). Wails is also run by a small core team. Linux rendering goes through WebKitGTK, whose canvas/WebGL and scrolling performance is uneven.
- **Fyne / Gio (pure Go, custom OpenGL/GPU drawing)** give small single binaries and BSD/MIT-style licences. They are **not suitable for a GitKraken-class app**: there is no code editor widget (only `TextGrid`, which you have to build an editor on top of), the terminal is a basic add-on, accessibility only arrived in Fyne 2.8 behind a build tag (`-tags accessibility`, off by default), and Gio is a one-maintainer project that just came out of a dormant period (v0.10.0, May 2026). Neither has a meaningful contributor pool for desktop apps.
- **Ranking for Git-Averse within this group:** Wails v3 > Flutter >> Fyne/Gio. Wails is a fair fallback if the team prefers Go to Rust. It is essentially "Tauri with Go", with a smaller and less mature shell. Flutter only makes sense if the team wants a fully custom-drawn UI and accepts building the editor, merge tool and Linux accessibility itself.

## Evaluation against Git-Averse needs

### Candidate A: Flutter desktop (Dart)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | GPU-rendered (Impeller default on desktop since 3.47, Metal/Vulkan, AOT-compiled shaders). `ListView.builder` and slivers are virtualised by design, and `CustomPainter` suits a lane-drawn commit graph. Dart compiles AOT to native code. Isolates let you parse `git log -z` streams off the UI thread. The weak spot is copying data between isolates, which needs care at 100k+ commits. No public large-repo Git GUI benchmark exists. |
| git_library_ecosystem | 3 | `dart:io` `Process.start` streams the git CLI well, which is the recommended engine anyway. Native libraries: **git2dart** (a fork of libgit2dart, libgit2 1.9.1 via `git2dart_binaries`, last release June 2025, small), and GitJournal's pure-Dart `dart-git`, which is experimental and partial. GitJournal abandoned libgit2 because cross-compiling and binding it was "a pain". There is no gitoxide binding, though you could add one through `flutter_rust_bridge`. |
| ui_components_editor_terminal | 3 | Editor: **re_editor** (Reqable; custom layout, folding, highlighting, "optimised for large texts", but last push around April 2024), **code_forge** (a rope-based editor, active), and `rope_editor` (0.0.x). None has a Monaco-class diff view or 3-way merge view, so those would have to be built. Terminal: **xterm.dart 4.0.0** with `flutter_pty` or `kyroon_pty` (Win 10 1809+, macOS, Linux). Theming and keyboard shortcuts (`Shortcuts`/`Actions`) are first-class. |
| cross_platform_packaging_update | 3 | `flutter build windows/macos/linux` plus `flutter_distributor` (exe/msix/dmg/deb/rpm/AppImage) and the `msix` package. Snap is first-class because Canonical uses it. Auto-update: **auto_updater** wraps Sparkle and WinSparkle but has **no Linux** support; `desktop_updater` covers all three. Signing and notarisation are manual per OS. ARM64: macOS universal binaries; Windows ARM64 and Linux arm64 are supported but younger. |
| memory_and_binary_size | 4 | No bundled browser engine. Release apps are roughly 20–40 MB plus assets. RAM is typically lower than Electron for the same UI, but we found **no reliable 2025–26 release-build measurement**; one community table shows debug builds at 200–800 MB, which is not meaningful. Multi-window via `desktop_multi_window` costs one engine and isolate per window. |
| native_feel_accessibility | 2 | Custom-drawn UI, so it does not look native (Material/Cupertino are moving out of core into packages). Windows: UIA via `AXPlatformNodeWin`, so NVDA and Narrator work. macOS: NSAccessibility bridge works. **Linux: an ATK bridge, and Ubuntu docs warn of AT-SPI compatibility issues**, a problem for a Linux-first OSS audience. Multi-window is not on stable. Native menus are limited (`PlatformMenuBar` on macOS only). |
| dev_velocity | 4 | Stateful hot reload is excellent for UI iteration. One language for UI and logic. Widget Previews became stable in 3.47. Desktop-specific plugins (window_manager, tray, menus) come from community authors such as leanflutter, and quality varies. |
| contributor_pool | 3 | Dart is used by about 6% of developers (SO 2025, secondary sources), and almost all of them are mobile developers. Few people have desktop Flutter experience. Git-tool developers (mostly C, Rust, Go, TS) rarely know Dart. |
| maturity_longevity | 3 | Desktop has been stable since 2022. Ubuntu ships App Center, Firmware Updater and Security Center on it. In May 2026 Google made Canonical the "lead maintainer and Strategic Steward" of Flutter desktop: the platform keeps a committed owner, but commentators read it as Google stepping back. Few complex desktop-first apps are public. |
| licensing | 5 | Flutter/Dart BSD-3-Clause, Skia/Impeller BSD. Compatible with any OSS licence. |

### Candidate B: Wails (Go backend + system webview UI)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | The Go backend is fast: goroutines stream `git log`/`status` easily, and there is no Node runtime. The UI runs in the OS webview (WebView2, WKWebView, WebKitGTK), so a canvas/WebGL graph performs well on Windows and macOS. **On Linux, WebKitGTK can fall back to slow canvas/WebGL paths silently, and its scrolling bugs are documented** (Tauri's Linux graphics guide, WebKit bugs 221738/220085). Bridge calls are JSON-serialised, so graph data must be paged and batched. |
| git_library_ecosystem | 4 | Go `os/exec` streaming of the **git CLI** is mature, and **lazygit** proves the approach at scale. **go-git** (pure Go, Apache-2.0; v5.19.x stable, v6 in alpha through alpha.5 in Aug 2026) suits read-only helpers, but it is slower than git on big repos (`Status()` about 5 s reported, no fsmonitor) and has had several 2026 CVEs. libgit2 via `git2go` is cgo and poorly maintained, so it is best avoided. |
| ui_components_editor_terminal | 5 | Full web ecosystem: **Monaco** (diff editor; the base of VS Code's 3-way merge), **CodeMirror 6** (`@codemirror/merge`), **xterm.js** for the terminal (with a Go PTY via `creack/pty` or ConPTY), and any virtualised list or canvas library. This is the same component set GitKraken and GitHub Desktop use. |
| cross_platform_packaging_update | 3 | v2: NSIS installer, macOS .app, Linux binary. **No built-in updater** and no multi-window. **v3 beta** adds an updater (Update Manifest protocol, GitHub provider), DMG, AppImage, deb/rpm (rpm-ostree support), NSIS, MSIX, and signing checks in `wails3 doctor`. All of that is still pre-release. No Flatpak tooling is listed. Cross-compiling is awkward because of cgo and webview headers, so CI needs a native runner per OS. |
| memory_and_binary_size | 4 | Single Go binary of about 10–20 MB plus frontend assets, and no bundled Chromium. RAM is the webview's own (WebView2 shares the Edge runtime). Similar to Tauri, slightly larger because of the Go runtime. |
| native_feel_accessibility | 3 | A DOM UI gets full ARIA, so a `treegrid` mirror of the canvas graph is easy. WebView2 and WKWebView pass accessibility through well. WebKitGTK passes it to AT-SPI but is less polished. Native menus, tray and dialogs are provided. The look depends on our CSS. |
| dev_velocity | 4 | Vite hot module reload for the frontend. Go is simple and builds fast. Typed TS bindings are generated from Go structs (AST-based in v3). Debugging spans two runtimes. |
| contributor_pool | 4 | Web front-end developers are the largest pool; Go is widely known among devops and CLI developers (lazygit, gh and many Git tools). Wails-specific knowledge is shallow but easy to pick up. |
| maturity_longevity | 3 | v2 has been stable since 2022 and is still patched (v2.17.0, Oct 2026). v3 has been in alpha and beta since 2023, with beta.0 to beta.33 between Aug and Oct 2026 and no 3.0 final yet. It depends on a small core team led by its creator. There are few large public apps, and no shipped Git GUI except the tiny **Ivy Git**. |
| licensing | 5 | Wails MIT, Go BSD-3, go-git Apache-2.0, Monaco/CodeMirror/xterm.js MIT. |

### Candidate C: Fyne (and Gio), pure-Go GPU toolkits

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 2 | Fyne draws through OpenGL with a retained widget tree. `widget.List`/`Table` are virtualised, but custom high-frequency drawing (a 100k-row lane graph with hover) means writing a custom renderer, and Fyne's redraw model is coarse. Gio (immediate mode) performs better but is a much lower-level toolkit. |
| git_library_ecosystem | 4 | Same as Wails: git CLI via `os/exec` plus go-git. |
| ui_components_editor_terminal | 2 | Fyne `widget.TextGrid` is "designed as the basis of a text editor, code preview or terminal emulator", but you must add scrolling, input, selection and highlighting yourself. `fyne-io/terminal` is a basic terminal add-on. The DEFyne IDE still lists syntax highlighting as TODO. Gio has no editor or terminal beyond basic text input. |
| cross_platform_packaging_update | 3 | `fyne package` / `fyne-cross` produce .app, .exe and tar.xz; Fyne 2.8 handles Wayland automatically. No updater, no MSIX/DMG/Flatpak automation; these must be scripted. |
| memory_and_binary_size | 4 | Single static binary of about 20–30 MB, and low RAM. |
| native_feel_accessibility | 1 | Non-native, custom look. **Fyne accessibility was added in 2.8 but is "off by default, use -tags accessibility to test"**. Gio has no screen-reader support documented. |
| dev_velocity | 3 | Pure Go is simple, but there is no hot reload and you build missing widgets yourself. |
| contributor_pool | 2 | A niche community. Go developers rarely do GUI work. |
| maturity_longevity | 3 | Fyne has been around since 2018, releases regularly (2.7 in Oct 2025, 2.8 in 2026) and is backed by Fyne Labs. Gio had a long period of dormancy and is now funded again (v0.10.0, May 2026). |
| licensing | 5 | Fyne BSD-3; Gio MIT / Unlicense. |

## Reference apps

- **Lazygit (Go, terminal UI).** The most successful Go Git client. It drives the **git CLI**, not go-git, so it gets hooks, signing, SSH config, credential helpers and `includeIf` behaviour for free. This is evidence for Go + CLI as an engine, though not for any Go GUI toolkit.
- **Ivy Git (Wails + Svelte).** The only Wails Git GUI we found: work in progress, about 9 stars, 18 open issues. Its README needs `GOGC=100 GOMEMLIMIT=1000MiB` in dev "so the garbage collector runs correctly", an early sign that Go's GC needs tuning when large Git payloads cross the bridge.
- **Tiny RDM and other Wails apps** (Redis GUI and similar utility apps on GitHub's `wails` topic) show that Wails can ship cross-platform utility apps, but none is at GitKraken's scale.
- **Ubuntu App Center, Firmware Updater, Security Center (Flutter).** Canonical's shipped Flutter desktop apps, proof of Linux packaging (Snap). Ubuntu's own accessibility docs still warn that Flutter has AT-SPI issues.
- **Reqable (Flutter).** A commercial HTTP debugging tool whose team built `re_editor`, a custom code editor for large texts, because `TextField` was not good enough. Expect to do the same for a diff or merge editor.
- **GitJournal (Flutter, mobile).** Used libgit2 through native bindings, then started a pure-Dart Git (`dart-git`, adapted from go-git) because libgit2 cross-compilation and bindings were "a pain" and gave no control of the FS layer. Lesson: on Flutter, call the git CLI on desktop rather than relying on native bindings.
- **No Flutter or Fyne desktop Git GUI** of note exists (searches found only GitHub API clients such as the Google codelab, GitTouch and FlutterHub, all mobile or API-only).

## Risks and mitigations

| Risk | Applies to | Mitigation |
|---|---|---|
| Multi-window not stable (separate windows for diff, merge or blame) | Flutter | Design single-window with tabs and docking first; use `desktop_multi_window` (one engine per window) or wait for the public windowing API (the 3.44/3.47 work is close to launch). |
| Linux screen-reader support (AT-SPI) | Flutter, Fyne | Test early with Orca; work with Canonical, who now own desktop; for Wails, keep a semantic DOM/ARIA tree. |
| No Monaco-class diff or 3-way merge editor | Flutter, Fyne | Flutter: build on re_editor or code_forge (a significant effort), or embed a webview with Monaco (`webview_windows`/`webview_flutter`, which defeats the purpose). Wails avoids the problem. |
| Wails v3 still beta, small core team | Wails | Pin a beta, contribute fixes upstream, keep a thin shell-abstraction layer; v2 is the fallback but lacks an updater and multi-window. |
| WebKitGTK rendering and scrolling performance on Linux | Wails | Canvas-2D graph with dirty-rect redraws, avoid heavy WebGL; test on Intel, AMD and NVIDIA plus Wayland; document `WEBKIT_DISABLE_DMABUF_RENDERER` fallbacks. |
| go-git slower than git and recent CVEs | Wails, Fyne | Use the git CLI as the engine; limit go-git to pack/ref reads, or drop it. |
| Bridge serialisation cost for 100k commits | Wails | Page the graph (1–5k rows), send compact binary/columnar payloads, and lay out lanes in Go. |
| Contributor recruitment (Dart, Fyne) | Flutter, Fyne | Hard to mitigate, since the Git and devtools community rarely knows Dart; this is a structural disadvantage. |
| Auto-update on Linux | All | Leave updates to Flatpak, Snap or distro repos; use the in-app updater only on Windows and macOS. |
| Keychain and OAuth plumbing | All | Flutter: `flutter_secure_storage` (libsecret, Credential Manager, Keychain; macOS needs the keychain entitlement), plus a loopback-server OAuth flow on desktop (`flutter_web_auth_2` desktop support is unclear). Go: `zalando/go-keyring` plus a loopback OAuth with PKCE via `golang.org/x/oauth2`. Better still, delegate HTTPS credentials to Git Credential Manager. |

## Verdict for Git-Averse

- **Wails (v3)** is a credible candidate. Its architecture (git CLI engine, web UI with Monaco and xterm.js, a small binary with no bundled browser) matches the Tauri option closely, and Go is easier to learn than Rust for many contributors. Before choosing it over Tauri, weigh the facts that v3 is still beta, the project has a small maintainer base, and it lacks Tauri's plugin ecosystem (updater, deep links, keychain, signing pipelines). If chosen, use v3, run the git CLI as the engine, and draw the graph on a 2D canvas with an ARIA mirror.
- **Flutter** gives the smoothest custom-drawn graph and a single-language codebase. For Git-Averse, though, it means building our own diff, merge and editor widgets, accepting weak Linux accessibility and pre-stable multi-window support, and recruiting from a mostly mobile Dart community. Consider it only if a fully custom, design-heavy UI is the top priority.
- **Fyne / Gio** are not recommended: there is no editor component, accessibility is off by default, and the contributor pool is small.

## Sources

- https://startdebugging.net/2026/08/how-to-enable-multi-window-support-in-a-flutter-desktop-app/ (multi-window status in Flutter 3.44.8, 2026-08-04)
- https://startdebugging.net/2026/08/flutter-3-47-impeller-default-renderer-on-desktop/ (Flutter 3.47, Impeller default on desktop, 2026-08-12)
- https://www.omgubuntu.co.uk/2026/05/flutter-desktop-canonical-maintained (Canonical becomes Flutter desktop steward, May 2026)
- https://en.ubunlog.com/Flutter-desktop-changes-hands%3A-Google-entrusts-its-evolution-to-Canonical/
- https://www.thurrott.com/?p=336913
- https://canonical.com/blog/multiple-window-flutter-desktop
- https://documentation.ubuntu.com/desktop/en/latest/explanation/accessibility-stack (Flutter AT-SPI compatibility issues)
- https://flutter.googlesource.com/mirrors/flutter/+/HEAD/docs/platforms/desktop/windows/Accessibility-on-Windows.md
- https://docs.flutter.dev/ui/accessibility/assistive-technologies
- https://api.flutter.dev/linux-embedder/fl__view__accessible_8h.html
- https://awesome.ecosyste.ms/projects/github.com%2Freqable%2Fre-editor
- https://pub.dev/packages/code_forge/versions/10.8.0/changelog
- https://pub.dev/packages/rope_editor
- https://pub.dev/packages/xterm/example
- https://pub.dev/packages/kyroon_pty
- https://pub.dev/documentation/git2dart/latest/
- https://pub-web-s2.flutter-io.cn/packages/git2dart_binaries/changelog
- https://github.com/GitJournal/dart-git
- https://pub.dev/packages/auto_updater
- https://pub.dev/packages/desktop_updater/versions/2.4.5
- https://docsearch.algolia.com/mcp/docs/repo/juliansteenbakker/flutter_secure_storage
- https://pub.dev/documentation/flutter_web_auth_2/6.0.0-alpha.6/
- https://codelabs.developers.google.com/codelabs/flutter-github-client
- https://git.tdem.in/Elanis/web-to-desktop-framework-comparison
- https://github.com/wailsapp/wails/releases (v2.17.0 and v3.0.0-beta.33, Oct 2026)
- https://docs-preview.wails.io/changelog/ (v3 beta dates, updater, DMG/AppImage/GTK4 entries)
- https://v3.wails.io/features/windows/multiple
- https://newreleases.io/project/github/wailsapp/wails/release/v3.0.0-beta.0
- https://github.com/reiniiriarios/ivy-git
- https://v2.tauri.app/develop/debug/linux-graphics/ (WebKitGTK canvas/WebGL slow paths)
- https://bugs.webkit.org/show_bug.cgi?id=221738
- https://bugs.webkit.org/show_bug.cgi?id=220085
- https://redirect.github.com/go-git/go-git/issues/993 (go-git Status() slowness)
- https://tracker.debian.org/pkg/golang-github-go-git-go-git-v6 (go-git v6 alpha and CVEs, 2026)
- https://www.jenkins.io/blog/2020/07/09/git-performance-improvement-phase1/ (JGit vs CLI, an analogous result)
- https://newreleases.io/project/github/fyne-io/fyne/release/v2.8.0 (Fyne 2.8 accessibility behind a build tag)
- https://newreleases.io/project/github/fyne-io/fyne/release/v2.7.0
- https://conf.fyne.io/archive/2025/close.pdf (Fyne roadmap)
- https://docs.fyne.io/widget/textgrid/
- https://addons.fyne.io/addons/io.fyne.terminal/
- https://github.com/strogo/defyne
- https://gioui.org/news/2026-05 (Gio v0.10.0)
- https://quashbugs.com/blog/flutter-vs-react-native-statistics (Dart about 5.9% in SO 2025, secondary)
