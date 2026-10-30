# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Live-update safety net (ADR-0005 amendment of 2026-10-29). When the window regains focus, and every 60 s while it is focused (5 s while live updates are degraded), the app checks HEAD, the index, packed refs and the current branch for changes the watcher missed; it never polls while unfocused. A failed watch is reported as `repo.degraded` and the status bar shows "Live updates limited" or "Untracked files hidden"; the untracked-files limit is checked again every 5 minutes instead of lasting the whole session. New core method `repos.check`.
- The Gitaverse logo is the app icon on Linux: a hicolor set from 16 to 512 px (simplified at 16 to 32 px) and a 1024 px transparent master made from the delivered logo, and the X11 window shows it.
- Linux packages: deb, AppImage, pacman, rpm (`cargo-generate-rpm`) and a Flatpak manifest with git 2.56.0 built in. Each package has the desktop entry, AppStream metadata (`org.gitaverse.Gitaverse`) and the licence files, including a third-party licence inventory generated with cargo-about. A release profile (thin LTO, stripped). Docs: `packaging.md`, `third-party-licences.md`, and `brand-brief.md` §11 for the delivered logo.
- Accessibility: the commit graph reports its size and each commit's position in the history to screen readers, and toasts are announced. `cargo xtask check-a11y` checks the desktop app's accessibility trees on 16 screens in an isolated AT-SPI session, and `accessibility.md` has the screen-reader checklist. ADR-0004 decision 9 is amended: the graph is a virtualised list, not one node per commit of the whole history.
- `cargo xtask measure-memory` measures the desktop app's memory (PSS, USS, RSS) under Xvfb on the start screen, the demo and a 100,000-commit history and checks the 250 MB budget, which is now met: 239 MB with the 100k history, 234 MB on the demo and 223 MB for an empty window (release profile, quiet machine), an 11 MB margin. ADR-0006 records the allocator decision (glibc's default stays; mimalloc and an arena cap were measured and rejected) and the proposed GPUI change for GL enumeration.
- `cargo xtask coverage` checks each crate's line coverage against the ADR-0003 minimums of the retired coverage job, and `cargo xtask mutants` runs `cargo mutants` per crate of the mutation scope against its minimum score, in a memory-capped systemd scope so a runaway mutant cannot exhaust the machine's memory.
- Every command has an undo guarantee row (67 kinds). Pushes, conflict steps, continue/skip/abort and maintenance are explicitly not undoable; fetch, pull, remote management, merge, rebase, cherry-pick, gitflow and saving a file are undoable with compare-and-swap, keeping uncommitted work. `undo_guarantee_gaps` checks a registry against the table.
- Windows and macOS checks from Linux: the `rust-cross` CI job now lints the GPUI crates for both targets too, and a new `rust-wine` job runs the Windows adapter, pty, bundled-git and UI tests under Wine with Git for Windows. Results and the Wine limitations are in `rust-port-plan.md` ("Windows and macOS from Linux").
- Project hub in `docs/` for management, sprints, versions, documentation and infrastructure.
- Vision, roadmap, backlog, Sprint 00 and ADR-0001 (tech stack, proposed).
- Desktop stack research in `docs/research/desktop-stack/` (18 candidates scored), with the recommendation added to ADR-0001 and `architecture.md`.
- Versioning policy, release plan and release checklist.
- GitKraken feature research in `docs/research/gitkraken/` (7 areas) and a feature catalogue of 189 features in `docs/documentation/features.md`.
- `README.md` and `CHANGELOG.md`.
- ADR-0001 accepted (Electron + TypeScript, git CLI engine, headless core first).
- ADR-0002 (core architecture and package boundaries) and ADR-0003 (testing strategy); `architecture.md` rewritten for the headless core; new `coding-standards.md`, `testing.md` and the module-level `implementation-plan.md` (24 Round 1 modules in 8 waves, later waves scoped, feature traceability).
- Headless core Round 1 (modules M-01 to M-24): 16 TypeScript workspace packages with no UI and no Electron.
  - Basics:
    - kernel primitives: `Result`/`AppError`, cancellation, caches, event bus, `Secret` redaction;
    - domain model;
    - columnar commit-graph store and lane layout;
    - hunk/line patch algebra and text codecs.
  - Git and OS ports and adapters:
    - ports for git, the OS and GPG;
    - streaming git porcelain parsers with golden corpora;
    - hardened git execution (command builder, scheduler, `cat-file` pool, stderr classifier);
    - git CLI read and write engines with contract suites;
    - Node adapters (spawner, file system, two-level watcher, store, HTTP, logging) and a GPG/SSH signing adapter.
  - Application:
    - repository sessions with locking and refresh;
    - persisted app state;
    - query services (graph, log, status, diffs, history);
    - a command pipeline with an undo/redo journal;
    - local operations (staging down to lines, commit/amend, branches, tags, stashes, reset/revert, worktrees, submodules, ignore, init templates, hooks);
    - a commit signing service.
  - API and host:
    - a typed API (zod schemas, in-process and MessagePort transports, event stream) and the local operations API;
    - the `createCore()` composition root and the `gitaverse-core` dev CLI. This reaches the 0.1 and 0.2 core milestones.
  - Test support: test doubles, an isolated git environment and fixtures, and an application scenario harness. There are 6,110 tests with 99.3 % line coverage.
- Monorepo tooling: TypeScript project references, Vitest projects, ESLint with boundaries, dependency-cruiser, Prettier, Stryker, a traceability check, and CI (`check.yml`, `mutation.yml`).
- Round 1 report (`docs/management/round-1-report.md`).
- Headless core Round 2 (modules M-25 to M-50): 13 more workspace packages (29 in total), still with no UI and no Electron. This reaches the 0.3 to 0.6 core milestones.
  - Remotes (0.3): remote engine (fetch, push with force-with-lease, clone variants, progress, askpass bridge, kill-safe cancellation); credential store over `git credential` with a session store and SSH key service; remote, fetch, auto-fetch, pull, push, clone, proxy and LFS-detection services; `api-remote`.
  - Rewrite (0.4): merge, rebase (including interactive plans), cherry-pick, sequencer, conflict and mergetool engine; the conflict-marker model (merge, diff3, zdiff3); rewrite services with undo; `api-rewrite`.
  - Hosting (0.5): integration core (accounts, OAuth with PKCE and device flow, pull requests, issues, decorations, circuit breaker); adapters for GitHub, GitLab, Bitbucket Cloud, Bitbucket Data Center, Azure DevOps and Gitea; `api-hosting`.
  - Productivity (0.6): blame, search index, settings and profiles, workspaces and Launchpad, working files, pty adapter and terminal service; `api-productivity`.
  - 1.0 backend: maintenance and diagnostics export; bundled-git locator with a system-git toggle.
  - `createCore()` wires every new group, with a typed `HostMethods` client and 46 end-to-end flows through both transports. Tests run on mocked HTTP and local bare repositories only. There are 12,028 tests with 99.2 % line coverage.
- ADR-0002 amendment (2026-10-21): the environment passed to git (`GNUPGHOME`, SSH, askpass, display, TLS trust, opt-in trace).
- A shared real-git test stack in `@gitaverse/application-testing`, and `.github/CODEOWNERS`.
- Round 2 report (`docs/management/round-2-report.md`).
- UI prototype brief for Claude Design (`docs/documentation/ui-prototype-brief.md`).
- Desktop app `apps/desktop`: Electron + React 19 implementation of the Claude Design prototype "Gitaverse v2". It runs on the prototype's in-memory demo repository; the headless core is not connected yet.
  - Window: tabs, toolbar, rebase banner, status bar with progress, dark, light and high-contrast themes.
  - "Universe" commit graph: stars sized by churn, lineage highlighting, zoom and pan, drag a lane onto another to merge, rebase or open a PR.
  - Left panel (branches, remotes, PRs, tags, stashes, worktrees, submodules) and right panel (commit details, working changes and commit composer, conflict summary, PR #42).
  - Diff (unified and split, word highlights, stage hunks and lines) and a 3-pane merge tool.
  - Command palette and keyboard navigation; context and drop menus; ten dialogs; toasts with Undo; undo and redo of every action.
  - 135 tests (model, store, keyboard, whole-window integration), its own ESLint config, and a CSP for production builds. Docs: `docs/documentation/desktop-ui.md`.
- The desktop app opens real repositories through the headless core.
  - The Electron main process runs `createCore()` behind a typed, sandboxed preload bridge (`window.gitaverse`).
  - Opening: folder picker (Ctrl+O), the recent list, folders dropped on the window, or paths on the command line. One tab per repository, each with its own state; live refresh from the core's watcher.
  - Real branch lanes: the trunk owns its history, colours are stable, deleted merged branches are packed into rows, and stash commits are left out.
  - Real diffs, commit details and line counts.
  - Operations: staging (files, hunks, lines), discard, commit and amend, undo/redo through the core's journal, fetch, pull, push and force push with lease, upstream setup, checkout (stash or bring changes along), branch create and delete, merge, rebase, cherry-pick, revert, reset, stash push/pop/drop, and Continue/Skip/Abort.
  - A credentials dialog for git's prompts.
  - Features not connected yet say so (clone, interactive rebase, tags, pull requests, merge tool, …).
  - 69 more desktop tests, including 7 against real git.

- Rust port, wave 1 (ADR-0004: Rust everywhere, GPUI for the desktop UI, git CLI kept as the engine; the TypeScript code stays until each crate reaches parity). A Cargo workspace in `crates/` with `gitaverse-kernel`, `-domain`, `-patch`, `-graph`, `-ports`, `-git-parsers`, `-git-exec` and `-test-support`: about 71,000 lines and 1,361 tests (90 against real git) that port the TypeScript tests and read the same golden data. `npm run rust:check` and `npm run rust:test:int`, a Rust CI job and per-crate coverage gates. Plan in `docs/management/rust-port-plan.md`, standards in `docs/documentation/rust-coding-standards.md`.

- Rust port, wave 2: the git engine (`gitaverse-git-read`, `-write`, `-remote`, `-rewrite`, `-blame` and the `gitaverse-git-engine` facade), the test infrastructure (`gitaverse-git-fixtures`, `gitaverse-testing`) and `gitaverse-xtask` (golden recording, traceability, a crate-graph check and a bench runner). Every port interface now lives in `gitaverse-ports`. The workspace has about 168,000 lines of Rust and 3,489 tests; CI adds git 2.39 and latest, and Windows/macOS lint jobs.

- Rust port, wave 3: the adapters (`gitaverse-adapter-os` with the `ureq` HTTP client and `notify` watcher chosen in ADR-0005, `-gpg`, `-credentials`, `-pty`, `-git-bundled`, and the GitHub, GitLab, Bitbucket Cloud, Bitbucket Data Center, Azure DevOps and Gitea hosting adapters on a shared `gitaverse-hosting-common`). 5,706 Rust tests pass; CI adds Windows and macOS test runs for the OS adapters.

- Rust port, wave 4: the application layer, one crate per module (`gitaverse-app-session`, `-appstate`, `-commands`, `-queries`, `-settings`, `-terminal`, `-local`, `-signing`, `-maintenance`, `-search`, `-files`, `-rewrite`, `-remote`, `-integrations`, `-workspaces`), the `gitaverse-application` facade and `gitaverse-application-testing`. 8,564 Rust tests pass and every application crate has at least 92 % line coverage, which CI now gates at 90 %.

- Rust port, wave 5: the API surface (`gitaverse-api` with the in-process and channel transports, and `gitaverse-api-local`, `-remote`, `-rewrite`, `-hosting`, `-productivity`), the `gitaverse-host` composition root and `gitaverse-cli`, which builds the `gitaverse-core` binary (`gitaverse-core open . graph --json`). All 37 end-to-end flows of the TypeScript core pass in Rust; this is the Rust core parity milestone. 9,731 Rust tests pass.

- Rust port, wave 6: the desktop app in GPUI (`gitaverse` binary). `gitaverse-ui-model` (store, keyboard, graph, diff, merge and rebase models), `gitaverse-ui-repo` (real repositories through `gitaverse-host`), `gitaverse-ui-theme` (dark, light and high-contrast themes from the design tokens, Geist fonts, icons), and the `-ui-graph`, `-ui-panels`, `-ui-diff` and `-ui-overlays` views reach feature parity with the Electron prototype. ADR-0006 (proposed) records the GPUI spike: a 100,000-commit graph, a 10,000-line diff, start-up in under 0.4 s, and accessibility through AccessKit. `cargo xtask syslibs` builds without the xkbcommon development packages. 10,265 Rust tests pass.

### Changed
- Live updates are faster and lighter (ADR-0005 amendments of 2026-10-29). The window no longer adds its own 250 ms debounce: a change loads as soon as the core reports it, one load per repository at a time, and changes that arrive during an operation, an open or another load are loaded afterwards instead of dropped. Results are ordered by the core's change counters, so an older snapshot never replaces a newer one, and an operation's own echo loads nothing more (one snapshot per stage or commit instead of two). A change that only touches the working copy reloads the file list alone: 5 git processes per file edit instead of 9, and no history, ref or log reads. A failed background refresh is retried once before a toast is shown.
- Live updates spawn fewer git processes and no longer blank the diff. `git remote` runs only when `.git/config` changes instead of on every status read (one git process fewer per file edit, commit, checkout, stash or merge: 153–157 → 136–137 git processes per measured 20-action session). A status read that arrives while the background prefetch of the same change is running waits for it instead of starting a second `git status`. While the diff of the selected file and side reloads it stays on screen; switching to another file, side or commit still clears it at once. A folded commit's details header says `Merged into main · abc1234` instead of naming the lane it borrows from its merge.
- The graph no longer draws grey "merged branches" rows. The commits of branches that were merged and deleted fold into their merge commit, and the columns close up. The merge shows a chip with the branch name read from its message (git, GitHub, GitLab and Bitbucket formats), the number of commits and the lines changed, for example `feature/x · 3 commits · +120 −14`. Clicking the chip, or pressing Enter on the selected merge, lists the folded commits in the details panel, and each one opens with its details and diff. Search, parent links and Undo that reach a folded commit land on its merge. Screen readers hear "merged feature/x, 3 commits" in the merge's name. The new "Show merged work" setting (command palette, saved as `ui.showMergedWork`, off by default) brings the rows back, named after their branches. Live branches and squash merges are unaffected. The demo's c11 now merges `feature/word-diff`.
- Desktop memory (ADR-0006 notes of 2026-10-29). On Linux the app re-runs itself once with only the Vulkan drivers of the installed GPUs and no EGL vendor scan, falling back to the user's environment if the window cannot open (`GITAVERSE_NO_REEXEC=1` turns it off). File diffs are cut at 4 MiB with a "Show full diff" button, and the diff view keeps its rows between renders. Commit details and sizes live beside the history, so selecting a commit no longer copies it. The desktop core cache is 64 MiB, the commit-details cache is bounded by bytes, and closing a repository releases its blame, search, churn and author entries. Release build, PSS, median of 3: empty window 223 → 158 MB, demo 234 → 168 MB, 100k history 239 → 172 MB, whole 100k history 649 → 287 MB, 500k-line diff 407 → 266 MB, rewritten lockfile 960 → 250 MB, 25 tabs 273 → 201 MB.
- Desktop graph readability.
  - Star size grows with the logarithm of lines changed and is capped at 32 px, so big commits no longer swallow their neighbours; glows and the selection halo are smaller.
  - One short label per star (lines added and removed), hidden when zoomed too far out to fit.
  - The commit tooltip appears after a short pause, floats above every panel next to the star (never clipped), and hides while panning, scrolling or clicking.
  - Commit messages in the details panel no longer repeat their trailer lines.
- Rust tests: integration and end-to-end tests (real git, processes, loopback sockets, pty, gpg, ssh-keygen) are no longer `#[ignore]`d; plain `cargo test --workspace` runs all of them, and CI has a single test step.
- Developer commands are cargo only: `cargo xtask check` runs the whole gate (fmt, clippy, crate graph, traceability, Markdown links, tests), new `cargo xtask check-docs` checks every relative Markdown link and heading anchor and that `docs/` holds only Markdown, and `.cargo/config.toml` adds aliases for the steps and the two binaries (`cargo lint`, `cargo fmt-check`, `cargo test-all`, `cargo crate-graph`, `cargo traceability`, `cargo check-docs`, `cargo golden-record`, `cargo desktop`, `cargo core`).
- Mutation testing moved from Stryker to a weekly `cargo-mutants` workflow over the same scope and thresholds.
- Tests: the first cargo-mutants run over the parsers, patch, graph, kernel and app-commands crates. New tests close the gaps it found (parser input validation, error record numbers, byte accounting and growth of the graph store and OID index, redaction of glued and padded credentials, redo snapshots, the pinned repository id); equivalent mutants are listed in `.cargo/mutants.toml`. Scores: parsers 100%, patch 100%, graph 97%, kernel 100%, app-commands 97%.
- The project concentrates on Linux: the checks of the removed workflows are local commands (`docs/infrastructure/ci-cd.md`), and Windows and macOS are untested until CI returns.
- Docs describe the Rust implementation as the only one: `README.md`, `contributing.md`, `testing.md`, `architecture.md` and `desktop-ui.md` rewritten for Rust (the Electron prototype is now a history section); the language-neutral rules of the TypeScript `coding-standards.md` (commits, definition of done) moved into `rust-coding-standards.md`.
- Renamed to **Gitaverse** everywhere: the app title and text, docs, package scope (`@gitaverse/*`), environment variables (`GITAVERSE_*`), the undo refs (`refs/gitaverse/*`), the per-repository directory (`.git/gitaverse/`), the settings directory and the renderer bridge (`window.gitaverse`).

### Removed
- The GitHub Actions workflows (`.github/workflows/check.yml`, `mutation.yml`), on 2026-10-28. Every check is a local command; the list and the full record of the removed jobs (git matrix, Windows and macOS, cross check, Wine, runner disk) are in `docs/infrastructure/ci-cd.md`. All nine jobs were green on `1125a84` (run 40712527963) before the removal.
- The TypeScript implementation, retired after the Rust port reached parity (2026-10-27): the headless core in `packages/` (29 npm workspace packages), the Electron and React prototype in `apps/desktop`, and the Node tooling (`package.json`, `package-lock.json`, `tsconfig*.json`, Vitest, ESLint, Prettier, Stryker and dependency-cruiser configuration, `.nvmrc`, `node_modules/`, `coverage/`). The `check (node)` CI job is gone; golden corpora live in the crates (`crates/*/tests/golden/`). The TypeScript coding standards (`docs/documentation/coding-standards.md`) are retired with it.

### Fixed
- Loading a long history page by page is linear again: from the second page on, `commits.search` continues one `git log` walk (kept open 3 s between pages, at most 4) instead of walking every earlier commit again with `--skip`. The whole 1,000,000-commit history loads in about 8 s of git instead of about 20 minutes (the `history-1m` scenario now finishes in 32 s), and `history-100k` loads about 3.5 s faster. Results do not change; a page whose walk is gone walks again from its offset.
- Closing and reopening a repository no longer leaves about 0.4 MB behind per cycle: the desktop's GPU re-exec also caps glibc's malloc arenas at two (`MALLOC_ARENA_MAX=2`, unless the user set it or `GLIBC_TUNABLES`; children get the user's setting back). The memory was freed but kept by per-thread arenas, not leaked. `cycle` now meets its targets (0.17 MB per cycle, 2.1 MB after ten cycles; was 0.40 and 4.2), and `history-100k` settles 22 MB lower (264 MB). ADR-0006 notes of 2026-10-30.
- Missed or wasted refreshes of the watcher: dropping an older stash (`git stash drop stash@{1}`) now updates the stash list; edits inside `rebase-merge/`, `rebase-apply/` and `sequencer/` are seen while a rebase or cherry-pick is stopped; and a directory created after the watch started that git ignores (for example a new `build/` or `dist/`) is no longer watched, so a build into it costs one refresh instead of one per write. The undo refs (`refs/gitaverse/**`) no longer trigger a refresh.
- Opening a repository was slow and showed nothing. The worktree watcher watched every directory git ignores (14,208 inotify watches in this repository, 13,742 of them under `target/`; 3.4 to 6.4 s between discovery and the first status read) and the open waited for it. It now skips the directories an ignore pattern matches (`git status --ignored=matching`, listed again when a `.gitignore` changes), starts in the background once the git-dir watch is up, and refreshes the worktree once when it is ready: 454 watches, and the first status read 15 ms after discovery (release build). The start screen shows "Opening <folder>…" with a progress bar while an open runs (start screen, recents, drag and drop, command line), and a second open asked for meanwhile is refused with a toast.
- A pull that stopped on conflicts was not recorded for undo (the pipeline could not read the unmerged index afterwards), so its fetched refs could never move back. Pull no longer asks the pipeline to record the index, as merge and rebase already do not; after the merge or rebase is aborted, undo restores the state before the pull exactly. Undo is refused while the operation is in progress, never reported as done over conflict markers.
- `cargo xtask measure-memory` removed neither `WAYLAND_DISPLAY` nor the session bus, so on a Wayland session the app opened on the user's desktop instead of Xvfb. Each run now has its own session bus and no access to the user's display.
- `cargo xtask mutants` limits each mutant's build to two cargo jobs and fails a crate when the memory cap killed a build, which cargo-mutants would otherwise count as an unviable mutant and leave out of the score.
- The desktop entry, AppStream metadata and package summaries no longer call the app "free, open-source" while its licence is still to be decided.
- Undoing "Start feature/release/hotfix" (gitflow start) now checks the previous branch out again, so files that only the base branch has no longer stay behind in the working tree. Redo starts the branch again.
- Windows: watching a directory that does not exist reported an error instead of "vanished"; reading a directory as a file reported `EPERM` instead of `EISDIR`.
- Newer git: stash undo failed with git 2.56 (`git stash store` refuses `--end-of-options`), and an unmerged branch delete was not recognised with git 2.45+ (the message lost its period).
- Fetch with git 2.48+: git now creates `refs/remotes/<remote>/HEAD`, so a fetch reported one extra ref and its undo failed with `UndoConflict` (and could delete the remote-tracking branch through the alias). Fetches now leave the remote HEAD alone on every git version (`followRemoteHEAD=never`), never report symbolic refs (this also fixes fetch undo in clones, which conflicted on every git version), and ref deletion no longer follows symbolic refs. Other git 2.56 and 2.39 fixes: graph and log limits above 2^31-1, `cat-file`'s `submodule` answer, silent stash-apply conflicts, the `pick <oid> # <subject>` rebase todo, and askpass prompts whose user name contains `'` (git 2.39).
- File watcher: on Linux, files in nested directories created while `@parcel/watcher` was not yet watching them raised no event. The adapter now watches and reports such directories, and the test retry is gone.
- Signing with a non-default `GNUPGHOME`, and the user's `GIT_SSH_COMMAND` and askpass programs, now reach git.
- Undo journal: linked worktrees could share another worktree's cached journal entries.
- Undo of a stash rename could restore the wrong stash slot.
- Remote URLs of the form `ssh://git@host:port/…` (needed for custom SSH ports) were refused as if the user name were a credential.
- GitLab adapter: the delay between 502/503/504 retries now grows with each attempt.
- Keyboard shortcut parser: input such as `__proto__` threw instead of being rejected.

