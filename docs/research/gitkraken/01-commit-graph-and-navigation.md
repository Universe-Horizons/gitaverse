# Commit graph & repository navigation

What GitKraken Desktop offers for viewing history and moving around repositories (graph, panels, diffs, history/blame, search, repo/tab/workspace management, large-repo options), and how Git-Averse could build each one.

> Researched 2026-10-20 against GitKraken Desktop 12.6.x docs and release notes (12.0–12.6, Apr–Sep 2026), plus the 9.x–11.x archives.

## Summary

- **Layout:** GitKraken Desktop has three panes: the **Left Panel** (refs), the **Commit Graph** (centre) and the **Commit Panel** (right, showing details or WIP). A toolbar sits on top, a status bar at the bottom, and each open repository gets its own **tab**.
- **Graph basics:**
  - One row per commit, newest at the top, with branch lanes.
  - A **WIP node** for uncommitted changes. Since 12.3, there is one WIP node per worktree.
  - Stash nodes.
  - Columns: Branch/Tag, Graph and Message by default. Author, Date/Time and SHA are optional and can be reordered. Column layout is saved per repository.
- **Focus features:**
  - Hover-highlighting of a branch's commits.
  - "Ghost branch" labels.
  - Hide and Solo on refs.
  - Pin a branch to the left (11.10).
  - **Smart Branch Visibility**, an automatic focus on HEAD, its target branch and their upstreams (11.10).
  - An author/team filter.
- **Diffs:**
  - The viewer is Monaco-based, with Hunk, Inline and Split modes.
  - It has word diff, syntax highlighting, word wrap (11.9), whitespace options, encoding selection and a Markdown preview (11.7).
  - You can revert individual hunks (11.2).
  - Selecting a range of commits shows their combined diff, optionally including WIP (refined in 12.6).
- **History and blame:** File History and Blame share one view, a commit list on the left and the file with blame on the right. You open it from a diff, from a file's context menu, or with Ctrl/Cmd+Shift+H.
- **Repositories:**
  - Open, Clone (shallow clone in 11.8/11.9, sparse checkout in 11.10) and Init (with .gitignore and license templates).
  - A Repository Management tab with groups and favourites.
  - Local and Cloud **Workspaces** for actions across several repos.
  - Worktrees (10.5+), heavily expanded in 12.x for AI-agent workflows.
- **Paywall:** On the Free tier, the advanced graph features (hide/solo), File History and Blame, and Worktrees work **only on local repos and public remotes**. Private remotes require Pro or higher. Git-Averse can offer all of this free.
- **Main community pain points:**
  - Performance on repos with many refs, very long histories or LFS.
  - Electron memory use.
  - Paywalled basics.

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Commit graph (lanes) | Visual DAG with coloured branch lanes, merge lines, newest commit on top | Free | P0 | The core of the product; must stay fast at 100k+ commits |
| WIP node | Synthetic top row for working-directory changes; click it to stage | Free | P0 | 12.3: one WIP node per worktree with changes |
| Stash nodes in graph | Stashes drawn as nodes off their base commit | Free | P1 | Can be hidden in bulk |
| Graph columns | Branch/Tag, Graph, Message by default; Author, Date/Time, SHA optional; reorder, resize, show/hide | Free | P0 | Layout saved per repo; drag-reorder since 9.9 |
| Compact graph column | Narrower graph lanes | Free | P2 | Added with the new graph in 9.9 |
| Avatars / initials | Gravatar or provider avatars on nodes, with initials as a fallback | Free | P1 | Privacy option: use initials and generic remote icons |
| Ref labels and grouping | Branch, tag and remote pills in the Branch/Tag column, with PR and worktree icons | Free | P0 | PR icon only when remotes match (10.4) |
| Branch hover highlight | Hovering a ref highlights its commits and dims the rest | Free | P1 | Toggle in UI Customization (9.0) |
| Ghost branch | Hovering or selecting a commit shows its nearest containing branch; double-click checks it out | Free | P2 | 9.0 |
| Hide refs | Hide branches, tags, remotes or stashes from the graph (view-only) | Free on local/public repos; Pro+ on private | P0 | Bulk Hide All / Show All from section headers (11.1) |
| Solo refs | Show only the soloed refs; others are hidden until unsoloed | Free on local/public repos; Pro+ on private | P0 | Orange icon; a whole remote can be soloed |
| Pin branch left | Keep one branch in the leftmost lane | Unknown (likely same as Solo) | P2 | 11.10; 12.3 adds a pin icon in the header that jumps to it |
| Smart Branch Visibility | Automatic filter to HEAD, its target and their upstreams | Unknown (likely Pro on private) | P1 | 11.10, gear menu |
| Author/team filter | Filter the graph by author or team from the Author column | Free (teams need an org) | P1 | Emails grouped and matched case-insensitively (10.3/10.4) |
| Dim merge commits | Visually de-emphasise merges | Free | P3 | Listed on the features page |
| Commit search | Ctrl/Cmd+F searches by message, SHA or author; results update live and are highlighted | Free | P0 | Only searches loaded commits; Esc closes it (10.5); UTF-8 support (10.1) |
| Command Palette | Ctrl/Cmd+P for actions, repo open and search | Free | P1 | Ctrl/Cmd+Shift+O opens a repo |
| Keyboard graph navigation | J/K/H/L or arrows; Shift moves within a branch; Ctrl+Home/End | Free | P0 | Ctrl+Home selects the WIP or conflict first (11.6) |
| Commit Panel (details) | Selected commit's message, author and co-authors, and file list with status icons | Free | P0 | Clicking the selected commit again hides the panel (10.3) |
| Multi-select commits | Shift or Ctrl-click a range for a combined diff or batch cherry-pick | Free | P1 | Combined diff can include WIP (12.6); multi cherry-pick (10.8) |
| Restore file(s) from commit | Copy a file's version at a commit into the working tree, staged | Free | P2 | Multiple files supported (11.10) |
| Diff viewer: Hunk/Inline/Split | Three diff modes with a toggle | Free | P0 | Monaco-based; also for UTF-16 files (12.3) |
| Word diff and syntax highlighting | Highlighting of changes within a line, plus language syntax colouring | Free | P1 | |
| Diff whitespace and encoding | Ignore whitespace; choose file encoding | Free | P1 | Encoding selection since 9.1; CRLF fixes in 12.2 and 12.4 |
| Word wrap | Toggle in diff, file view, file history and merge views | Free | P2 | 11.9 |
| File view and Markdown preview | Full file at a commit, with blame and a Code/Preview toggle for Markdown | Free | P2 | 11.7 |
| Revert/discard hunk | Revert a hunk from a commit diff; discard a hunk in WIP | Free | P1 | 11.2 / 11.7 |
| Diff minimap and change navigation | File minimap with next/previous change arrows | Free | P2 | Applies to the diff view only; no graph minimap documented in Desktop |
| External diff tool | Launch Beyond Compare, Kaleidoscope, P4Merge and others (Ctrl/Cmd+D) | Free | P2 | Or use git config difftool |
| Image diff | Shows images in commit diffs | Free | P2 | Extensionless images detected (12.1.2) |
| File History | Commit list for one file, with a diff per commit | Free on local/public repos; Pro+ on private | P0 | Follows renames (fix in 12.4.1); Ctrl/Cmd+Shift+H opens a file search |
| Blame | Per-line or per-hunk author colouring in File View | Free on local/public repos; Pro+ on private | P0 | Shares the File History view |
| Repo tabs | Multiple repos open in tabs; drag to reorder; alias; Ctrl+1–9, Ctrl+Tab | Free | P0 | Saved per profile; worktrees of one repo grouped (12.4.1) |
| New Tab page | Recent and favourite repos, search, Open/Clone/Init | Free | P1 | Revamped in 11.2.1; Ctrl+Alt+F focuses search (12.4) |
| Open repo | Browse dialog, Ctrl/Cmd+O, `gitkraken <path>` command line | Free | P0 | 11.3 changed shortcuts |
| Clone | URL or integration repo picker; shallow (depth, since date, branch, custom flags); sparse; blobless | Free (private remotes need Pro) | P0 | Shallow 11.8/11.9; sparse 11.10 |
| Init | Create a repo with optional .gitignore template, license and README | Free | P1 | Can also reinitialise a repo |
| Repository Management tab | Overview of repos, favourites and groups (colour, reorder, hide) | Free | P1 | 10.1/10.2 group features; 12.0 resizable columns |
| Local Workspaces | Group local repos (manual list, folder sync, .code-workspace); fetch, pull or open many at once | Free | P2 | Multi-repo pull/fetch |
| Cloud Workspaces | Shareable workspaces tied to a hosting provider, with Launchpad and Insights | Pro+ | P3 | Not available on-premise |
| Left Panel: Local / Remote | Branch trees (folders by `/`), with ahead/behind and context actions | Free | P0 | Filter bar (Ctrl/Cmd+Alt+F); remote search with `origin/x` (12.4.1) |
| Left Panel: Tags | Lightweight and annotated tags; hover shows the annotation | Free | P0 | Checkout a tag's commit (11.6); hide/show all |
| Left Panel: Stashes | List, apply, pop and drop stashes | Free | P0 | Faster stash loading in 11.5 |
| Left Panel: Pull Requests | PRs from connected providers | Free on public repos; Pro+ on private | P2 | Integration-dependent |
| Left Panel: Issues / Teams | Issues (Jira, GitHub, GitLab, Trello) and team activity | Free/Pro (integration) | P3 | Probably out of MVP scope |
| Left Panel: Worktrees | Create, open (also in a new tab), lock and remove worktrees; WIP and ahead/behind | Free on public repos; Pro+ on private | P1 | 10.5+; inherits hide/solo settings (12.1) |
| Left Panel: Submodules | List and open submodules | Free | P2 | Alphabetised (11.6) |
| Agent Sessions view | Worktree cards organised around AI-agent sessions | Unknown | P3 | 12.0; GitKraken's 2026 direction |
| Undo / Redo | Toolbar undo of the last Git action | Free | P1 | Ctrl/Cmd+Z / Y |
| Zoom and fullscreen | Zoom presets from 100% to 200%, F11 for fullscreen | Free | P2 | Status bar selector |
| Large repo: commit limit and lazy load | Initial Commits in Graph (default 2000, minimum 500), Lazy Load, Show All | Free | P0 | Search covers only loaded commits |
| Large repo: maintenance | "Perform Repo Maintenance" (`git maintenance run`), auto-fetch interval 0–60 min | Free | P2 | 10.4 |
| Git executable backend | Switch from NodeGit to the system git binary | Free | n/a (architecture) | 11.5: big speedups only with the git binary |

### Commit graph

- **Rendering:**
  - Rows are commits and columns are lanes. You read history bottom to top and right to left.
  - The legend has five elements: commit, merge commit, WIP, branch pill and stash node.
  - Clicking the WIP node opens the staging view. Clicking any commit shows it in the Commit Panel.
  - Checking out a branch or commit selects the WIP automatically (12.3).
- **Columns:**
  - Defaults are Branch/Tag, Graph and Commit Message. Author, Date/Time and SHA are optional.
  - You toggle columns from the header's right-click menu or the gear icon.
  - Headers can be dragged to reorder, and dividers dragged to resize.
  - Settings are saved per repository and can also be set in Preferences > UI Customization.
  - Horizontal scrolling within the graph works with the wheel or trackpad (fixed in 9.11).
- **Ref pills:**
  - Each pill shows local, remote and tag icons, plus avatars of the remotes.
  - Other icons mark open PRs (only when the remote matches), branches checked out in a linked worktree (10.6), and merged-PR pills (12.1.2, extended to GitLab in 12.2.1).
  - When a ref has several labels, they collapse into a group with a count.
  - Graph loading is faster on repos with thousands of grouped refs (9.10).
- **Hover behaviour:**
  - After a short delay, hovering a ref highlights its commits and fades the others.
  - Hovering a commit shows the nearest branch as a "ghost" pill. Double-clicking the ghost checks it out.
  - Both behaviours can be toggled.
- **Hide and Solo:**
  - Both change only what is displayed, never repository data.
  - To hide a ref, click the eye icon that appears on hover in the Left Panel, or use the context menu. A grey icon marks a hidden ref.
  - Solo is in the context menu. In Solo mode, only soloed refs are shown, marked with an orange icon. You add or remove more refs by clicking their semi-transparent icon.
  - You can solo a whole remote.
  - Section headers (Local, Remote, Tags, Stashes) offer bulk Hide All / Show All. "Show All" appears only when something is hidden (10.4.1).
  - Edge case: before 12.3.1, "Create branch here" on a commit whose ref was hidden did nothing. 12.3.1 fixed this; the naming input now floats at the graph edge.
- **Pin left (11.10):** A pinned branch always occupies the first lane, and you unpin it from the context menu. Since 12.3.1, a pin icon in the Graph column header jumps to and selects that branch.
- **Smart Branch Visibility (11.10):** A gear-menu toggle that automatically shows only HEAD, its target branch (the merge base for a PR) and their upstreams. GitKraken treats it as an automatic filter, not a replacement for manual hiding.
- **Filtering:**
  - The Author column header filters by author or team, grouping emails per org member.
  - 11.6 removed git notes and prefetch refs (`refs/prefetch/*`) from the graph.
- **Context menu (commit or ref):**
  - Checkout, create branch / tag / worktree here, cherry-pick (several commits since 10.8), revert, reset soft / mixed / hard, rebase, and "Rebase onto this commit" for commits with no branch (12.2).
  - Compare, copy SHA or link, share as Cloud Patch, delete remote branch, and PR actions.
- **Keyboard navigation:**
  - J/↓ and K/↑ move to the previous and next row. H/← and L/→ move left and right.
  - Shift+J/K moves within the current branch.
  - Ctrl+Home / Ctrl+End (Mac ⌘↑ / ⌘↓) jump to the first and last commit. The first stop is the WIP or conflict when there is one.
  - Esc closes the current panel.
- **Minimap:** No graph minimap is documented for GitKraken Desktop. GitLens's graph has one (Alt+M toggles it) and lane-folding keys. A graph minimap that also shows activity density would set Git-Averse apart.

### Repo tabs, New Tab and repository management

- **Tabs:**
  - Ctrl/Cmd+T opens a new tab. Ctrl/Cmd+W or a middle-click closes one.
  - Ctrl/Cmd+1–9 jumps to a tab, and Ctrl+Tab / Ctrl+Shift+Tab cycle through them.
  - Tabs can be dragged to reorder. A dropdown lists all tabs, and hovering a tab shows the repo path.
  - "Alias repository" renames a tab.
  - Tabs are saved per profile.
  - Worktrees of the same repo are grouped together (12.4.1, can be turned off).
- **New Tab (11.2.1):**
  - Shows recent and favourite repos with search; Ctrl/Cmd+Alt+F focuses the search (12.4).
  - Offers Browse, Clone and Init.
  - Ctrl/Cmd+O opens the OS folder picker. Ctrl+Alt+O / Cmd+Opt+O opens Repo Management (11.3).
- **Command line:** `gitkraken .` or `gitkraken /path/to/repo` opens a repo.
- **Clone:**
  - The source is a URL or a repo picked from a connected integration.
  - Shallow options: branch, depth, since date and custom flags.
  - Sparse checkout: paths listed one per line; root files are always included. A toolbar "Sparse" button lets you edit, disable or reapply the rules.
  - A blobless option also exists.
- **Init:** Path, an optional .gitignore template and an optional license. A README.md is created, and reinitialising an existing repo is allowed.
- **Repository Management tab:**
  - Shows Workspaces, favourites and groups. Groups can be recoloured (with a default colour setting), reordered by dragging and hidden.
  - A "recently opened" group.
  - Per-repo actions: open in VS Code, README preview, open or close the tab.
  - Missing repos can be relocated (10.6). Columns are resizable (12.0).
- **Workspaces:**
  - **Local:** Not shareable. You build one from a manual list, a synced folder or a `.code-workspace` file, and it can later be converted to Cloud.
  - **Cloud:** Requires a provider such as GitHub, GHES, GitLab, GitLab self-managed, Bitbucket, Bitbucket DC or Azure DevOps. It can be shared with teams.
  - Multi-repo actions: Clone (repos not yet cloned), Fetch, Pull, Open, Locate and Remove.
  - Workspaces can open in Launchpad. Insights lives on gitkraken.dev.
  - The GitKraken CLI mirrors these with `gk ws clone/fetch/pull`.

### Left panel

- **Sections:** Local, Remote, Pull Requests, Issues, Teams, Tags, Stashes, Submodules and Worktrees.
- **Layout:** A `List | Agents` switch was added in 12.0.
- **Section controls:**
  - Collapse or expand, resize, and show or hide sections through the context menu.
  - Double-click a header to maximise that section.
  - Ctrl/Cmd+J toggles the panel. The interface page says Ctrl/Cmd+K instead; the shortcut list gives Ctrl/Cmd+K to the Commit Detail panel.
- **Filter bar (Ctrl/Cmd+Alt+F):** Matches branch names, worktree folder names (12.6) and `remote/branch` strings (12.4.1).
- **Branches:**
  - Shown as folder trees split on `/`. Folders can be collapsed, and the collapsed state is copied to new worktrees.
  - Each branch shows ahead/behind counts.
  - Multi-select works on all platforms (fixed in 9.11.1).
  - A warning icon on Remotes signals a failed auto-fetch (10.6).
- **Tags:** Hovering an annotated tag shows its message (11.5). Tags can be checked out (11.6).
- **Stashes:** Apply, pop and drop, including several at once (a wrong-stash drop bug was fixed in 10.6.1).
- **Worktrees:**
  - Create from a branch or commit, open (double-click or in a new tab), lock, remove, or "remove and delete branch".
  - Each shows a WIP summary and ahead/behind state.
  - The folder name appears under the branch when they differ.
  - You can remove the active worktree; GitKraken switches to the main one first (12.1.1).
- **Submodules:** Listed alphabetically. Opening one goes into the submodule repo.

### Commit details panel

- **Content:** Summary and description, author, co-authors, and the changed files with modified/added/deleted/renamed icons. It also offers a path/tree toggle and "View all files" (sped up in 9.6).
- **Amend:** When the latest commit is selected, its message can be edited in place ("Update Message" / "Cancel Amend").
- **File actions:** Right-click a file to restore it from this commit; this also works for several files at once.
- **Multi-commit selection:** Shows the combined diff of a commit range. 12.6 made patches created from the selection match that diff.
- **Toggling:** Clicking the selected commit again closes the panel.
- **Renames:** Shown as a rename, not as a delete plus an add (12.4.0 fix).

### Diff viewer

- **Modes:**
  - **Hunk:** Changed blocks only, with per-hunk Revert on commits and Discard in WIP.
  - **Inline:** Changes shown within the full file.
  - **Split:** Old and new side by side.
- **Top-right toggle:** Switches between Diff View and File View. File View is the full file at that commit, with blame and, for Markdown, a Code/Preview toggle.
- **Editor features (Monaco, 0.45 in 9.12):**
  - Syntax highlighting, word diff and colours from theme variables.
  - A diff minimap with previous/next change arrows.
  - Word wrap, Ctrl/Cmd+F to search within the file, and "Edit in working directory".
- **Settings:** Whitespace options (ignore leading/trailing whitespace), encoding selector, tab size, EOL display and line numbers.
- **Edge cases fixed in 12.x:**
  - `diff.noprefix=true` showed every line as added.
  - `color.ui=always` broke diffs.
  - CRLF line endings marked entire files as changed.
  - Diffs of whitespace-only changes came out empty.
  - Typechange icons were missing, and extensionless images were not recognised.
  - Copy and paste broke when switching modes.
- **External tools (Ctrl/Cmd+D):** Beyond Compare, FileMerge, Kaleidoscope, KDiff, Araxis, P4Merge, or the git config default.

### File history & blame

- **Opening it:**
  - From the top-right of a diff, or by right-clicking a file in a commit.
  - Ctrl/Cmd+Shift+H opens a fuzzy file search ("Search file to view history and blame").
- **Layout:** The file's commit list on the left and a diff or file view on the right. Inline, Split and Hunk modes work here too (fixed in 12.2).
- **Blame:** Colours each line or hunk by commit author.
- **Renames:** History follows renames, including uncommitted ones in the working directory (12.4.1 fix).
- **Tier:** Free only on local or public repos.

### Search & filtering

- **Commit search:**
  - Ctrl/Cmd+F opens it in the top-right; it searches by message, SHA or author.
  - Results update live, the graph jumps to the selected match, and Esc closes the search.
  - It searches only commits loaded in the graph (Initial Commits in Graph, default 2000). The docs recommend "Show All Commits" when searching big repos, which is a UX weakness Git-Averse can fix with a server-side `git log` search.
- **GitLens comparison:** GitLens's graph (not Desktop) supports operators such as `message:`, `author:`, `file:`, `change:`, `after:`, `before:` and `@me`, plus natural-language AI search. This is a good syntax model to adopt.
- **Other search and filter points:**
  - Breadcrumb search in the repo and branch dropdowns (10.7).
  - The Left Panel filter bar.
  - The author filter in the graph column.

### Large-repo performance

- **Commit loading:** Initial Commits in Graph has a minimum of 500. Lazy Load Commits and Show All Commits are also offered ("may affect performance").
- **Background work:** The auto-fetch interval runs from 0 to 60 minutes; 0 turns it off.
- **Repo maintenance:** "Perform Repo Maintenance" runs `git maintenance run`. The docs also suggest `git gc`, LFS prune, deleting stale branches and re-cloning.
- **Releases:**
  - 11.5 used the system Git executable instead of NodeGit. It reported commits and checkouts more than 2x faster, large repo opens up to 4.8x faster, stash loading up to 100x faster and 20% less RAM.
  - 10.4 reduced preloaded data at startup.
- **Community complaints:**
  - Lag, or failure to open, on very large repos.
  - Adding LFS slows every operation by 2–10x.
  - High Electron memory use; GitKraken's docs even suggest restarting the app daily.
  - Users of large Unity projects report slowness.

## Implementation notes for Git-Averse

- **Graph data:**
  - Stream `git log --topo-order --date-order --format=%H%x00%P%x00%an%x00%ae%x00%at%x00%s --all` (or libgit2 `git_revwalk` with `GIT_SORT_TOPOLOGICAL | GIT_SORT_TIME`). Assign lanes incrementally in a worker thread.
  - Render with virtualised rows on canvas or WebGL rather than DOM nodes per commit, and paint only the visible rows.
  - Load and lay out history in chunks while scrolling, instead of a fixed cap like GitKraken's 2000.
- **Refs:**
  - `git for-each-ref --format=...` (libgit2 `git_reference_iterator`).
  - Ahead/behind counts: `git rev-list --left-right --count A...B` (`git_graph_ahead_behind`).
  - Exclude `refs/prefetch/*` and `refs/notes/*` by default.
- **Hide and Solo:**
  - Implement them as a ref set passed to the revwalk: soloed refs become the only starting points, and hidden refs are left out (`git_revwalk_push` / `git_revwalk_hide` has different semantics, so don't confuse the two).
  - Save the state per repo and copy it to new worktrees.
- **Smart visibility:** HEAD, plus its upstream (`@{u}`), plus a target branch inferred from a PR base or from `init.defaultBranch` / `origin/HEAD`. Cheap to build and very useful.
- **WIP node:**
  - Read state with `git status --porcelain=v2 -z --branch`, or libgit2 `git_status_list_new`.
  - For each worktree, run `git worktree list --porcelain`, then a status check per worktree path.
  - Watch the file system for changes and debounce the refreshes.
- **Search:**
  - Run searches against the full history in the backend instead of only the loaded rows:
    - Messages: `git log --grep`.
    - Authors: `--author`.
    - Files: `-- <path>`.
    - Code changes: `-S` / `-G` (the pickaxe options).
    - Dates: `--since` / `--until`.
  - Use GitLens-style operators (`message:`, `author:`, `file:`, `change:`, `after:`, `before:`, `@me`).
  - Offer both "highlight matches" and "filter to matches" modes.
- **Diff:**
  - Commit diffs: `git diff-tree -p -M --find-copies` (libgit2 `git_diff_tree_to_tree` plus `git_diff_find_similar` for renames).
  - Word diff: `--word-diff=porcelain`, or compute it client-side.
  - Whitespace: `-w` / `--ignore-space-at-eol`.
  - Always pass `--no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/`, or use libgit2. This avoids the `color.ui=always` and `diff.noprefix` bugs GitKraken hit.
  - Normalise CRLF using `core.autocrlf` and `.gitattributes`.
  - Monaco's diff editor gives Inline and Split views directly. Hunk view is a custom renderer.
- **Combined range diff:**
  - For a range A..B, use `git diff A^ B`.
  - Including WIP: `git diff A^` against the working tree.
  - Generate patches with `git format-patch` or `git diff`, so they match what the UI shows.
- **File history:**
  - `git log --follow --format=... -- <path>` (libgit2 has no `--follow`, so detect renames manually).
  - Blame: `git blame --porcelain -w -M -C` (or `git_blame_file`). Colour lines by commit age and by author.
  - Keep this free for every repo, private ones included. That is a differentiator.
- **Clone and Init:**
  - Shallow: `--depth`, `--shallow-since`, `--single-branch -b`.
  - Partial clone: `--filter=blob:none`.
  - Sparse checkout: `git sparse-checkout set --no-cone|--cone`.
  - Pass free-form custom flags through.
  - Init: `git init -b <default>` plus templates from github/gitignore and SPDX licenses.
- **Large repos:** Use the system git binary as the main backend, as GitKraken moved to in 11.5. Turn on `core.fsmonitor`, `core.untrackedCache`, `feature.manyFiles` and the commit-graph file (`git commit-graph write --reachable --changed-paths`), and give a "Repo maintenance" action that runs `git maintenance run`.
- **UX to copy:**
  - J/K/H/L navigation and Shift to move within a branch.
  - Hover highlighting of a branch's commits.
  - Ghost branch labels.
  - Hide and Solo controls in the Left Panel.
  - Pinning a branch to the left.
  - Per-repo column layout.
  - Tab aliases.
  - Grouping worktrees in the tab bar.
  - The Command Palette.
- **UX to improve:**
  - A graph minimap or heat strip.
  - Search across all history.
  - Initials as the default avatars, so nothing calls Gravatar (privacy).
  - No Electron memory bloat: consider Tauri, or a native backend with a webview.
  - A clearer shortcut map: GitKraken's docs disagree on whether Ctrl+K toggles the Left Panel or the details panel.

## Sources

- https://help.gitkraken.com/gitkraken-desktop/interface/
- https://help.gitkraken.com/gitkraken-desktop/hiding-and-soloing/
- https://help.gitkraken.com/gitkraken-desktop/diff/
- https://help.gitkraken.com/gitkraken-desktop/search/
- https://help.gitkraken.com/gitkraken-desktop/performance/
- https://help.gitkraken.com/gitkraken-desktop/performance-issues/
- https://help.gitkraken.com/gitkraken-desktop/worktrees/
- https://help.gitkraken.com/gitkraken-desktop/commits/
- https://help.gitkraken.com/gitkraken-desktop/current/
- https://help.gitkraken.com/gitkraken-desktop/11x/
- https://help.gitkraken.com/gitkraken-desktop/10x/
- https://help.gitkraken.com/gitkraken-desktop/9x/
- https://help.gitkraken.com/?p=1998 (keyboard shortcuts)
- https://help.gitkraken.com/working-with/open-clone-init/
- https://help.gitkraken.com/gitkraken-client/workspaces/
- https://help.gitkraken.com/start-here/preferences/
- https://help.gitkraken.com/llms.txt
- https://help.gitkraken.com/?p=14490 (GitLens Commit Graph, for comparison)
- https://www.gitkraken.com/features/commit-graph
- https://www.gitkraken.com/pricing
- https://www.gitkraken.com/cli
- https://feedback.gitkraken.com/suggestions/348581/comment/776297
- https://feedback.gitkraken.com/suggestions/196652/comment/355456
- https://www.slant.co/versus/13489/41323/~gitkraken-client_vs_gitui
- https://www.capterra.co.uk/software/1084590/GitKraken-Desktop
- https://forum.unity.com/threads/gitkraken-com.393521/
