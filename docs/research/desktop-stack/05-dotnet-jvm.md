# .NET (Avalonia) and JVM (Compose Multiplatform / JavaFX)

How well C#/Avalonia (with a brief look at .NET MAUI) and the JVM toolkits (Kotlin Compose Multiplatform Desktop, Java JavaFX/Swing) fit Git-Averse. Researched 2026-10-20.

## Summary

- **Avalonia (C#) fits best in this group, and a real open-source Git GUI already proves it.** SourceGit (MIT, about 6.2k stars) is a GitKraken-style client built on Avalonia, AvaloniaEdit and the `git` CLI. It ships on Windows, macOS and Linux (.deb, .rpm, AppImage, Flatpak, Homebrew, Scoop) and releases about every week (v2026.22 on 2026-10-12). Avalonia core is MIT and draws its own controls with Skia. Avalonia 12 (2026-04-07) targets .NET 10, enables compiled bindings by default, and adds an **AT-SPI2 accessibility backend for Linux**. Its weak points: native Wayland is only in private preview, and the company has been moving some components (TreeDataGrid, Pro Components) behind paid licences.
- **Compose Multiplatform Desktop (Kotlin)** is productive and Apache-2.0, and JetBrains backs it. For Git-Averse it falls short in three places. The official docs say **Linux accessibility is "Not supported"**. It runs only on X11 or XWayland on Linux. And it has no mature code/diff editor component: `BasicTextField` lags at about 150 KB. A Compose app also carries a bundled JRE, so expect roughly 100 MB on disk and about 100 MB RAM at idle.
- **JavaFX/Swing (Java)** has the most mature Git library in the group (JGit 7.x, used by Eclipse EGit) and proven terminal and editor widgets (JediTerm, RSyntaxTextArea, RichTextFX). SmartGit shows a commercial Git GUI can succeed on the JVM, but it uses SWT, not JavaFX or Swing. JavaFX's RichTextArea is still an incubator module in JavaFX 25. JVM memory use and the "Java look" make it hard to sell to contributors.
- **.NET MAUI** has no first-party Linux support. Avalonia's MAUI backend is a preview tied to .NET 11 (GA expected November 2026), so MAUI is not a credible choice for a Linux-first Git client.
- **Git access.** All three stacks would follow GitKraken and SourceGit and run the **real `git` CLI** for writes, LFS, hooks, signing and SSH. LibGit2Sharp has been revived (0.32.0 on 2026-07-24, its first release since 2024-12) and suits fast reads. JGit is a full pure-Java implementation but differs from CLI git in edge cases (LFS, config, hooks). Neither stack has mature gitoxide bindings.

## Evaluation against Git-Averse needs

### Candidate A: C# + Avalonia UI (.NET 10, Avalonia 11.3/12.x)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | Retained-mode Skia renderer with virtualising panels. Avalonia 12 reports up to 18.7x higher FPS in a 350,000-visual scene. SourceGit's large-repo issues come from how it calls git, not from the UI. In #1998, staging was slow on a 40 GB repo with 200k files because of `-uall` status calls, fixed with `core.untrackedCache`. Regressions do happen: #2468, a laggy diff view in 2026.13. A 100k-commit graph needs a custom-drawn virtualised control, which `DrawingContext` supports. |
| git_library_ecosystem | 3 | Running the `git` CLI through `System.Diagnostics.Process` is simple, and SourceGit does it (git ≥ 2.25.1 required). LibGit2Sharp (MIT, libgit2) is active again (0.32.0, 2026-07). libgit2 still has weaker SSH, LFS and partial-clone support than CLI git. There is no production gitoxide binding for .NET. |
| ui_components_editor_terminal | 4 | AvaloniaEdit (an AvalonEdit port) with TextMateSharp syntax highlighting already drives SourceGit's diff, blame and merge views. Several terminal controls exist (Iciclecreek.Avalonia.Terminal on XTerm.NET + Porta.Pty, XtermSharp alpha, Terminal.Avalonia), but none is as battle-tested as xterm.js. The free DataGrid is fine, but TreeDataGrid became commercial in 11.2 (the MIT 11.1.1 fork lives on). |
| cross_platform_packaging_update | 4 | `dotnet publish` gives self-contained or NativeAOT builds for win/linux/osx on x64 and arm64. Velopack (MIT) adds installers, delta updates and GitHub Releases hosting on all three OSes. SourceGit ships deb, rpm, AppImage (with zsync updates as of 2026.22), Flatpak, Homebrew and Scoop. macOS notarisation and Windows signing are ordinary platform work. |
| memory_and_binary_size | 4 | A NativeAOT Avalonia template is about 18 MB on disk and about 20 MB RAM. A real app with AvaloniaEdit and TextMate grammars is larger (tens of MB), but well below Electron. Trimming and AOT need care with reflection-based bindings. Compiled bindings are the default in v12. |
| native_feel_accessibility | 3 | Controls are drawn, not native, but the Fluent and Simple themes can be fully restyled. UIA on Windows and NSAccessibility on macOS work, and **Avalonia 12 added AT-SPI2 for Linux (Orca)**. On Linux, X11 is the default. Native Wayland is opt-in, early, and in private preview for v12, so XWayland is the fallback. |
| dev_velocity | 4 | XAML plus MVVM (CommunityToolkit.Mvvm or ReactiveUI), hot reload and a XAML previewer, and strong C# tooling (Rider, VS Code, VS). Async, Span and Process APIs are well suited to git plumbing. The Avalonia 11→12 migration has breaking changes, and SourceGit is still on 11.3.22. |
| contributor_pool | 3 | C# is a large language community, but most of its desktop developers are WPF/Windows developers. Avalonia's own community is smaller than web or Rust communities, yet SourceGit's steady stream of PRs shows people do contribute. |
| maturity_longevity | 4 | Started 2013, 31.7k stars, MIT, backed by a funded company with JetBrains among its users (Rider uses Avalonia for parts of its UI). The risk is commercial: the vendor keeps pushing features into paid tiers. |
| licensing | 4 | Avalonia core is MIT, .NET is MIT, AvaloniaEdit and LibGit2Sharp are MIT. The paid parts (TreeDataGrid, Pro Components, devtools) can be avoided. Avalonia's EULA allows moving free *tooling* into paid tiers. |

### Candidate B: Kotlin + Compose Multiplatform Desktop (JVM)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 4 | Skia (Skiko) GPU rendering, with `LazyColumn` and `Canvas` well suited to a virtualised graph. JetBrains Toolbox and parts of the IDEs run on it. The JIT gives good throughput after warm-up. Startup and GC pauses are worse than AOT native. |
| git_library_ecosystem | 3 | JGit (EDL/BSD, 7.7.1 in 2026-07) is a full implementation that EGit and Gerrit use. The CLI via `ProcessBuilder` is easy. JGit differs from CLI git in hooks, LFS and some config, which is why GitKraken itself moved to the CLI. |
| ui_components_editor_terminal | 3 | Jewel gives an IntelliJ-style component set. Its API is unstable, and the repo is moving into intellij-community. There is no mature Compose code editor: `BasicTextField` lags at about 150 KB, and community options such as BigText and tree-sitter highlighters are experimental. A terminal means JediTerm (LGPL/Apache-2.0) through Swing interop, or RSyntaxTextArea through `SwingPanel`. Both work, but they mix toolkits. |
| cross_platform_packaging_update | 3 | The Compose Gradle plugin wraps jpackage (MSI, DMG, DEB, RPM) and supports notarisation, but **jpackage cannot cross-build**, so you need CI runners for each OS. There is no built-in auto-update. Conveyor (free for open source) or a custom updater fills the gap. |
| memory_and_binary_size | 2 | Users report about 100 MB MSI installs and about 100 MB RAM at startup. An empty app is about 65 MB as a DMG and 124 MB as a .app. The JRE accounts for 68 MB and Skiko up to 30 MB. R8 saves little. |
| native_feel_accessibility | 2 | The official docs say macOS is fully supported, Windows works only through Java Access Bridge (off by default), and **Linux is not supported**. On Linux it is X11/XWayland only. There is no native Wayland in standard Compose Desktop. |
| dev_velocity | 4 | Declarative Kotlin UI, stable Compose Hot Reload (1.10), and excellent IntelliJ tooling. Gradle builds are slow and complex. |
| contributor_pool | 4 | Android developers already know Jetpack Compose, which is a large pool. Kotlin has a solid open-source community. |
| maturity_longevity | 4 | JetBrains backs it strategically (Toolbox, Jewel, IDE plugins). The 1.10 to 1.12 alphas shipped through 2026. Fleet, a flagship Compose desktop app, was discontinued in December 2025, although its platform lives on in JetBrains Air. |
| licensing | 5 | Compose and Kotlin are Apache-2.0, JGit is EDL-1.0 (BSD-3), OpenJDK is GPLv2 with the Classpath Exception. |

### Candidate C: Java + JavaFX / Swing (JVM)

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | Swing (Java2D) and JavaFX (Prism, GPU) can both draw large virtualised tables and canvases, and SmartGit (SWT) and the JetBrains IDEs (Swing) handle big repos. Getting smooth GPU-accelerated rendering takes more manual tuning than with Skia-based toolkits. |
| git_library_ecosystem | 4 | Java is JGit's home language, and it has the most complete API here, alongside easy CLI spawning. SmartGit combines JGit-style internals with the CLI. |
| ui_components_editor_terminal | 3 | Swing has RSyntaxTextArea and JediTerm (the IntelliJ terminal), both mature. JavaFX has RichTextFX, and its RichTextArea is still incubating in JavaFX 25 and marked "will be removed in a future release" as an API. There is no turnkey diff/merge widget. |
| cross_platform_packaging_update | 3 | Same as B: jpackage needs a runner per OS, and auto-update needs Conveyor or a custom updater. |
| memory_and_binary_size | 2 | Same JRE cost as B: installers around 60–120 MB and RAM of 150 MB or more for a real app. |
| native_feel_accessibility | 3 | Swing has Java Access Bridge on Windows and good VoiceOver support on macOS. JavaFX supports Windows and macOS screen readers. Linux AT-SPI support is weak in both. The Look-and-Feels feel dated without FlatLaf or AtlantaFX. |
| dev_velocity | 3 | Imperative UI code is verbose, though FXML and Scene Builder help. Tooling is excellent. |
| contributor_pool | 3 | Java is huge, but few developers do desktop Java, and the toolkit puts off contributors. |
| maturity_longevity | 4 | Swing is in the JDK and will stay. JavaFX 25 is an LTS maintained by Oracle and Gluon. |
| licensing | 4 | OpenJFX and OpenJDK are GPLv2 with the Classpath Exception, which is fine for OSS. JediTerm is LGPL/Apache dual, and RSyntaxTextArea is BSD. |

### Candidate D (brief): .NET MAUI

| Criterion | Score (1–5) | Evidence |
|---|---|---|
| performance_large_repos | 3 | Native controls on Windows and Mac Catalyst. It has no Skia-first graph surface without SkiaSharp. |
| git_library_ecosystem | 3 | Same as A (git CLI, LibGit2Sharp). |
| ui_components_editor_terminal | 2 | No mature desktop code editor or terminal. It is mobile-first. |
| cross_platform_packaging_update | 1 | Microsoft supports only Android, iOS, Mac Catalyst and Windows. **Linux exists only as Avalonia's preview backend tied to .NET 11.** |
| memory_and_binary_size | 3 | Similar to .NET apps generally. |
| native_feel_accessibility | 3 | Native controls on Windows and macOS. No Linux. |
| dev_velocity | 2 | Reports describe bugs, slow fixes and a painful .NET 9 to .NET 10 move. |
| contributor_pool | 2 | Small desktop open-source community. |
| maturity_longevity | 2 | Limited adoption, and Linux depends on a third party. |
| licensing | 5 | MIT. |

## Reference apps

- **SourceGit** (C#/Avalonia, MIT, github.com/sourcegit-scm/sourcegit). This is the most relevant precedent: an open-source GitKraken-like client with a commit graph, interactive rebase, blame, worktrees, a statistics dialog, Git LFS, Git Flow and AI commit messages. Lessons from it:
  - It runs the **system `git` CLI** (≥ 2.25.1, and MSYS git is not supported on Windows) instead of libgit2, as GitKraken eventually did.
  - It maintains **its own AvaloniaEdit fork** as a submodule. This has caused packaging friction (an AUR comment), and the editor needs custom work (a `VisualLinesInvalidException` crash was fixed in 2026.20).
  - Its large-repo performance problems are mostly about **how git is invoked** (`-uall`, untracked cache, a single `git status` on the Welcome page in 2026.20), not about the UI toolkit.
  - It is **still on Avalonia 11.3.22** six months after v12 shipped, which suggests major-version migrations are not trivial.
  - Its macOS packages shipped unsigned for a long time. Signing was only added in 2026.22, so budget for signing work from day one.
- **SmartGit** (syntevo, Java, proprietary). This is a long-running commercial cross-platform Git GUI on the JVM. It moved from Swing to **SWT** in 2011 to look more native. It shows the JVM can carry a full-featured Git client for 15+ years, with the cost of bundling a JRE.
- **JetBrains IDEs** (Java/Kotlin, Swing + Compose/Jewel). They have the most polished Git UI on the JVM, using the git CLI plus their own log index. JediTerm (terminal) and the diff/merge viewers were built in-house on Swing. IntelliJ 2026.1 runs natively on Wayland. That work is in JetBrains Runtime and Swing, and standard Compose Desktop does not get it.
- **JetBrains Toolbox App and Fleet** (Compose Desktop). These prove Compose works in production. Fleet was discontinued in December 2025 for product reasons, not technical ones.
- **GitExtensions** (C#, WinForms). It is Windows-only in practice, which is a reminder that .NET desktop apps are only cross-platform if you choose Avalonia.

## Risks and mitigations

| Risk | Stack | Mitigation |
|---|---|---|
| Native Wayland is immature (private preview in v12) | Avalonia | Ship on XWayland by default and offer `UseWayland()` behind a flag. Track 12.x Wayland progress (GLib loop and NVIDIA EGL fixes landed in 12.1.0). |
| Vendor moves components to paid tiers (TreeDataGrid precedent) | Avalonia | Rely only on the MIT core and community MIT forks. Write custom virtualised controls for the graph and file tree, which are needed anyway. |
| The AvaloniaEdit fork has to be maintained | Avalonia | Reuse or co-maintain SourceGit's fork, or upstream fixes. Keep the diff/merge views as separate custom-rendered controls. |
| Terminal controls are immature | Avalonia | Pick Iciclecreek.Avalonia.Terminal or Terminal.Avalonia (ConPTY/forkpty) and keep the terminal P2. Ship a "open in system terminal" fallback. |
| Major-version migration cost (11→12) | Avalonia | Start directly on 12.x with compiled bindings and NativeAOT-safe code. |
| No Linux accessibility | Compose | No mitigation without upstream work. This conflicts with Git-Averse's accessibility goal (P1). |
| Weak text editor | Compose / JavaFX | Embed RSyntaxTextArea or JediTerm through Swing interop, or write a custom virtualised editor. Both cost a lot. |
| JRE size and RAM | JVM | Use jlink to strip modules, CDS/AppCDS for startup, and GraalVM native-image (Compose support is experimental). This still loses to .NET AOT. |
| jpackage cannot cross-build and has no updater | JVM | Use a CI matrix per OS plus Conveyor or a custom updater. |
| libgit2/JGit behave differently from CLI git | all | Use the **git CLI as the source of truth** for writes, network, LFS, hooks and signing. Keep the libraries for fast read-only queries, or skip them. |

## Verdict for Git-Averse

**Avalonia (C#/.NET 10) is a strong choice, and the strongest in this group.** It meets the core needs at low memory, with a permissive licence and a proven open-source precedent: SourceGit already ships a feature-rich Git GUI on it for all three OSes, with signed builds, AppImage and Flatpak. Its gaps are native Wayland, terminal maturity and vendor licensing drift, and each has a workaround. Compose Multiplatform is pleasant to write, but Linux has no screen-reader support, the editor component is weak, and the JRE adds weight. JavaFX/Swing is reasonable only if JGit's depth matters more than UX and contributor appeal. MAUI is out because it has no Linux support. Compare Avalonia against the Rust and web-tech candidates on how much a "drawn UI with C#" contributor base is worth versus Rust or TypeScript communities.

## Sources

- https://github.com/sourcegit-scm/sourcegit
- https://api.github.com/repos/sourcegit-scm/sourcegit/releases (v2026.20–v2026.22, Sept–Oct 2026)
- https://github.com/sourcegit-scm/sourcegit/issues/1998
- https://github.com/sourcegit-scm/sourcegit/issues?q=is%3Aissue+memory+OR+slow (#2468, #2267, #1815)
- https://aur.archlinux.org/packages/sourcegit?O=0
- https://packages.gentoo.org/packages/dev-vcs/sourcegit
- https://avaloniaui.net/blog/avalonia-12
- https://newreleases.io/project/github/AvaloniaUI/Avalonia/release/12.1.0
- https://en.wikipedia.org/wiki/Avalonia_(software_framework)
- https://github.com/AvaloniaUI/Avalonia
- https://docs.avaloniaui.net/docs/platform-specific-guides/linux
- https://docs.avaloniaui.net/docs/deployment/native-aot
- https://github.com/lixinyang123/AvaloniaAOT
- https://dev.to/chuongmep/avaloniaui-native-aot-deployment-on-windows-2jg1
- https://avaloniaui.net/legal/12
- https://github.com/AvaloniaUI/Avalonia/discussions/19804
- https://docs.avaloniaui.net/tools/faq
- https://avaloniaui.net/tree-data-grid
- https://docs.velopack.io/
- https://www.nuget.org/packages/LibGit2Sharp
- https://www.nuget.org/packages/XtermSharp.Maui/
- https://packages.nuget.org/packages/AvaloniaTerminal/
- https://www.theregister.com/2026/03/23/maui_linux_avalonia
- https://www.devclass.com/development/2026/03/24/avaloniaui-enhances-net-maui-with-linux-and-webassembly-support/5209515
- https://avaloniaui.net/blog/net-maui-is-coming-to-linux-and-the-browser-powered-by-avalonia
- https://kotlinlang.org/docs/multiplatform/compose-desktop-accessibility.html
- https://kotlinlang.org/docs/multiplatform/whats-new-compose-110.html
- https://kotlinlang.org/docs/multiplatform/compose-compatibility-and-versioning.html
- https://newreleases.io/project/github/JetBrains/compose-multiplatform/release/v1.12.0-alpha02
- https://dev.to/coltonidle/compose-for-desktop-app-size-comparison-3d8h
- https://slack-chats.kotlinlang.org/t/32720122/how-is-kmp-cmp-compared-to-electron-for-desktop-apps
- https://slack-chats.kotlinlang.org/t/519630/hello-i-was-trying-to-use-compose-for-desktop-to-turn-the-co?t=v2
- https://klibs.io/project/sunny-chung/bigtext
- https://slack-chats.kotlinlang.org/t/520566/does-skiko-and-by-extension-compose-desktop-support-wayland-
- https://blog.jetbrains.com/platform/2026/02/wayland-by-default-in-2026-1-eap/
- https://github.com/JetBrains/jewel/
- https://jitpack.io/p/JetBrains/jediterm
- https://blog.jetbrains.com/fleet/2025/12/the-future-of-fleet/
- https://hydraulic.software/blog/3-atlantafx-sampler.html
- https://www.eclipse.org/lists/jgit-dev/msg04328.html
- https://openjfx.io/highlights/25/
- https://inside.java/2025/09/23/javafx-25/
- https://javadoc.scijava.org/JavaFX25/jfx.incubator.richtext/module-summary.html
- https://www.syntevo.com/blog/?p=3600
- https://blog.syntevo.com/smartgit/2011/10/13/smartgit-3-preview.html
- https://www.smartgit.dev/whats-new/
