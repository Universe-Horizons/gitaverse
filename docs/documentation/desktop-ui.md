# Desktop app (`gitaverse`)

The Gitaverse desktop app: the `gitaverse` binary of the `gitaverse-desktop` crate, built on GPUI and GPUI Kit ([ADR-0004](../management/decisions/0004-rust-and-gpui.md), [ADR-0006](../management/decisions/0006-gpui-spike.md)). It implements the Claude Design prototype **"Gitaverse v2"** (project `97f8ccce-61cf-4b10-8519-d8f09ff7feca`, file `Gitaverse v2.dc.html`, imported 2026-10-23), which was built from the [UI prototype brief](ui-prototype-brief.md). It runs the headless core in the same process and calls it through the typed API client. The coding rules are in [rust-coding-standards.md §15](rust-coding-standards.md#15-ui-layer). It was ported in wave 6 of the [Rust port plan](../management/rust-port-plan.md#wave-6-gpui-app) from the Electron and React prototype, which was retired on 2026-10-27 ([History](#history-the-electron-prototype)).

> **Status:** the desktop app opens **real repositories** through the headless core: open a folder, use the recent list, drop a folder on the window, or pass a path on the command line. Everyday operations run in git: staging, commits, branches, stashes, fetch, pull, push, merge, rebase and undo. A few features are still demo-only (see [Real repositories](#real-repositories)). The prototype's in-memory demo repository (`gitaverse-demo`) is still one click away on the start screen.

## Run it

On Linux, GPUI needs the `libxkbcommon`, `libxkbcommon-x11` and `libwayland` development files (`sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev`). Without root, `cargo xtask syslibs` creates a local shim under `target/syslibs` that `.cargo/config.toml` already points at (rust-coding-standards.md §15.8). Windows and macOS need no extra packages.

```sh
cargo run -p gitaverse-desktop                         # start screen; the demo repository is one click away
cargo run -p gitaverse-desktop -- ~/code/my-repo       # open folders straight away (one tab each)
cargo run --release -p gitaverse-desktop -- .          # optimised build (much faster graph and diffs)
cargo build --release -p gitaverse-desktop --bin gitaverse   # → target/release/gitaverse

# checks
cargo test -p gitaverse-ui-model -p gitaverse-ui-repo -p gitaverse-ui-theme -p gitaverse-ui-graph \
  -p gitaverse-ui-panels -p gitaverse-ui-diff -p gitaverse-ui-overlays -p gitaverse-desktop \
  --all-features                                       # headless: no display needed
xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test   # first frame on a virtual display, exit 0
```

Command-line options: `--smoke-test` opens the window, waits for the first frame and quits (exit code 0 when a frame was drawn); `--dump-a11y <file>` writes GPUI's accessibility tree to `file` once an assistive technology has turned accessibility on (the AT-SPI job of [ADR-0006](../management/decisions/0006-gpui-spike.md) decision 5); other options are ignored. Recent and favourite repositories live in the core's app state, as in the Electron app.

Short form: `cargo desktop [<path>...]` is a cargo alias (`.cargo/config.toml`) for `cargo run -p gitaverse-desktop --bin gitaverse --`.

## Crates

| Crate | What it holds | Port of (retired `apps/desktop`) |
|---|---|---|
| `gitaverse-ui-model` | The view model: types, graph, diff, merge and rebase models, fuzzy finder, demo data, the store with every user action, the keyboard map, the `GitBridge` contract (no GPUI, no I/O) | `src/model`, `src/state`, `src/data/demo.ts`, `shared/bridge.ts` |
| `gitaverse-ui-repo` | The real-repository backend: `RepoService` over the in-process core and the "Universe" layout (no GPUI) | `electron/repo` (`service.ts`, `layout.ts`) and the bridge half of `electron/main.ts` |
| `gitaverse-ui-theme` | Dark, light and high-contrast themes from the design tokens, the embedded Geist fonts, the icons, shared widgets, text helpers for screen readers, and `StoreHandle` | `styles/tokens.css`, `styles/app.css`, `components/Icon.tsx`, `state/context.tsx` |
| `gitaverse-ui-graph` | The Universe canvas: lanes, stars, edges, tooltips, search, zoom, lane drag and drop; virtualised, one accessible row per visible commit | `components/graph` |
| `gitaverse-ui-panels` | Title bar and tabs, toolbar, status bar, operation banner, left panel, right panel | `components/{panels,TitleBar,Toolbar,StatusBar,RebaseBanner}` |
| `gitaverse-ui-diff` | Unified and split diff, word highlights, hunk and line staging, the 3-pane merge tool | `components/diff` |
| `gitaverse-ui-overlays` | Command palette, context and drop menus, start and loading screens, toasts, every dialog | `components/{overlays,modals}` |
| `gitaverse-desktop` | The `gitaverse` binary: window, tabs, keyboard dispatch, core lifecycle, folder picker, recent list, dropped folders, command-line paths, `--smoke-test`, `--dump-a11y` | `App.tsx`, `main.tsx` and the window half of `electron/main.ts` |

Only `gitaverse-ui-theme`, the four view crates and `gitaverse-desktop` depend on GPUI; the view model and the backend are tested without a window.

## What the app covers

| Area | In the UI |
|---|---|
| Window | Repository tabs (repo, loading and start kinds), profile switcher, toolbar with Undo/Redo, Fetch, Pull (with modes), Push, Branch, Stash, Pop and Terminal, the command-palette trigger, status bar with operation progress and Cancel, theme cycling |
| Graph ("Universe") | Time runs left → right with one lane per branch. Commits are stars sized by lines, files or uniformly. Edges glow. Hovering a commit highlights its ancestors and descendants and shows a tooltip. Also: search with a match count, Focus HEAD, hide/solo per lane, Ctrl+wheel zoom anchored on the pointer, drag to pan, a working-changes node, stash diamonds, tag/remote/branch pills, month ticks, and "Load older" |
| Lanes | Double-click to checkout. Drag a lane onto another for fast-forward, merge, rebase, interactive rebase or a PR. Right-click for the branch menu. Lanes also show a PR badge with CI status and a "1 conflict" badge |
| Left panel | Local branches in folders, remotes, pull requests, tags, stashes (pop and drop), worktrees and submodules, with a filter, collapsible sections and per-branch hide/solo |
| Right panel | Four modes. Commit details: SHA copy, signature, co-authors, churn star, parents, cherry-pick, revert, branch here, a "more" menu, and files as a list or tree. Working changes: stage and unstage, discard, partial state, and a commit form with a 72-column guide, amend (with a pushed-HEAD warning), skip hooks, signing, pre-commit hook running and failed states, and Commit & push. Conflict summary. Pull request #42: checks, reviewers, conversation and squash-merge |
| Diff | Unified and split views, word-level highlights, Stage/Unstage per hunk, Discard per hunk, line selection with "Stage lines", whitespace toggle, history and external-tool actions |
| Merge tool | Current, Base (optional) and Incoming panes with one checkbox per conflict, Take main/theirs, an output pane with conflict markers, and Mark resolved |
| Rebase | Banner with "Open merge tool", Skip, Abort and Continue. Continue stays disabled until the conflict is resolved |
| Dialogs | Confirm with an undo hint, interactive rebase (drag to reorder, P/R/S/F/E/D keys, result preview), force push with lease, push to a new upstream, reset soft/mixed/hard listing the commits that leave the branch, checkout with local changes (stash or bring along), create branch, keyboard shortcuts, clone (providers, shallow, single-branch, blobless, sparse, progress), create PR (target picker, conflict warning, draft) |
| Feedback | Toasts with Undo, errors that stay until closed and offer fix actions, at most four at a time |
| Themes | Dark (starfield), light and high contrast, all from the same tokens |

## Real repositories

### How a repository becomes the "Universe"

`gitaverse-ui-repo` (`layout.rs`, the port of `electron/repo/layout.ts`) turns the core's commits (`commits.search` over all refs, newest 600 first, then 1,000 more per "Load older"), refs and status into the view model:

- **Lanes.** Each branch claims its first-parent chain from its tip. Primary branches (`main`, `master`, `trunk`, `develop`, `dev`) claim first, so the trunk keeps its history whatever is checked out. Then come the checked-out branch, other local branches by recency (up to 16) and remote-only branches (up to 8).
- **Pills.** A branch whose tip another lane already owns appears as a pill on that commit.
- **The checked-out branch always has a lane,** because it carries the working-changes node. Detached HEAD gets its own lane too.
- **Merged work.** Commits that no branch reaches by first parents belong to branches that were merged and then deleted. They are folded into the merge commit that brought them in (`gitaverse_ui_model::fold`, once per snapshot in the layout): they leave the graph and the columns close up, so no gap remains. The merge shows a chip with the branch name recovered from its message, the number of commits and, once known, the lines the merge changed, for example `feature/x · 3 commits · +120 −14`. The name is read from the messages git and the hosting services write: `Merge branch 'X'` (with ` into Y`, ` of <url>` or GitLab's ` into 'Y'`), `Merge remote-tracking branch 'origin/X'`, GitHub's `Merge pull request #N from owner/X` (shown `#N X`) and Bitbucket's `Merged in X (pull request #N)`; other messages show "merged branch". A branch merged into another deleted branch goes with it into the outer merge. Only deleted branches fold: live branches keep their lanes, and a squash merge has no merge commit to fold into. History no merge commit reaches (kept by a tag or a stash) stays on a lane named "deleted branch".
- **Show merged work** (command palette, saved as the `ui.showMergedWork` setting, off by default) brings the rows back: up to four, each named after the branches on it (`feature/a, fix/b +2`). Their lane menu offers to fold them again.
- **Colours** are stable per branch name. Trunk branches have fixed colours.
- **A ref or HEAD change reloads the whole snapshot** (refs, status, undo journal and the loaded commits); it is not loaded incrementally. Measured on 2026-10-30 (release build, a commit, two checkouts, a branch, an amend and a reset per run): 10 to 12 git processes per change; the history's `git log --date-order` took 5 to 29 ms at 1,000 commits, about 95 ms at 100,000 and 1.17 s at 1,000,000 (about 95% of that refresh's git time). An incremental `git log --date-order <new tips> ^<old tips>` costs the same (60 ms against 60 ms at 100k, 1.19 s against 1.17 s at 1M): git's ordered walk first explores down to the oldest tip, an old tag included, whatever is excluded. Only an unordered walk (under 10 ms) with the commits ordered and spliced in the app would save time, and only at the 1M scale, so it was not built.
- **Excluded commits.** Stash commits (`refs/stash` and its index and untracked commits) are not history; stashes appear as markers on their base commit.
- **Star sizes** (lines changed) load in the background for the newest 400 commits. Until then, stars have a neutral size.

### Connected

| Area | What works on real repositories |
|---|---|
| Opening | Folder picker (Ctrl+O), recent and favourite repositories, drag a folder onto the window, paths on the command line, one tab per repository (opening it again switches to its tab), closing a tab closes the session. While a folder opens, the start screen shows "Opening <folder>…" with a progress bar (the status bar when a repository tab is shown); one open runs at a time |
| Live updates | The core's watcher reports changes on disk (directories git ignores, such as `target/`, are not watched); the active tab loads a change at once (or right after the load or operation running, never dropping it), a file saved in an editor reloads only the working copy (the graph, its lanes and a commit's diff stay as they are), each operation loads its snapshot once, and background tabs refresh when shown. Coming back to the window checks for changes the watcher missed (and every 60 s while it has focus); when watching is degraded (the system's watch limit, too many untracked files) the status bar says so and the check runs every 5 s |
| Graph and panels | Branch lanes, merged work folded into its merge commits (or on named rows), remote-only lanes, tags, `origin` markers, stash markers, ahead/behind, lineage highlighting, search over the loaded commits, Load older. The left panel lists local branches in folders, remotes and their branches, tags and stashes |
| Commit details | Body, files, lines changed, co-authors and a verified signature, loaded when a commit is selected. A merge with folded work (its chip, or Enter on the selected merge) lists the folded commits; each opens with its details and diff while the graph keeps its merge selected. A jump to a folded commit (search, a parent link, Undo, the keyboard) lands on its merge with that commit highlighted in the list, and the commit search finds folded commits through their merge |
| Diffs | Unstaged (working copy vs index), staged (index vs HEAD), per commit (vs first parent). Untracked text files show as all-added |
| Staging | Stage or unstage files, all files, hunks and selected lines; discard files and hunks (with confirmation) |
| Commit | Summary and description, amend, skip hooks, commit & push. Hook failures show git's message |
| Undo / Redo | The core's undo journal; the toolbar shows its entries |
| Remotes | Fetch (all remotes, prune), pull (fast-forward if possible, fast-forward only, rebase; autostash), push, push to a new upstream on a chosen remote, force push with lease. A rejected push offers Pull or Force push |
| Credentials | git's user-name, password, passphrase and host-key prompts open a dialog. The answer goes back to git, and can be remembered for the session |
| Branches | Checkout (double-click a lane or a branch; a remote-only branch creates its tracking branch). With local changes, stash them or bring them along (autostash). Detached checkout of a commit, create a branch at any commit, delete a branch |
| History | Merge into the checked-out branch, rebase the checked-out branch, cherry-pick, revert, reset (soft, mixed, hard) |
| In progress | A banner for merge, rebase, cherry-pick and revert, with the conflicted-file count, Continue (enabled once no file is conflicted), Skip and Abort |
| Stashes | Stash all (including untracked files), pop, drop |
| Terminal | Opens the platform terminal in the repository folder |

### Not connected yet

These are demo-only in the Rust app as they were in the Electron prototype; the core has them all. When one of these is used on a real repository, the app says so instead of pretending:

- clone and init;
- interactive rebase;
- dropping or rewording a commit;
- creating tags;
- pull requests and hosting accounts;
- restoring a file from a commit;
- file history;
- worktree and submodule panels;
- the 3-pane merge tool for real conflicts (resolve in an editor, then stage).

## Tests

Every crate's tests run in the workspace `cargo test`, without a display: unit tests of the view model and the layout, the backend over real git in an isolated environment, and GPUI's headless `TestAppContext` view and whole-window tests on the demo and on real repositories. At the wave 6 audit there were 525 of them (172 `ui-model`, 42 `ui-repo`, 41 `ui-theme`, 48 `ui-graph`, 79 `ui-panels`, 43 `ui-diff`, 58 `ui-overlays`, 42 `desktop`; the breakdown is in [rust-port-plan.md, Wave 6 status](../management/rust-port-plan.md#wave-6-status)). The smoke run (`xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test`) opens the real window and draws one frame; it is a step of the local gate ([ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate)). `cargo xtask check-a11y` checks the accessibility trees of the built app ([accessibility.md](accessibility.md)). Coverage gates: 90% lines for `ui-model` and `ui-repo`, 70% for the GPUI crates.

## Package

[ADR-0006](../management/decisions/0006-gpui-spike.md) decision 3: cargo-packager 0.11, run as a tool (not a dependency) with the metadata in `crates/gitaverse-desktop/Cargo.toml`:

```sh
cargo install cargo-packager --version ^0.11 --locked
cargo packager --release -p gitaverse-desktop          # → target/packages
```

Each platform builds its own formats: deb, AppImage and pacman on Linux, NSIS and WiX (MSI) on Windows, `.app` and dmg on macOS. rpm comes from `cargo-generate-rpm` and Flatpak from its own manifest. The Linux packages, the release profile (thin LTO, strip) and the app icons are set up and described in [packaging.md](packaging.md). Not set up yet: signing, the Windows and macOS packages (untested while the project concentrates on Linux) and the updater (decision 4).

## Next steps

1. **Connect the rest.** Clone and init, interactive rebase, reword and drop, tags, the merge tool for real conflicts, restore and file history, worktrees and submodules, hosting accounts and pull requests. All of these exist in the core already.
2. **Release packaging.** Package signing (a project OpenPGP key), a Flathub manifest built from source, and the updater of ADR-0006 decision 4 (`gitaverse-updater`). The Linux packages, the release profile and the icons are done ([packaging.md](packaging.md)).
3. **Accessibility gate.** The Orca pass of the screen-reader checklist ([accessibility.md](accessibility.md#the-screen-reader-pass)) by a person before any release; NVDA, Narrator and VoiceOver come with Windows and macOS.
4. **Memory budget.** Met with the release profile: 239 MB PSS with the 100,000-commit repository open on a quiet machine (budget 250 MB) (`cargo xtask measure-memory`). The GL-enumeration fix of ADR-0006 decision 6 goes upstream to GPUI.
5. **Windows and macOS.** Not built or tested while the project concentrates on Linux (since 2026-10-28); the code stays. The removed CI jobs went green once ([ci-cd.md](../infrastructure/ci-cd.md#when-ci-comes-back)).

## History: the Electron prototype

Until 2026-10-27 the desktop app was an Electron window with a React renderer in `apps/desktop`, running the TypeScript core in Electron's main process (`npm run desktop:dev` for the renderer in a browser, `npm run desktop:start` for the window). It was the first implementation of the "Gitaverse v2" design and the reference the Rust app was ported against: the Rust app reached feature parity with it on the demo and on real repositories, and every row of the eight crates' `PARITY.md` files, which map its test files, is Ported. The prototype was then deleted together with the TypeScript core; its source is in the git history (for example `git show 6d2587e:apps/desktop/src/App.tsx`).

### How the Rust app differs from the Electron prototype

Feature by feature the Rust app does what the tables above say, on the demo and on real repositories; the features listed under [Not connected yet](#not-connected-yet) are demo-only in both. The differences:

- **No Electron, no IPC.** The core runs in the same process, on GPUI's background executor, and the window calls it through the typed API client; there is no preload, sandbox or CSP. The core starts with the app instead of on the first request, and quitting waits at most 5 s for it to shut down. Closing the last window quits on every platform, macOS included.
- **Cancellation.** Superseded diff, details and churn loads are cancelled, and closing a tab cancels its work (TS let them finish and dropped the result).
- **Graph.** Painted by one custom GPUI element that draws only what is on screen (TS rendered every commit as DOM), so long histories stay smooth. Lane nebulae are not drawn, which matches what the prototype actually showed (its SVG filter region was empty). A star's glow is a soft disc where CSS drew a faint ring.
- **Accessibility.** AccessKit instead of ARIA: interactive elements have roles and names, and static text (commit details, the status bar, section headings, dialog bodies) is exposed through the theme's text helpers. The graph is a list with one item per visible commit; commits outside the viewport have no node.
- **Keyboard.** Keys reach the window wherever focus is, as in TS. Ctrl+Alt+F focuses the left panel's filter. While the start or loading screen is shown, nothing behind it takes focus, so Tab goes straight from the title bar into the screen.
- **Drops.** Folders can be dropped anywhere, including on the start screen and over dialogs.
- **Icons and fonts.** The about 70 Material Symbols glyphs the app uses are embedded as SVGs (no 5.4 MB icon font); Geist and Geist Mono are embedded in the binary.
- **Dates.** Real repositories use the local time zone from `TZ` or `/etc/localtime`; Windows shows UTC until a Windows time-zone source is added.

Each crate's `PARITY.md` lists its deviations in full.

### Stack

| Concern | Choice |
|---|---|
| Shell | Electron (hardened window: `contextIsolation`, `sandbox`, no Node in the renderer, external links open in the browser, navigation blocked). The main process runs the headless core (`createCore()`), bundled by esbuild from the workspace sources |
| Bridge | `shared/bridge.ts` is the typed contract. The sandboxed preload exposes it as `window.gitaverse` over IPC; the main process accepts calls only from its own window and from a fixed list of methods. The core's own schemas validate every parameter again |
| Renderer | React 19 and TypeScript (strict, same compiler flags as the core), bundled by Vite 6 |
| State | One `AppStore` read through `useSyncExternalStore`; no state library |
| Styling | Plain CSS: theme tokens in `styles/tokens.css` (dark, light, high contrast) and component classes in `styles/app.css` |
| Fonts and icons | Geist, Geist Mono and Material Symbols Rounded, bundled from npm (no network at runtime) |
| Security | A strict CSP is injected into production builds only, because dev mode needs Vite's inline React-refresh script |
| Tests | Vitest with jsdom and Testing Library; a manual clock makes simulated operations deterministic |
| Lint | Its own flat config: typescript-eslint strict type-checked plus React Hooks (React Compiler rules). The root config ignores `apps/**`, because the core's Node-only rules (no timers, no DOM) do not apply to a renderer |

### Layout of the code

```
apps/desktop/
  shared/bridge.ts          renderer ↔ main contract: RepoSnapshot, RepoOp, GitBridge, channels
  electron/
    main.ts                 window, core lifecycle, IPC handlers, folder picker, terminal, events
    preload.ts              window.gitaverse (contextBridge), dropped-file paths (webUtils)
    build.mjs               esbuild bundle of main (ESM) and preload (CommonJS)
    repo/layout.ts          pure: core DTOs → "Universe" snapshot (branch lanes, merged rows, files)
    repo/service.ts         RepoService: open, snapshot, details, churn, diffs, operations
  src/
    main.tsx                entry: fonts, styles, <StoreProvider><App/>
    App.tsx                 window grid, theme, global keyboard, overlays
    data/demo.ts            demo repository from the prototype (commits, lanes, diffs, PR #42, merge conflict)
    model/                  pure logic, fully unit-tested
      graph.ts              geometry, star size and class, visible lanes, lineage, edge paths, month ticks
      fuzzy.ts              command-palette matcher
      rebase.ts             interactive-rebase plan (squash/fixup/drop), replaying a lane
      diff.ts               word-level highlights, split-view rows
      merge.ts              3-pane merge output and conflict markers
    state/
      store.ts              AppStore: per-tab state, every user action (demo simulation or the core via the bridge)
      bridge.ts             window.gitaverse when running in Electron
      keyboard.ts           global shortcuts (palette, H/J/K/L, S/U, Ctrl+Enter, interactive-rebase keys)
      clock.ts              injectable time and timers
    components/             TitleBar, Toolbar, RebaseBanner, StatusBar,
                            graph/Universe, diff/DiffView, diff/MergeTool,
                            panels/LeftPanel, panels/RightPanel,
                            overlays/(CommandPalette, Menus, Screens, Toasts), modals/Modals
```

### How the Electron prototype differed from the prototype file

These were deliberate, and the Rust app keeps their intent (accessible roles and names, bundled fonts and icons, contrast, scrolling, shortcuts):

- **Accessibility.** Clickable elements are real `<button>`s, or have a role and keyboard handling. Tabs, menus, dialogs, the tree, toasts (live region) and the palette (combobox and listbox) have ARIA roles and labels.
- **Offline.** Fonts and icons are bundled instead of loaded from Google Fonts.
- **Contrast.** The Reset button keeps the theme's ink colour, where the prototype forced white text. Forced white was unreadable on the yellow accent of the high-contrast theme.
- **Scrolling.** When a selection or a rebase moves the view, it also scrolls the target lane into view vertically. The prototype only scrolled horizontally.
- **Shortcuts.** Ctrl+T and Ctrl+1–9 work, as the shortcut sheet promises.
- **React keys.** Month ticks get unique keys, because rebased commits keep their dates and a month can appear twice.

### Tests

There are 204 tests in `apps/desktop`, which ran in the root `npm test` and `npm run test:int`; the `PARITY.md` files of the eight UI crates map them to their Rust tests.

- **`desktop` (183, jsdom):**
  - the model (33);
  - the demo store (58), covering every action, its undo, and the simulated operations driven by a manual clock;
  - keyboard handling (15);
  - the store with real repositories through a fake bridge (39);
  - 29 whole-window tests on the demo and 9 on real repositories through the fake bridge.
- **`desktop-main` (14, node):** the snapshot layout (lanes, trunk ownership, stable colours, merged rows, pills, stash commits, detached and unborn HEAD, caps).
- **`desktop:int` (7, node):** `RepoService` against the real core and real git in an isolated environment:
  - open a repository;
  - refuse a non-repository;
  - stage and commit;
  - undo and redo;
  - commit details, line counts and diffs (including untracked files);
  - branches, stash and pop;
  - errors;
  - a conflicting merge, then abort.

The built app was also driven on real repositories through Chromium's DevTools protocol: stage, commit, push to a remote, undo, stash, and checkout with conflicting local changes. The results were checked with plain git.
