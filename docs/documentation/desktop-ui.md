# Desktop UI (`apps/desktop`)

The Electron window and React renderer. It implements the Claude Design prototype **"Git-Averse v2"** (project `97f8ccce-61cf-4b10-8519-d8f09ff7feca`, file `Git-Averse v2.dc.html`, imported 2026-10-23). The prototype was built from the [UI prototype brief](ui-prototype-brief.md).

> **Status:** the desktop app opens **real repositories** through the headless core: open a folder, use the recent list, drop a folder on the window, or pass a path on the command line. Everyday operations run in git: staging, commits, branches, stashes, fetch, pull, push, merge, rebase and undo. A few features are still demo-only (see [Real repositories](#real-repositories)). The prototype's in-memory demo repository (`git-averse-demo`) is still one click away on the start screen, and it is what a plain browser shows.

## Run it

```sh
npm run desktop:dev     # Vite dev server on http://localhost:5173 (browser, hot reload)
npm run desktop:start   # build, then open the Electron window (start screen)
npm run desktop:build   # renderer → apps/desktop/dist; main + preload (esbuild) → apps/desktop/dist-electron
npm test                # includes the renderer (jsdom) and main-process unit tests
npm run test:int        # includes the main process against the real core and real git

# open a repository straight away (after a build):
cd apps/desktop && npx electron . ~/code/my-repo
```

In the browser (`desktop:dev` without Electron) there is no file-system access, so only the demo repository is available.

On Linux, Electron's sandbox needs `chrome-sandbox` to be owned by root with mode 4755. Packaging will set this; for a quick local run, `electron --no-sandbox .` works.

## Stack

| Concern | Choice |
|---|---|
| Shell | Electron (hardened window: `contextIsolation`, `sandbox`, no Node in the renderer, external links open in the browser, navigation blocked). The main process runs the headless core (`createCore()`), bundled by esbuild from the workspace sources |
| Bridge | `shared/bridge.ts` is the typed contract. The sandboxed preload exposes it as `window.gitAverse` over IPC; the main process accepts calls only from its own window and from a fixed list of methods. The core's own schemas validate every parameter again |
| Renderer | React 19 and TypeScript (strict, same compiler flags as the core), bundled by Vite 6 |
| State | One `AppStore` read through `useSyncExternalStore`; no state library |
| Styling | Plain CSS: theme tokens in `styles/tokens.css` (dark, light, high contrast) and component classes in `styles/app.css` |
| Fonts and icons | Geist, Geist Mono and Material Symbols Rounded, bundled from npm (no network at runtime) |
| Security | A strict CSP is injected into production builds only, because dev mode needs Vite's inline React-refresh script |
| Tests | Vitest with jsdom and Testing Library; a manual clock makes simulated operations deterministic |
| Lint | Its own flat config: typescript-eslint strict type-checked plus React Hooks (React Compiler rules). The root config ignores `apps/**`, because the core's Node-only rules (no timers, no DOM) do not apply to a renderer |

## Layout of the code

```
apps/desktop/
  shared/bridge.ts          renderer ↔ main contract: RepoSnapshot, RepoOp, GitBridge, channels
  electron/
    main.ts                 window, core lifecycle, IPC handlers, folder picker, terminal, events
    preload.ts              window.gitAverse (contextBridge), dropped-file paths (webUtils)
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
      bridge.ts             window.gitAverse when running in Electron
      keyboard.ts           global shortcuts (palette, H/J/K/L, S/U, Ctrl+Enter, interactive-rebase keys)
      clock.ts              injectable time and timers
    components/             TitleBar, Toolbar, RebaseBanner, StatusBar,
                            graph/Universe, diff/DiffView, diff/MergeTool,
                            panels/LeftPanel, panels/RightPanel,
                            overlays/(CommandPalette, Menus, Screens, Toasts), modals/Modals
```

## What the prototype covers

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

`electron/repo/layout.ts` turns the core's commits (`commits.search` over all refs, newest 600 first, then 1,000 more per "Load older"), refs and status into the view model:

- **Lanes.** Each branch claims its first-parent chain from its tip. Primary branches (`main`, `master`, `trunk`, `develop`, `dev`) claim first, so the trunk keeps its history whatever is checked out. Then come the checked-out branch, other local branches by recency (up to 16) and remote-only branches (up to 8).
- **Pills.** A branch whose tip another lane already owns appears as a pill on that commit.
- **The checked-out branch always has a lane,** because it carries the working-changes node. Detached HEAD gets its own lane too.
- **Merged branches.** Commits that no branch reaches by first parents (merged branches that were deleted) are packed into up to four "merged branches" rows.
- **Colours** are stable per branch name. Trunk branches have fixed colours.
- **Excluded commits.** Stash commits (`refs/stash` and its index and untracked commits) are not history; stashes appear as markers on their base commit.
- **Star sizes** (lines changed) load in the background for the newest 400 commits. Until then, stars have a neutral size.

### Connected

| Area | What works on real repositories |
|---|---|
| Opening | Folder picker (Ctrl+O), recent and favourite repositories, drag a folder onto the window, paths on the command line, one tab per repository (opening it again switches to its tab), closing a tab closes the session |
| Live updates | The core's watcher reports changes on disk; the active tab refreshes once per burst, and background tabs refresh when shown |
| Graph and panels | Branch lanes, merged rows, remote-only lanes, tags, `origin` markers, stash markers, ahead/behind, lineage highlighting, search over the loaded commits, Load older. The left panel lists local branches in folders, remotes and their branches, tags and stashes |
| Commit details | Body, files, lines changed, co-authors and a verified signature, loaded when a commit is selected |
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

When one of these is used on a real repository, the app says so instead of pretending:

- clone and init;
- interactive rebase;
- dropping or rewording a commit;
- creating tags;
- pull requests and hosting accounts;
- restoring a file from a commit;
- file history;
- worktree and submodule panels;
- the 3-pane merge tool for real conflicts (resolve in an editor, then stage).

## Differences from the prototype file

These are deliberate:

- **Accessibility.** Clickable elements are real `<button>`s, or have a role and keyboard handling. Tabs, menus, dialogs, the tree, toasts (live region) and the palette (combobox and listbox) have ARIA roles and labels.
- **Offline.** Fonts and icons are bundled instead of loaded from Google Fonts.
- **Contrast.** The Reset button keeps the theme's ink colour, where the prototype forced white text. Forced white was unreadable on the yellow accent of the high-contrast theme.
- **Scrolling.** When a selection or a rebase moves the view, it also scrolls the target lane into view vertically. The prototype only scrolled horizontally.
- **Shortcuts.** Ctrl+T and Ctrl+1–9 work, as the shortcut sheet promises.
- **React keys.** Month ticks get unique keys, because rebased commits keep their dates and a month can appear twice.

## Tests

There are 204 tests in `apps/desktop`, all of which run in the root `npm test` / `npm run test:int`.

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

## Next steps

1. **Connect the rest.** Clone and init, interactive rebase, reword and drop, tags, the merge tool for real conflicts, restore and file history, worktrees and submodules, hosting accounts and pull requests. All of these exist in the core already.
2. **Virtualise the graph.** Real repositories load 600 commits at a time, each rendered as DOM. Very long histories need windowed rendering (canvas or virtualised DOM) on the core's columnar graph store, keeping the "Universe" look.
3. **Move the core off the main process.** It runs in Electron's main process today. A utility process (the MessagePort transport already exists) keeps the window responsive during heavy work.
4. **Package the app.** electron-builder for Windows, macOS and Linux, with code signing and the sandbox helper. Today the main bundle loads third-party packages (including native ones) from `node_modules`.
5. **Subset the icon font.** Material Symbols is 5.4 MB as shipped. Only about 70 glyphs are used.
