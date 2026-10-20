# Technical profile, user pain points & opportunities

What GitKraken Desktop is built on, where users say it falls short, how competing clients compare, and what that means for Git-Averse. Researched 2026-10-20.

## Summary

- **Stack.** GitKraken Desktop is an **Electron** app (Electron v34 in 11.1, v36 in 11.5.1, v38 in 11.6, **v41 in 12.1.0**). It started on **NodeGit/libgit2**, so it ran without a system Git. Since 2023 it has been moving to a **"Git Executable"** backend, which is the real `git` CLI. It now ships a **bundled Git** (2.49 in 11.0 → 2.53 in 11.10 → **2.54 in 12.3.1**). The 11.5.0 release notes credit the Git Executable with big speed-ups: commits and checkouts more than 100% faster, large repos opening up to 480% faster, stashes loading up to 100x faster, and up to 20% less RAM.
- **Platforms.** Windows 10+ (x64, ARM64 since 11.8), macOS 12+ (Intel and Apple Silicon), and Linux (.deb, .rpm, .tar.gz, Snap; ARM since 11.8). The official Linux targets are Ubuntu/Debian and RHEL/Fedora. glibc older than 2.28 was dropped and Ubuntu 18 support ended in 11.3. GitKraken does not publish a Flatpak; any Flatpak is community-made.
- **Release cadence.** About two releases a month. The 12.x line (12.0.0 on 2026-04-14 through 12.6.0) focuses on **AI coding agents**: Agent Sessions view, worktree cards, Claude Code / Codex / Copilot CLI / Cursor / OpenCode status, an AI Commit Composer, and AI conflict resolution. It also has a built-in multi-tab terminal based on xterm.js v6.
- **Account and paywall.** The free "Community" tier covers **only local repos and public remotes**. Private remote repos need Pro or higher. Sign-in moved to the browser (gitkraken.dev) in 12.3.0. Users report that a login is needed even to open local repos. Fully offline use with no account needs the paid **On-Premise Serverless (Stand-Alone)** edition, which uses a `.dat` licence file, has a 10-user minimum and suits air-gapped sites.
- **Main pain points.** Slower than the CLI on large repos and LFS repos, high RAM and CPU use (GitKraken's own docs say to "restart daily to clear accumulated memory"), the forced account, private repos behind a paywall, a free tier that excludes commercial use, a growing focus on AI and cloud upsells, and features being removed (custom themes disabled in 11.8, GitHub Actions panel removed in 11.10). There is no documented accessibility or screen-reader support.
- **The gap for Git-Averse.** No current client is at once **free with no strings (any repo, commercial use OK), open source, cross-platform including Linux, fast on large repos, and close to GitKraken in features** (graph, drag-and-drop, visual interactive rebase, 3-way merge tool, integrations). GitHub Desktop is free and open source but basic. Fork and Sublime Merge are fast but proprietary, and Fork has no Linux build. GitButler is source-available (FSL), not OSI open source. Gittyup is open source but small. Lazygit and gitui are terminal-only.

## Features

These are the technical and non-functional features a GitKraken replacement has to match or beat.

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Cross-platform desktop app | Native installers for Windows, macOS and Linux | Free | P0 | GK: Win 10+, macOS 12+, Ubuntu/Debian, RHEL/Fedora |
| Linux packaging (.deb/.rpm/.tar.gz/Snap) | First-class Linux distribution formats | Free | P0 | Git-Averse should add **Flatpak + AppImage + AUR**, which GK lacks |
| ARM64 builds | Native ARM builds for Apple Silicon, Windows ARM and Linux ARM | Free | P1 | GK added Win/Linux ARM in 11.8.0 (Jan 2026) |
| Bundled Git | Ships its own git binary so no system install is needed | Free | P1 | GK bundles Git 2.54; let the user choose system git instead |
| Git CLI backend ("Git Executable") | Runs Git operations through the real `git` binary, not libgit2 | Free | P0 | GK moved off libgit2 to fix LFS, SSH config, hooks and signing support |
| Large-repo performance tuning | Max commits in graph, auto-fetch interval, repo maintenance (`git maintenance run`) | Free | P0 | GK's main advice is to lower limits or restart daily; we should be fast without tuning |
| Shallow clone | Clone with limited depth from the Clone dialog | Free | P1 | Added 11.8 / 11.9 |
| Sparse checkout | Sparse checkout during clone and per repo | Free | P2 | Added 11.10.0 (Mar 2026) |
| Git LFS support | Track, pull and prune LFS objects | Free | P1 | A long-running performance complaint in GK |
| Submodules | View and update submodules | Free | P1 | Git Executable support added in 11.5 |
| Worktrees | Create and switch worktrees, one tab per worktree, WIP node per worktree | Free (some agent features Pro) | P1 | GK 12.x builds its agent workflow on worktrees |
| Integrated terminal | Built-in multi-session terminal per repo/worktree | Free | P2 | xterm.js v6 in 12.0; multiple tabs in 12.6 |
| CLI launcher | `gitkraken <path>` opens a repo from the shell | Free | P1 | Added 12.1.0; we should ship `git-averse .` |
| Command palette | Ctrl/Cmd+P fuzzy search over commands, files, repos, worktrees and settings | Free | P0 | Keyboard-first entry point |
| Keyboard shortcuts | Global shortcuts and graph navigation (J/K, arrows) | Free | P0 | No custom key remapping in GK; we should allow rebinding |
| Themes (light/dark/high contrast) | Built-in themes | Free | P1 | Custom themes **disabled** in 11.8.0, which is an opening for us |
| Accessibility | Screen-reader, keyboard-only and high-contrast support | Free (high-contrast theme only) | P1 | No VPAT or screen-reader docs found for GK |
| Account sign-in | GitKraken account; browser-based sign-in since 12.3 | Required for most use | N/A (do not replicate) | Git-Averse: **no account ever**; integrations use per-provider tokens only |
| Private repo access | Use with private remote repositories | Pro+ | P0 (free in Git-Averse) | GK Free = "only local repos and public remotes" |
| Offline / air-gapped use | Works with no internet and no licence server | On-Premise Serverless (paid, 10-user min.) | P0 | Free and offline-first by default in Git-Averse |
| Self-hosted / On-Premise | Self-hosted licence server and local auth | Enterprise / On-Prem | P3 | Not needed: there are no licences to manage |
| Telemetry | Usage telemetry, partly through the GitKraken CLI (12.0.1 fixed On-Prem leakage) | All | P1 (opt-in only) | Git-Averse: off by default, documented, one toggle |
| Synced settings and integrations | Integrations tied to the account and synced across devices (12.3) | Free/Pro | P3 | Optional: export/import a settings file instead |
| Auto-update | In-app updater | Free | P1 | Linux: leave updates to the package manager |
| AI features (Commit Composer, conflict resolution, commit messages) | LLM-assisted commits, conflict resolution, explanations; bring-your-own-key | Free credits / Pro+ | P3 | Optional plugin with BYO key or local model; never required |
| Agent Sessions view | Track Claude Code, Codex, Copilot CLI, Cursor and OpenCode sessions per worktree | Free (public repos) / Pro | P3 | 12.x headline feature; possible later plugin |
| Multi-repo workspaces | Cloud Workspaces grouping several repos | Free (local) / Pro (shared) | P2 | Do it locally: a workspace file of repo paths |
| Repo maintenance command | "Perform Repo Maintenance" runs `git maintenance run` | Free | P2 | Also offer `git gc` and LFS prune |

### Tech stack and Git engine

- **Electron shell.** The Electron version is bumped often: v34 (11.1.0), v36 (11.5.1, to fix slowness on macOS Tahoe), v38 (11.6.0), v41 (12.1.0). Keeping Electron current is a constant maintenance cost, and sometimes the cure for a platform-specific performance bug.
- **NodeGit/libgit2 era.** GitKraken originally chose NodeGit (Node bindings for libgit2) so users would not need Git installed.
- **Git Executable era.** In August 2023 GitKraken announced a move to the git CLI. Its reasons: libgit2 develops "an order of magnitude" slower than Git and focuses on Git hosts rather than clients. The move was meant to fix poor LFS performance, SSH config support, hook output streaming, and SSH/GPG signing. The first operations moved were commit, fetch, push, ahead/behind counts, merge-base, branch rename/delete, tag delete, SSH signing, GPG signature verification and graph refresh. Later releases added reset hard/mixed/soft, undo checkout and submodules (11.5), opening shallow repos (11.6), and squash on merge (11.9). Since 11.0 a Git binary has been bundled and kept current.
- **Measured gains (11.5.0, with the Git Executable).** Commits and checkouts more than 100% faster on the VS Code repo, large repos opening up to 480% faster, stashes loading up to 100x faster, and up to 20% less RAM. This confirms that using the git CLI is the right engine choice.
- **Terminal.** xterm.js v6 (12.0) with multiple sessions per worktree, minimise/kill from the header (12.1), and multiple tabs (12.6).

### Platforms and packaging

- Windows 10+ x64 `.exe`, plus ARM64 since 11.8.0.
- macOS 12+ `.dmg` for Intel and Apple Silicon. The docs warn users to check that the build matches their chip; the wrong build hurts performance.
- Linux: `.deb` (Ubuntu/Debian), `.rpm` (RHEL 8+, Fedora 39+), `.tar.gz`, and Snap (`snap install gitkraken --classic`). ARM since 11.8.0. Other distros "may work but aren't officially supported". The glibc < 2.28 cut-off was announced in 11.2 and Ubuntu 18 was dropped in 11.3. 11.9 fixed startup on older distros.
- There is no official Flatpak, AppImage, AUR, winget or Homebrew package in GK docs. Community packages exist.

### Performance and memory

- GitKraken's own advice for slow repos: set auto-fetch to 0, lower "Max Commits in Graph", run Perform Repo Maintenance (`git maintenance run`), run `git gc`, solo or hide branches, delete stale local branches, prune LFS, re-clone, and **restart daily to clear accumulated memory or cache usage**. Antivirus scanning and slow file systems also hurt.
- Community reports: about 5–10x slower than the CLI on a ~1.5 GB repo; Unity/LFS projects take about twice as long as the CLI; LFS commands run repeatedly, apparently once per file; CPU pinned and the app unusable on commits with thousands of files; slow tab switching.
- Recent fixes show where the hot spots are: Commit Composer on large diffs (12.5), merges that add and delete many files (12.6), GitLab API call spam (12.4).

### Account, licensing, telemetry and offline use

- Free (Community) tier: Desktop, GitLens, CLI and gitkraken.dev, a 14-day Advanced trial, and unlimited non-enterprise cloud integrations, but **only local repos and public remotes**. Many new features (for example the Agent Sessions view) only work on public repos in Free.
- Paid tiers: Pro (up to 2 seats), Advanced (up to 10), Business (up to 100), Enterprise (20+). Each adds AI credits, Launchpad, conflict detection, SSO, Insights and similar.
- 12.3.0 moved sign-in to the browser and tied integrations to the GitKraken account, synced across devices. 12.4.0 auto-connects providers on sign-in.
- Telemetry: GitKraken says it collects "only the most basic usage telemetry" for agent hooks. 12.0.0 accidentally sent telemetry from On-Premise and Standalone clients through the GitKraken CLI; 12.0.1 fixed it. We found no documented single opt-out toggle in the Preferences docs.
- Offline: real no-account offline use needs **On-Premise Serverless** (`.dat` licence) or **Self-Hosted** (Docker licence server). Both are sold separately with a 10-user minimum.

### Accessibility

- What exists: light, dark and **high-contrast** themes, a command palette (Ctrl/Cmd+P), and graph keyboard navigation (J/Down for next item, and so on).
- What is missing: no screen-reader documentation, VPAT or accessibility statement was found, and no release in 11.x or 12.x lists an accessibility change. A canvas-drawn commit graph is usually invisible to screen readers.

### User pain points (community sources)

1. **Login required**, even for local repos ("no way to use it without sign in, not even open a local git repo").
2. **Private repos are paywalled**, and the free tier excludes commercial use (users resent the licence changes).
3. **Performance**: slower than the CLI, heavy RAM and CPU use, LFS especially slow, occasional hangs.
4. **Pricing at scale** is a common reason teams switch away.
5. **Product direction**: the 12.x releases centre on AI agents and cloud services (gitkraken.dev, Code Review moved to the web in 12.3) while long-standing basics stay unfixed. Features have been removed (custom themes in 11.8, GitHub Actions panel in 11.10).
6. Some users object to the company itself (for example its political donations). An open-source, community-run project avoids that kind of objection.
7. Praised and worth keeping: an "intuitive UI", the graph, drag-and-drop, visual interactive rebase, and a good diff and merge tool.

### Competitor landscape

| Client | Licence / price | Platforms | Tech | What it does better than GK |
|---|---|---|---|---|
| GitHub Desktop | Free, MIT (open source) | Win, Mac (Linux via community fork) | Electron + bundled git CLI (dugite) | Truly free with no paywall, simple, open source; but no full graph and limited rebase |
| Fork | ~$59.99 one-time, free evaluation | Win, Mac only | Native | Speed, repo manager, history and blame investigation, interactive rebase; no Linux |
| Sourcetree | Free (Atlassian account) | Win, Mac | Native | Free with private repos; but slow and has no Linux |
| SmartGit | Free for non-commercial/OSS/education, paid otherwise | Win, Mac, Linux | Java | Linux support, deep features, one licence for all OSes |
| Sublime Merge | ~$99/user or $75/user/yr; free evaluation with no account, tracking or time limit | Win, Mac, Linux | Native C++ (Sublime platform) | Very fast, keyboard-driven, no account, no telemetry |
| GitButler | Free; FSL-1.1 (becomes MIT after 2 yrs), source-available | Win, Mac, Linux | Tauri + Svelte + Rust (`but` CLI) | Virtual/parallel branches in one working dir, small footprint, AI-era workflow |
| Lazygit | Free, MIT | Any terminal | Go | Fast, very good interactive rebase, YAML custom commands, rebindable keys |
| gitui | Free, MIT | Any terminal | Rust | Very fast startup and low memory on huge repos |
| GitAhead | Free, MIT; **discontinued** (2021) | Win, Mac, Linux | Qt + libgit2 | Native and light |
| Gittyup | Free, MIT; maintained continuation of GitAhead (2.0.0) | Win, Mac, Linux (Flatpak) | Qt 5.12+ + libgit2 (vendored) | Open source, native and light |

## Implementation notes for Git-Averse

**Engine**
- Use the **git CLI as the engine**, as GitKraken and GitHub Desktop do. Detect the system `git`, optionally bundle a pinned Git (and git-lfs), and show the version in Preferences. Parse porcelain formats only: `git status --porcelain=v2 -z --branch`, `git for-each-ref --format=...`, `git log -z --format=%H%x00%P%x00...`, `git diff --raw -z`, `git cat-file --batch` for blobs. Use libgit2 or gitoxide (`gix`) only for **read-only hot paths** if profiling shows the CLI is too slow, for example graph topology and ref listing.
- **Fetching the graph.** Stream `git log --topo-order --format=... -z` in pages of 1–5k commits and do lane layout incrementally in a worker thread, not the UI thread. Use `git commit-graph write --reachable --changed-paths` (or `git maintenance start`) so log, merge-base and path history run fast on big repos. Get ahead/behind counts from a single `git for-each-ref --format='%(ahead-behind:HEAD)'` (Git 2.41+), not one `rev-list --count` per branch.
- **Status on huge repos.** Turn on `core.fsmonitor=true` (built-in FS monitor, Win/Mac) and `core.untrackedCache=true` when the user opts in. Debounce file-watcher events. Never re-run status on every keystroke.
- **LFS.** Batch everything (`git lfs pull`, `git lfs fetch --include`) and never call LFS once per file, which is GK's known failure. Show real progress by parsing `GIT_LFS_PROGRESS` or `--progress` output.
- **Shallow and sparse.** `git clone --depth N --filter=blob:none` (partial clone) and `git sparse-checkout set --cone <dirs>`. Expose both in the clone dialog from day one; GK only added them in 2026.
- **Hooks, signing, SSH.** Because we call real git, `core.hooksPath`, `gpg.format=ssh`, `~/.ssh/config`, credential helpers and `includeIf` all just work. Stream hook stdout and stderr into a panel.

**Shell and footprint**
- Avoid the memory complaints. Prefer **Tauri (Rust + webview)** or keep Electron with strict budgets: a virtualised graph and lists, no unbounded caches, and a measured idle RSS target (e.g. < 250 MB on a 100k-commit repo). Publish benchmarks against GK in the docs, since speed is a selling point.
- Render the graph on canvas or WebGL for speed, but **mirror it in an accessible DOM/ARIA tree** (`role="treegrid"`, one row per commit, with an aria-label holding subject, author, refs and date) so screen readers can use it.

**Packaging**
- Ship `.deb`, `.rpm`, **AppImage**, **Flatpak (Flathub)**, AUR, Snap, Homebrew cask, winget/Scoop, and a macOS universal/arm64 `.dmg`, all from CI on x64 and arm64. Support older glibc where possible, or ship AppImage/Flatpak for older distros.
- Add a `git-averse [path]` launcher on PATH.

**Trust and principles (turn GK's pain points into features)**
- **No account, no licence check, no paywall**: private repos and commercial use are allowed, and the app works fully offline.
- Telemetry is **off by default**. If it is ever added, make it opt-in and publish the exact payload schema.
- Store integration tokens (GitHub, GitLab, Bitbucket, Gitea/Forgejo, Azure DevOps) in the **OS keychain** (libsecret, Keychain, Credential Manager), with no cloud sync.
- Keep custom **themes** (a JSON theme file) and **rebindable keys** (a keybindings JSON); GK removed or never offered these.
- Make AI a plugin with bring-your-own-key or a local model (Ollama, etc.), never in the core workflow.

**UX to copy**
- From GK: the graph, drag-and-drop branch onto branch to merge or rebase, visual interactive rebase, the 3-way merge tool, Ctrl/Cmd+P palette, tabs per repo, a WIP node at the top of the graph (one per worktree).
- From Fork: the repo manager. From Sublime Merge: keyboard speed. From Lazygit: custom commands. From GitButler: working on parallel branches. From GitHub Desktop: no friction for beginners.
- Add a "Repo health" action (maintenance, gc, commit-graph, LFS prune) and show the result instead of telling users to restart the app.

## Sources

- https://help.gitkraken.com/gitkraken-client/how-to-install
- https://help.gitkraken.com/gitkraken-desktop/performance-issues/
- https://help.gitkraken.com/gitkraken-desktop/11x/
- https://help.gitkraken.com/release-notes/current/
- https://help.gitkraken.com/start-here/preferences/
- https://help.gitkraken.com/start-here/command-palette
- https://help.gitkraken.com/?p=1998 (keyboard shortcuts)
- https://support.gitkraken.com/gitkraken-desktop/stand-alone/
- https://www.gitkraken.com/pricing
- https://www.gitkraken.com/blog/gitkraken-desktop-12-0-1-update
- https://gitkraken.com/blog/gitkraken-client-migrating-from-libgit2-to-git-executable
- https://gitkraken.com/blog/nodegit-libgit2
- https://snapcraft.io/install/gitkraken/rhel
- https://www.componentsource.com/product/gitkraken/releases/2943716 (11.8.0)
- https://www.componentsource.com/product/gitkraken/releases/2946766 (11.9.0)
- https://www.componentsource.com/product/gitkraken/releases/2951151 (11.10.0)
- https://feedback.gitkraken.com/suggestions/196652/comment/355456 (LFS performance)
- https://feedback.gitkraken.com/suggestions/221522/comment/381829 (large commits)
- https://feedback.gitkraken.com/suggestions/196509/comment/278097 (tab switching)
- https://forum.unity.com/threads/gitkraken-com.393521/
- https://alternativeto.net/software/gitkraken/reviews/
- https://www.slant.co/versus/13489/17584/~gitkraken-client_vs_fork
- https://stackshare.io/stackups/fork-vs-gitkraken-vs-sublime-merge
- https://toolradar.com/alternatives/gitkraken
- https://toolradar.com/guides/best-git-gui-clients
- https://git-scm.com/tools/guis
- https://community.gamedev.tv/t/way-to-use-gitkraken-offline-only/73447
- https://aicoolies.com/comparisons/gitbutler-vs-gitkraken
- https://linuxlinks.com/gitbutler-git-branch-management-tool
- https://aur.archlinux.org/packages/gittyup
- https://github.com/0verEngineer/Gittyup
- https://github.com/Efreets/GitAhead
- https://sumguy.com/gitui-vs-lazygit-git-tuis/
- https://www.pistack.xyz/posts/2026-08-29-lazygit-vs-gitui-vs-tig-git-terminal-ui-comparison/
- https://yhetil.org/guix/87mt8he2q5.fsf@gnu.org/ (libgit2 vs git CLI clone cost, Guix)
