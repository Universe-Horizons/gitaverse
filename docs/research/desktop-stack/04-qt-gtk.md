# Qt (C++ / PySide / QML) and GTK

Purpose: decide whether a native-toolkit stack (Qt 6 with C++ or Python, or GTK4) is the right foundation for Git-Averse, a free, open-source, cross-platform (Windows, Linux, macOS; x64 + arm64) GitKraken alternative. Researched 2026-10-20.

## Summary

- **Qt 6 / C++ is the strongest candidate in this group.** It is the only option here with first-class support on all three OSes. It has a 5-year LTS line (6.8 LTS from Oct 2024, supported until 2029-10-08; 6.12 LTS released Sept 2026) and a native-compiled performance ceiling that suits a 100k+ commit graph (custom `QAbstractItemView`/`QPainter` delegate or a Qt Quick scene-graph item over a lazy model). Qt 6.10 (Oct 2025) improved screen-reader integration and high-contrast following for Widgets and Qt Quick Controls. libgit2 is a C library and drops straight in; spawning `git` via `QProcess` is trivial. The weak points are a **missing cross-platform terminal widget** (QTermWidget is effectively Unix-only; ConPTY needs ptyqt or a custom port), **no built-in auto-updater**, slow C++ iteration, and a smaller C++/Qt contributor pool than web stacks.
- **Qt for Python (PySide6)** gives the same widgets and accessibility with much faster iteration and a large Python contributor pool. pygit2 is a mature libgit2 binding, and GitFourchette (2025–2026) shows a polished PyQt/PySide + libgit2 Git client is feasible. The costs are GIL-bound performance in hot paths (graph layout, diffing large files), larger and slower-starting bundles (pyside6-deploy wraps Nuitka; module pruning matters), and harder signing/notarisation of Python bundles. GitFourchette itself ships only Linux as supported; its Mac/Windows builds are "experimental, unsupported" and its macOS build is not notarised.
- **GTK4** (C, Rust via gtk-rs, or Vala) is excellent on Linux/GNOME and has the most permissive licensing story (LGPL only, no commercial split). Off Linux it is still second-class. GTK 4.18 (early 2025) added the **AccessKit backend, giving Windows/macOS accessibility for the first time**, and 4.20 (Aug 2025) brought more macOS/Windows fixes. Shipping apps still hit macOS focus, menubar and drag-and-drop bugs (Inkscape postponed its GTK4 move in 2024; Freeciv users report menubar/focus issues on macOS 26 in 2026). VTE, the standard terminal widget, is effectively Linux-only. Adwaita looks foreign on Windows/macOS. The only GTK Git GUI, **gitg, is still on GTK3** and in May 2026 got a GSoC project to port it to GTK4.
- **Licensing:** Qt open source is LGPLv3/GPLv3. An OSS GPL/LGPL/MIT app can use it freely with dynamic linking. Some add-ons are GPL-only (e.g. Qt Charts, Data Visualization), and the newest LTS patch releases go to commercial customers first ("commercial only"), so OSS projects should track the latest minor release rather than LTS patches. GTK is LGPL-2.1+ with no such split.
- **Lesson from history:** Wireshark left GTK for Qt in 2013 (2.0 in Nov 2015) because GTK "doesn't cover our supported platforms as effectively as it should", especially macOS. The same gap is smaller in 2026, but it still exists.

## Evaluation against Git-Averse needs

Scores: 1 = poor, 5 = excellent, for building Git-Averse specifically.

### Candidate A: Qt 6 with C++ (Widgets and/or QML / Qt Quick)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 5 | Native C++ with model/view virtualisation: only visible rows are painted. A custom `QPainter` delegate (Widgets) or a `QQuickItem`/scene-graph item (QML) can draw lanes for 100k+ commits. Qt 6.11 added hardware-accelerated 2D rendering, and 6.12 lists "2D graphics and graphs performance" work. GitAhead/Gittyup (C++/Qt + libgit2) are known for speed on large repos. |
| git_library_ecosystem | 4 | libgit2 (C, 1.9.x line, still maintained with security releases; 1.9 is the last 1.x before 2.0/SHA-256) links directly. Git CLI via `QProcess` is simple (QGit uses the CLI exclusively). gitoxide needs a Rust FFI layer (cxx), which is possible but adds a second language. |
| ui_components_editor_terminal | 3 | Editor: `QPlainTextEdit` + KDE's KSyntaxHighlighting (Kate's 300+ definitions, works on Windows/macOS; used by cross-platform editors like QTextPad), or QScintilla, or KTextEditor (heavier KDE dependency). A merge editor and side-by-side diff must be custom-built (Gittyup/GitAhead did it). Terminal: QTermWidget has no Windows support; ptyqt (WinPty/ConPTY) or anytermqt exist but are small projects. This is the main component gap. |
| cross_platform_packaging_update | 4 | `windeployqt`, `macdeployqt`, linuxdeploy-plugin-qt/AppImage, Flatpak with the KDE runtime, CPack/WiX/NSIS, Qt Installer Framework. arm64 builds are supported on all three OSes. No built-in auto-update: use Sparkle (macOS), WinSparkle or Velopack (Windows), and Flatpak/distro channels on Linux. |
| memory_and_binary_size | 4 | Typical Qt Widgets apps use tens of MB of RAM, compared with hundreds for Electron. The Qt runtime adds roughly 30–60 MB per platform package before compression (estimate). QML/Qt Quick adds the QML engine and some memory. No browser engine is needed unless QtWebEngine is pulled in, which should be avoided. |
| native_feel_accessibility | 4 | Native-style widgets on each OS (Windows 11/Fluent style, macOS style, Fusion/Breeze on Linux). Qt 6.10 improved screen-reader integration for Widgets and Qt Quick Controls and follows OS high-contrast settings automatically. Custom-drawn graph/diff views need manual `QAccessibleInterface` work. |
| dev_velocity | 2 | C++ compile/iterate cycles, manual memory/lifetime handling, CMake. QML speeds up UI work (Qt 6.12 adds QML hot reload). Still clearly slower than TS/web or Python for feature work. |
| contributor_pool | 3 | Large KDE/embedded Qt community, but few casual OSS contributors know C++/Qt compared with JS/TS or Python. Gittyup's small maintainer base shows this. |
| maturity_longevity | 5 | 30-year-old toolkit, commercial backing, 5-year LTS since 6.8, regular releases (6.10 Oct 2025, 6.11 Mar 2026, 6.12 LTS Sept 2026). Used by KDE, Wireshark, Qt Creator, OBS Studio and Telegram Desktop. |
| licensing | 4 | LGPLv3/GPLv3 open source. Fine for an OSS app with dynamic linking: ship Qt source or a written offer, include the licence, and allow relinking. Some modules are GPL-only. The latest LTS patch releases are "commercial only", so OSS users should stay on current minors. Commercial licence is optional, not required. |

### Candidate B: Qt 6 via Python (PySide6, with pygit2)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | Rendering and model/view run in C++ inside Qt, but Python callbacks such as `data()`/`paint()` are hot paths. Graph lane layout for 100k+ commits needs to be precomputed in a native extension (pygit2/C, Rust via PyO3) or carefully cached. The GIL limits background parallelism. |
| git_library_ecosystem | 4 | pygit2 is a mature libgit2 binding. `subprocess` handles the git CLI. GitFourchette is built this way. Python bindings for gitoxide are immature. |
| ui_components_editor_terminal | 3 | Same Qt widgets. KSyntaxHighlighting has no official Python binding, but Pygments or QScintilla (PyQt) can fill the gap. Terminal has the same gap as C++, plus ConPTY plumbing in Python (pywinpty exists). |
| cross_platform_packaging_update | 3 | pyside6-deploy (Nuitka wrapper), PyInstaller or Briefcase. Size grows quickly unless Qt plugins/modules are pruned (the docs warn that QtWebEngine can get bundled unintentionally). Signing and notarising Python bundles on macOS is more fiddly. GitFourchette ships un-notarised macOS builds. Auto-update needs the same third-party tools as C++. |
| memory_and_binary_size | 3 | Python runtime + PySide6 + Qt is typically 60–150 MB on disk and somewhat higher RAM than C++ (estimate). Startup is slower than C++ but still far below Electron's memory. |
| native_feel_accessibility | 4 | Identical to Qt C++, since the widgets are the same. |
| dev_velocity | 4 | Fast iteration, no compile step for app code, pytest. Typing via the shipped PySide6 stubs. |
| contributor_pool | 4 | Python is one of the most widely known languages. Many Git-tool hackers know Python. |
| maturity_longevity | 4 | PySide6 is the official Qt-company binding and tracks Qt releases. Python packaging for desktop apps is still less polished than native toolchains. |
| licensing | 4 | PySide6 is LGPLv3 like Qt (PyQt6 is GPL/commercial). The same Qt module caveats apply. |

### Candidate C: GTK4 (C, Rust via gtk-rs, or Vala) + libadwaita

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | `GtkListView`/`GtkColumnView` recycle widgets for huge lists. GPU renderers (NGL/Vulkan) are the default, and the old GL renderer was removed in 4.18. A custom `GtkWidget` with `GtkSnapshot` can draw the graph. Native C/Rust code. Layout was reworked for performance in 4.18. |
| git_library_ecosystem | 3 | libgit2 via C, libgit2-glib (GObject bindings used by gitg), or git2-rs/gitoxide from Rust. gtk-rs + gitoxide is an attractive pure-Rust pairing. libgit2-glib is a thin, gitg-centric project. |
| ui_components_editor_terminal | 3 | GtkSourceView 5 is a strong editor with syntax highlighting, and the GNOME Text Editor and Builder use it. VTE (the GTK4 terminal widget) is effectively Linux-only, with no supported Windows/ConPTY backend. No merge-editor component exists. |
| cross_platform_packaging_update | 2 | Linux: excellent (Flatpak/Flathub is the native channel). Windows: MSYS2/gvsbuild builds, bundling many DLLs (GLib, Pango, Cairo, HarfBuzz) and the icon theme. macOS: bundling with gtk-mac-bundler or custom scripts, and reported `@rpath` dylib and Launch Services issues. No updater framework. Few apps ship GTK4 signed installers on all three OSes. |
| memory_and_binary_size | 4 | Small on Linux, where the system libraries are shared. On Windows/macOS the bundled GTK stack is roughly 30–80 MB (estimate). RAM is low. |
| native_feel_accessibility | 2 | Native on GNOME. Adwaita looks foreign on Windows/macOS. Accessibility on Windows/macOS only arrived in GTK 4.18 (AccessKit backend, early 2025) and is young. Known macOS integration bugs: menubar, focus, drag and drop (GNOME Discourse 2025, Freeciv 2026). Minimums are Windows 10+ and macOS 10.15+. |
| dev_velocity | 3 | Rust + gtk-rs + Blueprint/Relm4 is pleasant. C/Vala are slower or niche. Cross-platform CI is harder than for Qt. |
| contributor_pool | 2 | Strong GNOME community, but GTK skills are rare outside Linux desktop developers, and Vala is niche. Rust widens the pool somewhat. |
| maturity_longevity | 3 | GTK itself is long-lived and actively developed (4.18, 4.20 in 2025), but its cross-platform story is a secondary priority for upstream. X11/Broadway backends are deprecated for GTK 5. |
| licensing | 5 | LGPL-2.1-or-later throughout (GTK, GLib, GtkSourceView, VTE, libadwaita), with no commercial/open split or GPL-only modules. |

## Reference apps

| App | Stack | Status (2026) | What it teaches |
|---|---|---|---|
| **GitAhead** | C++ / Qt 5 / libgit2 | "No longer under active development"; maintenance fixes only. Points users to a rebranded fork. | A small commercial team proved Qt + libgit2 can give a fast, full-featured, cross-platform Git GUI, with a custom diff/merge view, graph and integrations. Its end came from business reasons, not tech: one funded team, then abandonment. Bus-factor risk for C++ projects. |
| **Gittyup** | C++ / Qt / libgit2 (GitAhead fork), MIT | Active but low cadence: 1.2–1.4 releases, then 2.0.0. Flatpak on Flathub, Windows/macOS binaries, winget. | A community fork can keep a Qt Git client alive, but progress is slow with few C++ maintainers. Release notes are thin, and packaging fixes (OpenSSL vs Qt compatibility, Windows DLL deployment, macOS build fixes) take up a lot of the work. |
| **QGit** | C++ / Qt 5 / git CLI | Long-lived, minimal maintenance. | Using the git CLI alone (parsing `git log`) is viable and simple, but the UI stayed basic. |
| **GitQlient** | C++ / Qt 6 / LGPL-2.1 | Maintained; AppImage, RPM, DEB, Windows installer, DMG. | Qt 6 port is doable. Its macOS build is "not tested" for lack of resources, which shows that cross-platform QA, not the toolkit, is the bottleneck. |
| **GitFourchette** | Python / Qt (PyQt/PySide) / libgit2 (pygit2), GPL-3.0 | Active in 2025–2026; Flatpak + AppImage. | A polished, "snappy" Python + Qt Git UI is achievable by one developer. It is Linux-first: Mac/Windows builds are "experimental, unsupported" and not notarised. Rebase is still missing, which shows how slow feature growth is for a solo project. |
| **gitg** | Vala / GTK3 / libgit2-glib | Still GTK3. A GTK4 branch does not compile yet; a GSoC 2026 port began in May 2026. | The only notable GTK Git GUI is Linux-only in practice and years behind on toolkit migration. A GTK3 to GTK4 port is a major effort. |
| **Wireshark** (non-Git) | Moved from GTK to Qt | Qt-only since 2.0 (Nov 2015). | GTK did not cover macOS/Windows well enough. The move took about two years, and the result was a smoother UI. |
| **Inkscape** (non-Git) | GTK3 to GTK4 migration | Deferred GTK4 for a release in 2024. | GTK4 porting hit "more problems than anticipated", including missing macOS features (custom cursors). |

## Risks and mitigations

| Risk | Applies to | Mitigation |
|---|---|---|
| No cross-platform embedded terminal widget | Qt, PySide, GTK | Build a terminal view on a portable core: libvterm or the Alacritty `vte`/`alacritty_terminal` crate for parsing, ptyqt or portable-pty for PTY/ConPTY, rendered by a custom Qt widget. Or ship it as a P2 feature that launches an external terminal first. |
| Diff/merge editor must be largely custom | Qt, GTK | Base it on `QPlainTextEdit`/`QTextLayout` + KSyntaxHighlighting (Qt) or GtkSourceView (GTK). Borrow Gittyup's diff view design (MIT). Treat the 3-way merge editor as its own milestone. |
| C++ contributor pool and velocity | Qt C++ | Hybrid: C++ core (graph, model, libgit2) + QML UI. Or a Rust core exposed via cxx-qt (KDAB). Strong CI, clang-format, good docs, "good first issue" labels. |
| Python performance on 100k+ commit graph | PySide | Do the graph layout and log walk in a native module (Rust/PyO3 or C++). Keep `paint()` light and cache lane geometry. Benchmark early against the Linux kernel repo. |
| Qt LGPL compliance and module choice | Qt, PySide | Dynamic linking only, a source offer for Qt, licence notices in the About box. Avoid GPL-only modules unless Git-Averse is itself GPL. Track latest Qt minor releases, since LTS patches are commercial-first. |
| Auto-update not provided by toolkit | All | Sparkle 2 (macOS), Velopack or WinSparkle (Windows), Flathub/AppImageUpdate/distro repos (Linux). Sign update feeds. |
| Code signing / notarisation complexity | All (worst for PySide and GTK) | Use CI pipelines (GitHub Actions + `macdeployqt`/`codesign`/`notarytool`, Azure Trusted Signing or SignPath for Windows OSS). GitFourchette's un-notarised builds show the cost of skipping this. |
| GTK second-class on macOS/Windows (focus, menubar, DnD, look) | GTK | No good mitigation beyond contributing upstream. A reason not to pick GTK for a cross-platform-first product. |
| libgit2 feature gaps (LFS, SSH config, hooks, signing) | All | Follow GitKraken's 2023+ move: use the git CLI for writes and network operations, libgit2 for fast reads such as the graph, status and blobs. This is toolkit-independent. |
| OS keychain and OAuth | All | QtKeychain (Qt, cross-platform), libsecret on Linux. OAuth via system-browser loopback/device flow using `QOAuth2AuthorizationCodeFlow` (Qt NetworkAuth). GTK side: libsecret + manual OAuth, with weaker Windows/macOS keychain coverage. |

## Verdict for Git-Averse

**Qt 6 is the only viable choice in this group, and it is a credible overall contender.** C++ (with a QML or Widgets UI, optionally a Rust core via cxx-qt) gives the best performance and memory profile of any stack for a 100k+ commit graph and a proven path (GitAhead/Gittyup) to a full Git GUI on all three OSes. The trade-offs are slower development, a smaller contributor pool, and custom work for the terminal and merge editor. PySide6 trades some performance for much faster development and more contributors. It is a good choice only if hot paths (graph layout, log walking) move to native code. GTK4 is not recommended: its Windows/macOS support, accessibility and terminal story are too immature for a cross-platform-first GitKraken replacement, as gitg's stalled port and Wireshark's earlier exit show.

## Sources

- Qt 6.10 released (2025-10-07): https://www.qt.io/blog/qt-6.10-released
- Qt latest releases (6.8 LTS, 6.11, 6.12 LTS): https://www.qt.io/development/qt-framework/latest-releases
- Qt releases / LTS policy: https://doc.qt.io/qt-6/qt-releases.html
- Linuxiac, Qt 6.10 accessibility: https://linuxiac.com/qt-6-10-released-with-flexbox-layout-new-searchfield/
- Qt LGPL obligations FAQ (as indexed; page returned 404 at fetch time): https://www.qt.io/faq/3.7.-what-are-my-obligations-when-using-qt-under-the-lgpl
- Qt forum on LGPL static vs dynamic linking: https://forum.qt.io/topic/98648/qt-licensing
- pyside6-deploy documentation: https://doc.qt.io/qtforpython-6/deployment/deployment-pyside6-deploy.html
- GTK blog, "What's new in GTK, winter 2025 edition": https://blog.gtk.org/2025/02/01/whats-new-in-gtk-winter-2025-edition/
- Phoronix, GTK 4.20 released: https://phoronix.com/news/GTK-4.20-Released
- GTK (Wikipedia, platform overview): https://en.wikipedia.org/wiki/GTK
- Gitg GTK4 port GSoC 2026 blog (2026-05-25): https://blogs.gnome.org/shivam
- Inkscape GTK4 migration blog: https://inkscape.org/*membership/blog/december-through-february-gtk4-migration-tavmjong
- Freeciv GTK4 on macOS 26 forum: https://forum.freeciv.org/f/viewtopic.php?p=111294
- GNOME Discourse macOS tag: https://discourse.gnome.org/tag/macos
- GitAhead repository: https://github.com/gitahead/gitahead
- Gittyup releases: https://github.com/Murmele/Gittyup/releases
- GitQlient repository: https://github.com/francescmm/GitQlient
- QGit repository: https://github.com/tibirna/qgit
- GitFourchette repository and limitations: https://github.com/jorio/gitfourchette , https://gitfourchette.org/limitations.html
- LinuxLinks reviews of GitQlient / GitFourchette (Jan 2025): https://www.linuxlinks.com/tag/git-gui/
- Wireshark, "We're switching to Qt" (2013-10): https://blog.wireshark.org/2013/10/switching-to-qt
- LWN on Wireshark 2.0 (Qt): https://lwn.net/Articles/667165/
- ptyqt (Qt PTY with ConPTY/WinPty): https://github.com/kafeg/ptyqt
- anytermqt: https://pypi.org/project/anytermqt/
- Octave wiki on QTermWidget lacking Windows support: https://wiki.octave.org/Special:MobileDiff/11942
- vte-gtk4 package metadata: https://mynixos.com/nixpkgs/package/vte-gtk4
- libgit2 version docs / 1.9 line: https://libgit2.org/docs/reference/main/version/LIBGIT2_VERSION_MAJOR.html
- gitoxide 2026 packaging/CVE notes: https://packagehub.suse.com/packages/gitoxide/0_56_0-bp160_1_1/

Note: RAM and package-size figures marked "estimate" are typical values from general experience with these toolkits, not measured in this research. Benchmark them in a prototype.
