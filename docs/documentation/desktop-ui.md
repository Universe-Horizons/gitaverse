# Desktop UI (`apps/desktop`)

The Electron window and React renderer. It implements the Claude Design prototype **"Git-Averse v2"** (project `97f8ccce-61cf-4b10-8519-d8f09ff7feca`, file `Git-Averse v2.dc.html`, imported 2026-10-23). The prototype was built from the [UI prototype brief](ui-prototype-brief.md).

> **Status:** the UI is complete for the prototype's scope, but it runs on the prototype's **in-memory demo repository** (`git-averse-demo`). It is **not yet connected** to the headless core. Git operations change the in-memory model, and long operations (fetch, push, clone) show simulated progress. Connecting the core is the next step (see [Next steps](#next-steps)).

## Run it

```sh
npm run desktop:dev     # Vite dev server on http://localhost:5173 (browser, hot reload)
npm run desktop:start   # build, then open the Electron window
npm run desktop:build   # renderer → apps/desktop/dist, main process → apps/desktop/dist-electron
npm test                # includes the desktop project (jsdom)
```

On Linux, Electron's sandbox needs `chrome-sandbox` to be owned by root with mode 4755. Packaging will set this; for a quick local run, `electron --no-sandbox .` works.

## Stack

| Concern | Choice |
|---|---|
| Shell | Electron (hardened window: `contextIsolation`, `sandbox`, no Node in the renderer, external links open in the browser, navigation blocked) |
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
  electron/main.ts          Electron main process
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
      store.ts              AppStore: every user action, undo/redo snapshots, toasts, simulated operations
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

## Differences from the prototype file

These are deliberate:

- **Accessibility.** Clickable elements are real `<button>`s, or have a role and keyboard handling. Tabs, menus, dialogs, the tree, toasts (live region) and the palette (combobox and listbox) have ARIA roles and labels.
- **Offline.** Fonts and icons are bundled instead of loaded from Google Fonts.
- **Contrast.** The Reset button keeps the theme's ink colour, where the prototype forced white text. Forced white was unreadable on the yellow accent of the high-contrast theme.
- **Scrolling.** When a selection or a rebase moves the view, it also scrolls the target lane into view vertically. The prototype only scrolled horizontally.
- **Shortcuts.** Ctrl+T and Ctrl+1–9 work, as the shortcut sheet promises.
- **React keys.** Month ticks get unique keys, because rebased commits keep their dates and a month can appear twice.

## Tests

There are 135 tests in `apps/desktop`:

- the model (33);
- the store (58), covering every action, its undo, and the simulated operations driven by a manual clock;
- keyboard handling (15);
- 29 integration tests that render the whole window and drive it like a user. They cover staging and committing through the hook failure, push rejected then force push with lease, the conflicted rebase from start to Continue, Abort, interactive rebase, reset, drag-and-drop between lanes, the palette, dialogs, panels and themes.

Line coverage is about 94 % overall, with 100 % for `model/` and `keyboard.ts`. The tests run in the root `npm test`.

## Next steps

1. **Connect the core.** Add a preload bridge that exposes the typed `HostMethods` client from `@git-averse/host-node` over a `MessagePort` (the transport already exists and is tested). Then replace `data/demo.ts` and the simulated operations in `AppStore` with queries and commands. The store's action names already match the core's operations. The prototype's per-action history becomes the core's undo journal.
2. **Virtualise the graph.** The demo has 27 commits. Real repositories need the core's columnar graph store with windowed rendering (canvas or virtualised DOM), keeping the "Universe" look.
3. **Package the app.** electron-builder for Windows, macOS and Linux, with code signing and the sandbox helper.
4. **Subset the icon font.** Material Symbols is 5.4 MB as shipped. Only about 70 glyphs are used.
