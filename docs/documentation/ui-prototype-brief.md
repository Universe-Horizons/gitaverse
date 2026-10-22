# UI Prototype Brief (for Claude Design)

Purpose: everything a designer needs to prototype the Git-Averse desktop interface. It lists every user-facing feature up to v1.0, grouped by screen. Feature IDs (`F-xxx`) refer to the [feature catalogue](features.md); the backend for all of them already exists ([Round 1](../management/round-1-report.md) and [Round 2](../management/round-2-report.md) reports).

Date: 2026-10-22.

---

## 1. Prompt to paste into Claude Design

> Design a high-fidelity, clickable prototype of **Git-Averse**, a free, open-source desktop Git client for Windows, macOS and Linux (Electron). It is a GitKraken alternative, but it must have its **own visual identity**. Do not copy GitKraken's branding, logo, colours or layouts one-to-one.
>
> Users are developers who want a visual Git workflow. The app is keyboard-first, dense but calm, and works with no account and no internet.
>
> Prototype the screens and states listed in the attached brief, in this order of importance:
> 1. Main repository window: commit graph, left panel, commit details, diff viewer, staging and commit panel
> 2. Merge/rebase conflict flow with the 3-pane merge tool
> 3. Interactive rebase editor
> 4. Remotes: push/pull/fetch toolbar, auth prompts, force-push-with-lease warning
> 5. Pull requests: list, detail, create
> 6. Start screen and repository tabs
> 7. Command palette
> 8. Preferences, profiles and integrations
> 9. Launchpad, workspaces, blame/file history, built-in terminal and editor
>
> Provide light, dark and high-contrast themes. Use realistic sample data: a repo with ~10 branches, merges, tags, stashes, 2 remotes, an open PR and a conflict. Show empty, loading, error and in-progress states for each main screen. Annotate keyboard shortcuts, drag-and-drop targets and undo affordances.

---

## 2. Product and design principles

| Principle | What it means for the UI |
|---|---|
| Free, no paywalls | No locked features, upgrade banners or "Pro" badges. Every feature works on private repos. |
| No account required | No sign-in wall. Provider accounts are optional and added from Preferences. |
| Keyboard-first | Every action reachable from the keyboard; shortcuts visible in menus, tooltips and the palette (F-026, F-134, F-135). |
| Safe by default | Every destructive action shows what will happen and can be undone (multi-level undo/redo, F-064). Force push is always "with lease". |
| Fast with huge repos | Virtualised graph and lists; progressive loading indicators instead of blocking spinners (F-007, F-153). |
| Accessible | Screen-reader-friendly graph, visible focus, WCAG AA contrast, high-contrast theme (F-136, F-156). |
| Cross-platform | Works on Windows, macOS and Linux title bars and menus; respects the OS theme (F-140). |
| Own identity | Original name usage, iconography and colour palette; branch lane colours tuned for colour-blind users. |

---

## 3. Global layout

```
┌──────────────────────────────────────────────────────────────────────────┐
│ Repo tabs  [repo-a ×] [repo-b ×] [+]                         profile ▾    │
├──────────────────────────────────────────────────────────────────────────┤
│ Toolbar: Undo Redo │ Fetch Pull▾ Push │ Branch Stash Pop │ Terminal │ ⌘P  │
├────────────┬───────────────────────────────────────────┬─────────────────┤
│ Left panel │ Commit graph                              │ Right panel     │
│ Local      │ (WIP row, lanes, refs, message, author,   │ Commit details  │
│ Remote     │  date, SHA columns)                       │ or Staging +    │
│ PRs        │                                           │ Commit composer │
│ Issues     ├───────────────────────────────────────────┤                 │
│ Tags       │ Diff / File view / Merge tool (opens over │                 │
│ Stashes    │ the graph or as a split)                  │                 │
│ Worktrees  │                                           │                 │
│ Submodules │                                           │                 │
├────────────┴───────────────────────────────────────────┴─────────────────┤
│ Status bar: branch ↑2 ↓1 · in-progress op · auto-fetch · Launchpad · LFS  │
└──────────────────────────────────────────────────────────────────────────┘
```

Panels can be collapsed (Ctrl/Cmd+J / K), resized and hidden (F-031, F-142). Zoom 50–300 % and fullscreen (F-031).

---

## 4. Screens and features

Priority column: **P0** must appear in the prototype, **P1** should appear, **P2/P3** can be a lighter sketch.

### 4.1 Start screen and repository tabs

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-021 | New Tab / start screen | P0 | Recent and favourite repos with search; Open, Clone, Init buttons. |
| F-019 | Open repository | P0 | Folder picker, Ctrl/Cmd+O, drag a folder onto the window. |
| F-020 | Repository tabs | P0 | Draggable tabs, aliases, Ctrl+1–9 / Ctrl+Tab, worktree grouping. |
| F-072 | Clone dialog | P0 | URL or provider picker; options: depth, since date, single branch, sparse paths, blobless; progress. |
| F-028 | Init repository dialog | P1 | .gitignore template, licence, README. |
| F-029 | Repository Management screen | P1 | Favourites, coloured reorderable groups, relocate missing repos. |
| F-030 | Workspaces | P1 | Named repo groups (manual, synced folder, .code-workspace); bulk clone/fetch/pull/open. |
| F-147 | Onboarding (first run) | P2 | Identity (name/email), git detection, optional provider connection; no sign-in. |

### 4.2 Commit graph (centre)

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-001 | Commit graph with lanes | P0 | Coloured lanes, merge lines, newest on top, virtualised rows. |
| F-002 | WIP node(s) | P0 | Top row for uncommitted changes, one per worktree; click opens staging. |
| F-003 | Configurable columns | P0 | Branch/Tag, Graph, Message, Author, Date, SHA; reorder, resize, show/hide. |
| F-004 | Ref labels | P0 | Local, remote, tag pills; PR, merged-PR and worktree icons; grouped refs ("+3"). |
| F-005 / F-006 | Hide and solo refs | P0 | Eye and target icons on hover in the left panel; Hide All / Show All. |
| F-007 | Large-repo loading | P0 | "Loaded 2,000 of 1.2M commits · Load more · Show all" indicator. |
| F-026 | Keyboard navigation | P0 | J/K/H/L and arrows; focused row clearly visible; Ctrl+/ shortcut sheet. |
| F-025 | Commit search | P0 | Ctrl/Cmd+F bar: message, SHA, author, path, date, content (-S/-G); results highlighted in graph. |
| F-008 | Avatars or initials | P1 | Toggle in preferences. |
| F-009 | Branch hover highlight | P1 | Hover a ref: its commits stay, others dim. |
| F-010 | Multi-commit selection | P1 | Shift/Ctrl-click range → combined diff, cherry-pick, create patch. |
| F-011 | Stash nodes | P1 | Stashes drawn off their base commit. |
| F-012 | Smart Branch Visibility | P1 | One-click filter: HEAD, its target and upstreams. |
| F-013 | Author filter | P1 | From the Author column header. |
| F-054 | Signature badge | P2 | Verified / bad / expired signature next to the SHA. |
| F-014 / F-015 / F-016 / F-018 | Compact graph, ghost branch, pin branch left, dim merges | P2–P3 | Graph display options menu. |
| F-017 | Graph minimap | P2 | Thin activity strip on the right edge for fast navigation. |
| F-094 / F-083 | Drag and drop | P1 | Drag a branch label onto another branch: menu with Fast-forward, Merge, Rebase, Interactive rebase, Create PR. Drag onto a remote branch: Push. Drag onto a commit: Reset. |

**Commit context menu:** checkout, create branch here (Ctrl+B), create tag / annotated tag, cherry-pick, revert, reset (soft/mixed/hard), reword, drop, rebase onto this commit, interactive rebase from here, copy SHA, create patch, explain (future AI).

**Branch context menu:** checkout, merge into current, rebase current onto, fast-forward, push, pull, set/unset upstream, rename, delete (local/remote/both), create PR, hide, solo, pin to left, copy name.

### 4.3 Left panel

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-022 | Local and remote branches | P0 | Folder trees (feature/…), ahead/behind counts, filter (Ctrl/Cmd+Alt+F). |
| F-023 | Tags | P0 | Annotation on hover; checkout; hide/show all. |
| F-024 / F-058 / F-060 | Stashes | P0 | Apply, pop, drop (multi-select), edit message, hide. |
| F-079 | Remotes | P0 | Add (URL or fork list), edit, rename, remove, hide. |
| F-105 | Pull requests | P0 | My / All / custom filters; CI and review-state icons; hover card. |
| F-123 | Issues | P1 | List, filter with provider syntax, preview. |
| F-066 | Worktrees | P1 | Create, open in new tab, lock/unlock, remove. |
| F-067 | Submodules | P1 | List, add, init, update, open as repo, remove. |
| F-069 | Gitflow panel | P2 | Start/finish feature, release, hotfix. |

### 4.4 Commit details (right panel, commit selected)

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-027 | Commit details | P0 | Summary, body, author, committer, co-authors, parents, SHA (copy), changed files with A/M/D/R icons, tree vs list view. |
| F-053 | Co-author trailers | P2 | Show co-author avatars. |
| F-046 | Restore files from commit | P1 | Per-file action. |
| F-033 | File history | P0 | From file context menu or Ctrl/Cmd+Shift+H. |

### 4.5 Staging and commit composer (right panel, WIP selected)

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-040 | Stage/unstage files and all | P0 | Unstaged and Staged lists; S/U keys; Stage all / Unstage all. |
| F-041 | Hunk and line staging | P0 | In the diff: per-hunk buttons and line selection with a floating "Stage lines" action. |
| F-042 | Discard changes | P0 | Files, hunks, lines; confirmation shows it is undoable. |
| F-043 | Commit | P0 | Summary with 50/72 guide, description; Ctrl+Enter commit, Ctrl+Shift+Enter stage all and commit. |
| F-044 | Amend | P0 | Toggle; warning chip "will need force push" when HEAD is published. |
| F-052 | Commit and push | P1 | Split button. |
| F-047 | Skip hooks | P1 | Checkbox "Skip hooks (--no-verify)". |
| F-048 | Commit template | P1 | Pre-filled from commit.template. |
| F-049 / F-050 | Signing | P1 | "Sign commit" indicator with GPG/SSH key name. |
| F-065 | Hook output | P0 | Hook failure panel with stdout/stderr and Retry / Skip hooks. |
| F-051 | .gitignore actions | P1 | File context menu: ignore file, extension, folder; nested .gitignore; .git/info/exclude; ignore and stop tracking. |
| F-059 | Partial stash | P1 | Stash selected files. |
| F-068 | LFS | P1 | LFS badge on files, track pattern dialog, lock icon. |

### 4.6 Diff viewer, file view, blame

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-032 | Diff modes | P0 | Hunk / Inline / Split toggle; syntax highlighting; word-level diff. |
| F-035 | Diff options | P1 | Ignore whitespace, encoding, wrap, line numbers, tab size, font. |
| F-033 | File history | P0 | Commit list for one file (follows renames) beside its diff. |
| F-034 | Blame | P0 | Gutter with author colour, age heat and commit hover; shares view with file history. |
| F-037 | File view + Markdown preview | P2 | Full file at a commit; Code / Preview toggle. |
| F-038 | Diff minimap and change navigation | P2 | Previous/next change arrows. |
| F-039 | Image diff | P2 | Side-by-side, swipe and onion-skin. |
| F-036 | Open in external diff tool | P1 | Button with configured tool name. |
| F-045 | Revert/discard hunk | P1 | Hunk action in commit diffs. |

### 4.7 Branches, tags, history safety

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-055 | Create/checkout/rename/delete branch | P0 | Inline name input at the ref; checkout dialog when local changes conflict (bring changes / stash / cancel). |
| F-056 | Upstream tracking | P0 | Set upstream dialog; ahead/behind in the label. |
| F-057 / F-061 | Tags | P0 | Create, annotate, rename and move. |
| F-062 | Reset soft/mixed/hard | P0 | Dialog explaining each mode; hard reset shows what is lost and that it is undoable. |
| F-063 | Revert commit | P0 | Confirmation with the generated message. |
| F-064 | Undo / redo | P1 | Toolbar buttons with a history dropdown ("Undo: commit 'Fix login'"); toast after each action with Undo. |

### 4.8 Remotes and authentication

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-073 / F-074 | Fetch, Fetch all, auto-fetch | P0 | Toolbar; last-fetched time in the status bar; interval in preferences. |
| F-075 | Pull modes | P0 | Pull split button: fast-forward if possible, fast-forward only, rebase (autostash). |
| F-076 | Push with upstream creation | P0 | Dialog to pick remote and branch name when there is no upstream. |
| F-077 | Force push with lease | P0 | Shown only after a non-fast-forward rejection; clear warning, explains "with lease". |
| F-078 | Push/delete tags and remote branches | P0 | Context menu actions. |
| F-071 | Private repositories | P0 | No special UI: it just works (no lock icons anywhere). |
| F-080 | HTTPS credentials | P0 | Username + password/token prompt; "remember with the system credential helper"; Forget all credentials. |
| F-081 | SSH keys and agent | P0 | Key picker, generate key, agent status, passphrase prompt. |
| F-082 | Auto-prune | P1 | Preference toggle. |
| F-084 | Proxy and custom CA | P2 | Preferences → Network. |
| F-070 | Repo maintenance | P2 | "Repository health" action with results (gc, commit-graph, LFS prune). |

**Progress and errors:** inline progress for long operations (fetch %, objects), cancel button, and readable error cards with a fix suggestion (auth failed → re-enter credentials; non-fast-forward → pull or force with lease; index.lock → remove lock).

### 4.9 Merge, rebase, cherry-pick and conflicts

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-085 / F-086 / F-099 | Merge, fast-forward, squash merge | P0 | Confirmation shows result preview (fast-forward / merge commit / conflicts expected). |
| F-087 | Rebase onto branch | P0 | Same preview; pauses on conflicts. |
| F-089 / F-096 | Cherry-pick (one or many) | P0 | Many goes through the interactive editor. |
| F-090 | In-progress banner | P0 | Persistent banner: "Rebasing feature/x onto main — 3 of 7 — 2 conflicted files" with Continue / Skip / Abort. |
| F-091 | Quick resolve | P0 | Per file: Take current (branch name) / Take incoming (branch name). |
| F-092 / F-093 | 3-pane merge tool | P0 | Current and incoming panes on top, editable output below; hunk/line checkboxes, base toggle, next/previous conflict, search, mark resolved. |
| F-088 | Interactive rebase editor | P0 | Commit list with pick/reword/squash/fixup/edit/drop/exec, drag to reorder, P/R/S/F/E/D keys, live preview of the result. |
| F-095 | Reword / drop from graph | P1 | Inline edit of the message. |
| F-098 | Conflict prevention | P1 | Warning chip on the branch: "Conflicts with main in 2 files" with Rebase / Merge now. |
| F-097 | External merge tool | P1 | "Open in <tool>" button. |
| F-100 | Rebase range / onto commit | P2 | From multi-selection. |
| F-101 | Word wrap in merge panels | P3 | Toggle. |

### 4.10 Hosting integrations and pull requests

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-102 / F-103 / F-107 / F-108 / F-109 / F-110 / F-117 / F-118 | Providers | P0–P2 | GitHub, GitLab, Bitbucket Cloud/Data Center, Azure DevOps, Gitea/Forgejo, including self-hosted; connect with OAuth (browser) or token. |
| F-111 | Multiple accounts per provider | P1 | Accounts list with the remotes each one matches. |
| F-104 / F-113 | Create pull request | P0 | Source/target, title, description from template, reviewers, assignees, labels, draft, conflict warning. |
| F-114 / F-115 | PR detail and merge | P1 | Metadata, comments thread, checks, files changed, merge / squash / rebase. |
| F-116 | In-app review | P1 | Line comments and suggested changes. |
| F-106 | Checkout PR | P0 | Also into a new worktree. |
| F-119 | Merged-PR pill and CI status | P2 | Icons on branch labels. |
| F-112 | SSH key upload | P1 | From the account page. |
| F-124 / F-125 | Branch from issue, default tracker | P1–P2 | Branch name from a template. |

### 4.11 Productivity

| ID | Feature | Prio | Design notes |
|---|---|---|---|
| F-134 | Command palette | P0 | Ctrl/Cmd+P; fuzzy; sections for commands, branches, files, repos, worktrees, profiles, settings; shows shortcuts. |
| F-135 / F-138 | Shortcuts and custom keybindings | P0 / P1 | Shortcut sheet (Ctrl+/); keybindings editor with conflict detection. |
| F-136 / F-139 / F-140 | Themes | P0 / P1 | Light, dark, high contrast; follow OS; custom theme files with live reload. |
| F-141 | Profiles | P1 | Profile switcher: identity, accounts, preferences, tabs, avatar. |
| F-142 | UI customisation | P1 | Date format, avatars vs initials, notification position, hide panels. |
| F-137 / F-143 | Open in terminal, file manager, editor | P0 / P1 | Toolbar and palette actions. |
| F-144 | Built-in editor | P2 | Edit a working file; Save, Save and stage. |
| F-145 | Integrated terminal | P2 | Bottom drawer with tabs per repo/worktree. |
| F-126 / F-127 | Launchpad and WIP view | P1 | Inbox of PRs, issues and repos with uncommitted changes across a workspace; filters; actions (checkout, open worktree, merge). |
| F-146 | Notifications | P2 | Toasts with actions (Undo, View); desktop notifications for long operations. |
| F-148 | Logs and diagnostics | P3 | Activity log, error details, copy diagnostics. |

### 4.12 Preferences

Sections: General (default pull mode, auto-fetch, auto-prune), Profile and identity (name, email, signing key), Accounts and integrations, SSH and credentials, Git (bundled vs system git, hooks path, commit template), Diff and editor (font, tab size, whitespace), External tools (diff, merge, terminal, editor), Appearance (theme, density, zoom, date format), Keybindings, Network (proxy, CA certificates), Notifications, Privacy (telemetry off by default, F-157), Updates (F-158), Advanced (logs).

---

## 5. States to design

| State | Where |
|---|---|
| Empty | No repos yet (start screen); repo with no commits; no stashes/tags/PRs; no provider connected. |
| Loading | Opening a huge repo (progressive graph), fetching, cloning, loading PRs. |
| In progress | Merge/rebase/cherry-pick banner; hook running; long push with cancel. |
| Conflict | Conflicted files list, quick resolve, merge tool, continue blocked until resolved. |
| Error | Not a repository; git not found; auth failed; non-fast-forward; index.lock; hook rejected; network offline; rate-limited by provider. |
| Destructive confirm | Hard reset, discard, delete branch (local/remote/both), force push with lease, drop commit, remove worktree — each shows the undo path. |
| Success | Toast with Undo after commit, checkout, reset, delete, rebase. |

---

## 6. Sample data for the prototype

- Repo `git-averse-demo` with branches `main`, `develop`, `feature/graph-minimap`, `feature/oauth-login`, `fix/crlf-diff`, `release/0.3`, two remotes (`origin`, `upstream`), tags `v0.1.0`, `v0.2.0`, three stashes, one linked worktree, one submodule.
- `feature/oauth-login` has an open PR with 2 reviewers, a failing CI check and 3 comments.
- A rebase of `fix/crlf-diff` onto `main` stopped with a conflict in `src/diff/eol.ts`.
- WIP: 4 modified files, 1 new file, 1 deleted, one file partially staged.
- Authors: 5 people with mixed avatars and initials; dates spread over 6 months.

---

## 7. Out of scope for this prototype (leave room, don't design in detail)

Post-1.0 features: AI features and agent sessions (F-177–F-189), team/cloud/enterprise features (F-160–F-176), Jira/Trello/ADO work items (F-128–F-133), stacked PRs (F-121), companion CLI (F-159). Leave a place in the toolbar and preferences where an optional AI menu could live later.

Platform items with no screen of their own: git CLI backend, offline use, installers, ARM builds, bundled git, performance tuning (F-149–F-155).

---

## 8. Deliverables expected from Claude Design

1. Clickable prototype of the main window with the P0 features of sections 4.1–4.9.
2. Separate frames for: start screen, clone dialog, merge tool, interactive rebase editor, create PR, PR detail, command palette, preferences, Launchpad.
3. Light, dark and high-contrast versions of the main window.
4. Component sheet: ref pills, lane colours, file status icons, buttons, banners, toasts, dialogs, context menus, focus states.
5. Notes on keyboard shortcuts and drag-and-drop targets.

The prototype will be checked against this brief, then turned into the Electron UI plan, starting with the memory-gate spike from [ADR-0001](../management/decisions/0001-tech-stack.md).
