# Feature Catalogue

Target features for Gitaverse.

Columns: **Prio** = our priority · **Target** = target version from the [release plan](../versions/release-plan.md) · **Status** = Planned / In progress / Done.

Duplicate entries are merged into one, which keeps the highest priority. Last updated: 2026-12-17.

## 1. Commit graph & visualisation

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-001 | Commit graph with lanes | Visual commit DAG with coloured branch lanes and merge lines, newest on top, virtualised rows/canvas rendering. | P0 | 0.1.0 | Planned |
| F-002 | WIP node(s) | Synthetic top row for working-directory changes, one per worktree; selecting it opens staging. | P0 | 0.1.0 | Planned |
| F-003 | Configurable graph columns | Branch/Tag, Graph, Message plus optional Author, Date/Time, SHA; reorder/resize, layout saved per repo. | P0 | 0.1.0 | Planned |
| F-004 | Ref labels with PR/worktree indicators | Branch, tag and remote pills with PR, merged-PR and worktree icons; grouping of several refs on one commit. | P0 | 0.1.0 | Planned |
| F-005 | Hide refs | Hide branches, tags, remotes or stashes from the graph (display only), with bulk Hide All / Show All. | P0 | 0.1.0 | Planned |
| F-006 | Solo refs | Show only explicitly soloed branches/remotes until unsoloed. | P0 | 0.1.0 | Planned |
| F-007 | Large-repo commit loading controls | Initial commits in graph (default 2000), lazy loading and Show All Commits. | P0 | 0.1.0 | Planned |
| F-008 | Avatars or initials | Gravatar/provider avatars on commit nodes, or author initials and generic remote icons. | P1 | 0.1.0 | Planned |
| F-009 | Branch hover highlight | Hovering a ref highlights its commits and dims the rest; toggleable. | P1 | 0.1.0 | Planned |
| F-010 | Multi-commit selection and combined diff | Shift/Ctrl-click a range to view the combined diff (optionally with WIP); basis for multi cherry-pick and patch creation. | P1 | 0.1.0 | Planned |
| F-011 | Stash nodes in graph | Stashes drawn as nodes off their base commit, with bulk hide/show. | P1 | 0.2.0 | Planned |
| F-012 | Focus HEAD | Automatic filter showing HEAD, its target branch and their upstreams. | P1 | 0.6.0 | Planned |
| F-013 | Author/team graph filter | Filter commits by author or team from the Author column; case-insensitive, grouped emails. | P1 | 0.6.0 | Planned |
| F-014 | Compact graph column | Narrower lane layout to reduce the graph's visual width. | P2 | 0.6.0 | Planned |
| F-015 | Nearest branch | Hover/select a commit to show its nearest containing branch; double-click to check it out. | P2 | 0.6.0 | Planned |
| F-016 | Pin branch to left | Keep a chosen branch in the leftmost lane, with a header icon to jump to it. | P2 | 0.6.0 | Planned |
| F-017 | Graph minimap / activity strip | Overview strip of the whole graph for fast navigation. | P2 | 1.0.0 | Planned |
| F-018 | Dim merge commits | De-emphasise merge commits in the graph. | P3 | 0.6.0 | Planned |

## 2. Repository management & navigation

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-019 | Open repository and CLI launcher | Open a local repo via folder picker, Ctrl/Cmd+O or a `gitaverse <path>` shell command. | P0 | 0.1.0 | Planned |
| F-020 | Repository tabs | Multiple repos in draggable tabs with aliases, Ctrl+1-9 / Ctrl+Tab switching, persistence and worktree grouping. Wired so far: Ctrl+1-9 / Ctrl+Tab switching and persistence: every tab (repositories, folders without git, Imagination, new tabs, the demo) reopens in the same order with the same active tab and what each showed, with the window's bounds and layout ([desktop-ui.md](desktop-ui.md#reopening-where-you-left-off)). Dragging tabs, aliases and worktree grouping are pending. | P0 | 0.1.0 | In progress |
| F-021 | New Tab / start screen | Recent and favourite repos with search, plus Open / Clone / Init entry points. | P0 | 0.1.0 | Planned |
| F-022 | Left panel: local/remote branches | Branch folder trees with ahead/behind counts, filter bar (Ctrl/Cmd+Alt+F), search and context actions. | P0 | 0.1.0 | Planned |
| F-023 | Left panel: tags | Lightweight and annotated tags, annotation on hover, checkout of a tag's commit, hide/show all. | P0 | 0.1.0 | Planned |
| F-024 | Left panel: stashes | List of stashes; apply/pop/drop (also several at once) arrive with stash operations. | P0 | 0.1.0 | Planned |
| F-025 | Commit search | Ctrl/Cmd+F search by message, SHA or author. Gitaverse searches full history in the backend (--grep/--author/-S/-G, paths, dates), not just loaded commits. | P0 | 0.1.0 | Planned |
| F-026 | Keyboard graph navigation | J/K or down/up for the next older and newer commit (with Shift on the same branch), H/L or left/right for the lane beside it, all only through the lanes the graph shows, Home/End for the branch's newest and oldest commit, Ctrl+Home/End for the graph's, Ctrl+G Go to branch (branches, remote branches, tags, merged work); shortcut list on Ctrl+/. | P0 | 0.1.0 | In progress |
| F-027 | Commit details panel | Message, author, co-authors, changed files with status icons; in-place amend of the latest commit message. | P0 | 0.1.0 | Planned |
| F-028 | Init repository | Create or reinitialise a repo with optional .gitignore template, licence and README. Wired so far: "Initialize git repository" (default branch, one .gitignore template, README, licence, an optional first commit) from a folder without git (its folder tab, Imagination's History panel, the palette) and the start screen's "Init new"; the folder tab becomes the repository's tab ([desktop-ui.md](desktop-ui.md#folders-without-git)). Reinitialising an existing repository and several .gitignore templates at once are pending (the core's `init.create` takes them). | P1 | 0.2.0 | In progress |
| F-029 | Repository Management screen | Overview of repos, favourites and coloured, reorderable, hideable groups; relocate missing repos. | P1 | 0.6.0 | Planned |
| F-030 | Local workspaces and bulk actions | Named repo groups (manual, synced folder or .code-workspace) with bulk clone/fetch/pull/open/locate/remove. | P1 | 0.6.0 | Planned |
| F-031 | Zoom and fullscreen | Zoom presets/shortcuts, fullscreen and panel toggles (Ctrl/Cmd+J/K/L, Esc). Wired so far: zoom, and hiding, showing and resizing the left panel, the bottom pane and the right panel ([desktop-ui.md](desktop-ui.md#the-panels-around-the-graph)). | P1 | 0.6.0 | In progress |
| F-195 | Repositories in a folder | The home of a folder tab lists the git repositories found below the folder, each with its branch, its uncommitted changes and its last commit, while a bounded scan still runs. Open one with a click or Enter, or tick several (or none) and open them all at once in background tabs; the list can be filtered and scanned deeper. Nothing new is saved for restart: the scan runs again. | P1 | 0.6.0 | Done |

## 3. Diff, file history & blame

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-032 | Diff viewer (Hunk / Inline / Split) | Three switchable diff modes with syntax highlighting and word diff. | P0 | 0.1.0 | Planned |
| F-033 | File History | Per-file commit list that follows renames, with diff per commit; opened from diff, context menu or Ctrl/Cmd+Shift+H. | P0 | 0.1.0 | Planned |
| F-034 | Blame | Per-line/per-hunk author colouring in File View, sharing the File History view. | P0 | 0.6.0 | Planned |
| F-035 | Diff/file viewer options | Ignore whitespace, encoding, word wrap, syntax toggle, line numbers, font, tab size, correct CRLF handling. | P1 | 0.1.0 | Planned |
| F-036 | External diff tool integration | Open diffs in Beyond Compare, Kaleidoscope, P4Merge, Araxis, KDiff3, Meld, VS Code or git's diff.tool. | P1 | 0.6.0 | Planned |
| F-037 | File view with Markdown preview | Full file at a commit with blame, plus Code/Preview toggle for Markdown. | P2 | 0.6.0 | Planned |
| F-038 | Diff minimap and change navigation | File minimap with previous/next change arrows in the diff viewer. | P2 | 0.6.0 | Planned |
| F-039 | Image diff | Show image files (including extensionless) in commit diffs. | P2 | 0.6.0 | Planned |
| F-190 | Change map: grouped file tree and composition bar | A commit's, the staged and the unstaged files as a tree by crate, folder and file with `+`/`−` bars, new/deleted/renamed/binary/untracked badges, tests under the code they test, a filter, and a bar splitting the added lines by layer (configurable `ui.diffLayers`), code vs tests or crate. Git only. | P1 | 0.6.0 | Done |

## 4. Working tree, staging & commits

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-040 | Stage/unstage files and all | Single files, multi-selection or all changes; S/U and Ctrl+Shift+S/U shortcuts; literal pathspecs. | P0 | 0.2.0 | Planned |
| F-041 | Hunk and line staging | Stage or unstage individual hunks or selected lines from the diff view. | P0 | 0.2.0 | Planned |
| F-042 | Discard changes | Discard all changes, files, hunks or lines, undoable. | P0 | 0.2.0 | Planned |
| F-043 | Commit | Summary + description fields; Ctrl+Enter to commit, Ctrl+Shift+Enter to stage all and commit. | P0 | 0.2.0 | Planned |
| F-044 | Amend commit | Fold staged changes into HEAD or edit only its message; warn when a force push will be needed. | P0 | 0.2.0 | Planned |
| F-045 | Revert/discard hunk | Revert a single hunk from a commit diff, or discard a hunk in the working directory. | P1 | 0.2.0 | Planned |
| F-046 | Restore file(s) from commit | Restore selected files to their content at a commit, staged. | P1 | 0.2.0 | Planned |
| F-047 | Skip hooks per commit | Checkbox to commit with --no-verify. | P1 | 0.2.0 | Planned |
| F-048 | Commit templates | Read commit.template (repo, then global), edit in preferences, auto-apply and strip comment lines. | P1 | 0.2.0 | Planned |
| F-049 | GPG commit/tag signing | Pick or generate a GPG key, set the GPG program, sign commits and tags by default. | P1 | 0.2.0 | Planned |
| F-050 | SSH commit signing | gpg.format=ssh with a .pub key and allowed_signers file. | P1 | 0.2.0 | Planned |
| F-051 | .gitignore management | Ignore by file, extension or directory; Ignore and Stop Tracking. Gitaverse adds nested .gitignore and .git/info/exclude. | P1 | 0.2.0 | Planned |
| F-052 | Commit and push | Option to push immediately after committing. | P1 | 0.3.0 | Planned |
| F-053 | Co-author trailers | Co-authored-by trailers in commit messages, shown in history. | P2 | 0.2.0 | Planned |
| F-054 | Signature verification badge | Badge next to the SHA with GOODSIG/BADSIG/EXPSIG status on hover. | P2 | 0.2.0 | Planned |

## 5. Branches, tags & stashes

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-055 | Create/checkout/rename/delete branch | Create from any commit (Ctrl+B), double-click checkout (optionally bringing changes), rename, delete local/remote/both, bulk delete. | P0 | 0.2.0 | Planned |
| F-056 | Upstream tracking and ahead/behind | Set/unset/track upstream branch from the context menu; ahead/behind counts. | P0 | 0.2.0 | Planned |
| F-057 | Lightweight and annotated tags | Create tag or annotated tag at a commit, annotate an existing tag, annotation tooltips. | P0 | 0.2.0 | Planned |
| F-058 | Stash, apply, pop, drop | Toolbar stash/pop, named stashes, apply/pop/drop one or several stashes. | P0 | 0.2.0 | Planned |
| F-059 | Partial stash and single-file apply | Stash only selected files; apply one file from a stash. | P1 | 0.2.0 | Planned |
| F-060 | Stash management | Edit stash message, delete, hide or show stashes. | P2 | 0.2.0 | Planned |
| F-061 | Tag rename / move | Rename or move a tag. | P2 | 0.2.0 | Planned |

## 6. History safety: reset, revert, undo

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-062 | Reset soft/mixed/hard | Reset a branch to a commit from the context menu or by dragging the branch label onto a commit. | P0 | 0.2.0 | Planned |
| F-063 | Revert commit | Create an inverse commit for published history. | P0 | 0.2.0 | Planned |
| F-064 | Undo / redo of git actions | Multi-level persistent journal on reflog and snapshot refs for checkout, commit, discard, branch delete, remote removal, reset, the rebase family and cherry-pick, extended to rewrites in 0.4.0. | P1 | 0.2.0 | Planned |

## 7. Worktrees, submodules, LFS, hooks & Gitflow

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-065 | Git hooks | Run .git/hooks, core.hooksPath or a per-repo path (pre-commit, commit-msg, post-commit, pre-push, post-merge, post-rewrite); non-zero exit blocks. | P0 | 0.2.0 | Planned |
| F-066 | Worktrees | Create, open (also in new tab), lock/unlock, remove (optionally with branch); WIP node per worktree, grouped tabs, inherited hide/solo. Wired so far: the left panel's section, the dialog, the menus and the palette list, open, create, lock, unlock, remove and clean up worktrees, and the graph marks the branches they have; a worktree moved by git is found in its new place ([desktop-ui.md](desktop-ui.md#worktrees-of-a-repository)). The WIP nodes, grouped tabs and inherited hide/solo are pending. | P1 | 0.2.0 | In progress |
| F-067 | Submodules | List (alphabetical), add, init, update, open as repo, delete; auto-update preference and init prompt on clone. Gitaverse adds a proper removal flow. | P1 | 0.2.0 | Planned |
| F-068 | Git LFS | Init, track patterns, LFS badges, pull/prune, auto-pull after clone; batched commands with real progress; lock UI. | P1 | 0.3.0 | Planned |
| F-069 | Gitflow | Init with branch names/prefixes, Gitflow panel, start/finish feature/release/hotfix, tag prefix and message. | P2 | 0.4.0 | Planned |
| F-070 | Repo maintenance / health action | One-click git maintenance, gc, commit-graph write and LFS prune, with results shown. | P2 | 1.0.0 | Planned |

## 8. Remotes, transport & authentication

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-071 | Private repository access | Open, push and pull private remotes. | P0 | 0.3.0 | Planned |
| F-072 | Clone (shallow / sparse / blobless) | Clone from URL or integration picker; depth, since date, single branch, custom flags, sparse paths, blobless. | P0 | 0.3.0 | Planned |
| F-073 | Fetch / Fetch All | Fetch one or all remotes and refresh ahead/behind counts. | P0 | 0.3.0 | Planned |
| F-074 | Auto-fetch | Background fetch on a configurable interval (0-60 min, 0 = off). | P0 | 0.3.0 | Planned |
| F-075 | Pull modes | Fast-forward if possible, fast-forward only, rebase (with autostash); default stored in git config (pull.rebase, pull.ff). | P0 | 0.3.0 | Planned |
| F-076 | Push with upstream creation | Push current branch; prompt for remote and branch name when no upstream exists. | P0 | 0.3.0 | Planned |
| F-077 | Force push (with lease) | Offered after a non-fast-forward rejection with a warning; Gitaverse uses --force-with-lease. | P0 | 0.3.0 | Planned |
| F-078 | Push/delete tags and remote branches | Push one or all tags; delete remote branches/tags (local, remote or both) from context menus. | P0 | 0.3.0 | Planned |
| F-079 | Remote management | Add (URL or provider fork list), edit, rename, remove and hide remotes. | P0 | 0.3.0 | Planned |
| F-080 | HTTPS credential handling | Prompt for username/password or token; use git credential helpers / GCM; Forget All Credentials. | P0 | 0.3.0 | Planned |
| F-081 | SSH keys and agent | Generate/select SSH keys, use the system agent (OpenSSH on all OSes, Pageant), honour ~/.ssh/config. | P0 | 0.3.0 | Planned |
| F-082 | Auto-prune | Remove stale remote-tracking refs during fetch. | P1 | 0.3.0 | Planned |
| F-083 | Drag-and-drop push | Drag a local branch onto a remote branch to push. | P1 | 0.3.0 | Planned |
| F-084 | Proxy and custom CA certificates | Proxy credentials and settings, self-signed / custom CA certificates. | P2 | 0.3.0 | Planned |

## 9. Merge, rebase, cherry-pick & conflicts

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-085 | Merge branch | Merge a branch into the checked-out branch; merge commit or fast-forward per settings. | P0 | 0.4.0 | Planned |
| F-086 | Fast-forward | 'Fast-forward X to Y' when the target is an ancestor. | P0 | 0.4.0 | Planned |
| F-087 | Rebase branch onto branch | Replay current branch onto a target, pausing on conflicts with continue/skip/abort. | P0 | 0.4.0 | Planned |
| F-088 | Interactive rebase editor | Visual pick/reword/squash/drop with drag reorder and P/S/R/D keys. Gitaverse adds fixup, edit, exec, --rebase-merges and root, CLI-compatible. | P0 | 0.4.0 | Planned |
| F-089 | Cherry-pick single commit | Right-click a commit or branch to cherry-pick onto the current branch. | P0 | 0.4.0 | Planned |
| F-090 | In-progress operation banner | Persistent banner during merge/rebase/cherry-pick with conflicted files and Continue/Skip/Abort. | P0 | 0.4.0 | Planned |
| F-091 | Quick resolve: take current/incoming | Take the whole current or incoming version of a conflicted file; sides labelled by branch name. | P0 | 0.4.0 | Planned |
| F-092 | 3-pane merge tool | Current and incoming panes over a live output pane; hunk/line checkboxes, base toggle, conflict navigation, search. | P0 | 0.4.0 | Planned |
| F-093 | Editable merge output | Type freely in the merged output pane, save and mark resolved. | P0 | 0.4.0 | Planned |
| F-094 | Drag-and-drop merge/rebase | Drag a branch label onto another for fast-forward, merge, rebase, interactive rebase or create PR. | P1 | 0.4.0 | Planned |
| F-095 | Reword / drop commit from graph | Edit a message or drop a commit from the context menu; descendants rebased automatically. | P1 | 0.4.0 | Planned |
| F-096 | Multi-commit cherry-pick | Cherry-pick several commits through the interactive editor (reorder, squash, reword, drop). | P1 | 0.4.0 | Planned |
| F-097 | External merge tool integration | Honour git merge.tool with presets (Beyond Compare, KDiff3, P4Merge, Araxis, Meld, VS Code). | P1 | 0.4.0 | Planned |
| F-098 | Conflict prevention (target branch) | Background check against target branches via `git merge-tree --write-tree` after each fetch; offers rebase/merge. | P1 | 0.4.0 | Planned |
| F-099 | Squash merge | Stage all source-branch changes without committing so the user writes one commit. | P2 | 0.4.0 | Planned |
| F-100 | Rebase commit range / onto commit | Rebase a selected range or pivot commit onto a branch; 'Rebase onto this commit'. | P2 | 0.4.0 | Planned |
| F-101 | Word wrap in merge panels | Toggle word wrap in diff and merge-conflict panels. | P3 | 0.4.0 | Planned |

## 10. Hosting integrations & pull requests

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-102 | GitHub.com integration | Connect (OAuth/PAT), browse repos, clone, fork, create repo, add remote from forks, PRs and issues. | P0 | 0.5.0 | Planned |
| F-103 | GitLab.com integration | Connect, repos, clone, fork, create repo, merge requests, issues, SSH key upload. | P0 | 0.5.0 | Planned |
| F-104 | Create pull request | Via drag-and-drop, context menu or + button; title, description, reviewers, assignees, labels, conflict warning. | P0 | 0.5.0 | Planned |
| F-105 | PR list panel | Left-panel PR list with My/All/custom filters, CI and review-state icons, hover details. | P0 | 0.5.0 | Planned |
| F-106 | Checkout PR (incl. new worktree) | Check out a PR branch, including from forks or hidden remotes, optionally into a new worktree. | P0 | 0.5.0 | Planned |
| F-107 | Bitbucket Cloud integration | Connect, repo list, clone, PRs, SSH key copy. | P1 | 0.5.0 | Planned |
| F-108 | Azure DevOps integration | OAuth/PAT connect, repos, clone, create repo, PRs with reviewers, SSH. | P1 | 0.5.0 | Planned |
| F-109 | GitHub Enterprise Server integration | GitHub features against a self-hosted host with a PAT. | P1 | 0.5.0 | Planned |
| F-110 | GitLab Self-Managed integration | GitLab features against a self-hosted host with a PAT. | P1 | 0.5.0 | Planned |
| F-111 | Multiple accounts per provider | Several accounts per provider, matched to remotes by host/owner. | P1 | 0.5.0 | Planned |
| F-112 | Per-integration SSH key upload | Generate an SSH key and upload it to the provider, or copy it. | P1 | 0.5.0 | Planned |
| F-113 | PR templates and drafts | Fill description from the repo's PR template; submit draft PRs. | P1 | 0.5.0 | Planned |
| F-114 | PR detail view and merge | Edit metadata, read/reply to comments, check out, build status, merge (merge/squash/rebase) on all providers. | P1 | 0.5.0 | Planned |
| F-115 | View changes in PR | Full PR diff from a right-click on a PR or branch. | P1 | 0.5.0 | Planned |
| F-116 | PR code review and suggestions | Native in-app review with comments and suggested changes on all providers. | P1 | 0.5.0 | Planned |
| F-117 | Bitbucket Data Center integration | Repos, PRs and SSH against a self-hosted Bitbucket with a PAT. | P2 | 0.5.0 | Planned |
| F-118 | Gitea / Forgejo integration | Repos, PRs and issues for Gitea/Forgejo hosts. | P2 | 0.5.0 | Planned |
| F-119 | Merged PR pill and CI status | Merged-PR indicator on branches and CI status icons that open the CI page. | P2 | 0.5.0 | Planned |
| F-120 | Deep-link URL handler | Open a repo, commit or PR in the app from web links via a custom protocol. | P2 | 1.0.0 | Planned |
| F-121 | Stacked PRs | Create PRs targeting another PR's branch, with stack position in header and graph. | P2 | Post-1.0 | Planned |
| F-122 | Azure DevOps Server integration | On-premises Azure DevOps hosting integration. | P3 | Post-1.0 | Planned |

## 11. Issue trackers & workspace inbox

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-123 | GitHub/GitLab Issues | List, filter (native syntax), preview, create, edit, branch from and open issues. | P1 | 0.5.0 | Planned |
| F-124 | Branch from issue | Create a branch named from the issue via a naming template; tracker icon on the branch label. | P1 | 0.5.0 | Planned |
| F-125 | Default issue tracker per repo | Set the default tracker for one or all repos. | P2 | 0.5.0 | Planned |
| F-126 | Workspace inbox (local) | Unified inbox of PRs, issues and WIP across a workspace with filters, status-bar summary and checkout/worktree/merge actions; local state only. | P1 | 0.6.0 | Planned |
| F-127 | WIP view | List workspace repos with uncommitted changes. | P1 | 0.6.0 | Planned |
| F-128 | Jira Cloud integration | JQL filters with autocomplete, create, edit, change status, assign, comment, branch from issue. | P2 | Post-1.0 | Planned |
| F-129 | Team inbox | Teammates' PRs and issues, filterable by contributor. | P2 | Post-1.0 | Planned |
| F-130 | Inbox pin/snooze and saved views | Pin items, snooze them, save named filter views (stored locally, not cloud). | P3 | Post-1.0 | Planned |
| F-131 | Jira Data Center integration | Jira features via PAT against on-premises Jira. | P3 | Post-1.0 | Planned |
| F-132 | Trello integration | View, filter, create, edit cards; branch from card. | P3 | Post-1.0 | Planned |
| F-133 | Azure DevOps work items | ADO work items as an issue provider. | P3 | Post-1.0 | Planned |

## 12. Productivity, UX & customisation

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-134 | Command Palette | Fuzzy, context-aware launcher (Ctrl/Cmd+P) for commands, files, branches, repos, worktrees, profiles and settings, on one command registry. | P0 | 0.6.0 | Planned |
| F-135 | Keyboard shortcuts | Full shortcut set (about 50) for staging, committing, panels and tabs, with default shortcuts. | P0 | 0.6.0 | Planned |
| F-136 | Built-in themes | Light, dark and high-contrast, switchable from preferences or palette. | P0 | 0.6.0 | Planned |
| F-137 | Open in external terminal / file manager | Alt/Opt+T and Alt+O open the OS terminal or file manager at the repo; custom terminal command template. | P0 | 0.6.0 | Planned |
| F-138 | Customisable keybindings | VS Code-style keybindings.json to rebind any shortcut. | P1 | 0.6.0 | Planned |
| F-139 | Custom themes | Open JSONC / CSS-variable theme files with live reload. | P1 | 0.6.0 | Planned |
| F-140 | System theme sync | Follow OS light/dark setting. | P1 | 0.6.0 | Planned |
| F-141 | Multiple profiles | Separate identity, integrations, preferences, tabs and avatar per profile; optional global .gitconfig sync. Wired so far: the active profile's editor (title-bar profile button: display name, git name, email, SSH key pair (separate private and public key fields with a file picker and the keys of `~/.ssh`) and signing (SSH key or GPG key id, with `gpg.format`), "Use this identity for git") and the global git config sync; the first profile is seeded from the global git identity, and an untouched "Default" profile adopts it. Switching and creating profiles in the window are pending (the `profiles.*` API exists). | P1 | 0.6.0 | In progress |
| F-142 | UI customisation | Date/time locale, initials vs avatars, notification position, hide optional panels. | P1 | 0.6.0 | Planned |
| F-143 | External editor integration | Configure an external IDE/editor; detected editors offered in the palette. | P1 | 0.6.0 | Planned |
| F-144 | Built-in code editor | Edit files in-app with save, Save and stage, encoding, search, Markdown preview. | P2 | 0.6.0 | Planned |
| F-145 | Integrated terminal | Multi-tab terminal per repo/worktree (xterm.js) with git autocomplete and drag-drop paths. | P2 | 0.6.0 | Planned |
| F-146 | Notifications | In-app toasts and desktop notifications, configurable position; no marketing notifications. | P2 | 0.6.0 | Planned |
| F-147 | Onboarding (no account) | First-run flow: identity, git detection, optional provider connection; no sign-in required. | P2 | 1.0.0 | Planned |
| F-148 | Logs & diagnostics | Activity, error and performance logs, extended logging, in-app release notes. Wired so far: in-app release notes in plain language, "What's new in Gitaverse" after an update ([desktop-ui.md](desktop-ui.md#whats-new)). | P3 | 1.0.0 | Planned |
| F-194 | Imagination sketchbook | A drawing space per repository in its own tab (toolbar, palette, Ctrl+Shift+D): pen (pressure on X11) or mouse, pencil, ink, marker, airbrush and eraser, layers, pan, zoom, rotation and a symmetry ruler, and a gallery of drawings grouped into ideas, stored as diff-friendly vector JSON in the repository's committed `.imagination/` folder ([imagination.md](imagination.md)). Each drawing's git history (commits following renames, thumbnails, a visual compare of any two versions, restore as an undoable uncommitted change, commit counts and "Uncommitted" badges in the gallery), drawings and PNG images as pictures in the diff pane with "Open in Imagination", a paint bucket stored as a vector fill, and PNG export at 1× or 2×. Pen-only use: hand, zoom and rotate tools, a navigation puck, barrel-button pan and zoom, pinch, a pressure curve, per-brush smoothing and dynamics kept as presets (`ui.imagination`). The pencil follows pen pressure: a light touch is faint and grainy (only the paper's ridges), a firm one solid black, half to full width. It also works in a folder without git (a folder tab), where the History panel offers to initialise git instead. | P2 | 0.6.0 | Done |
| F-196 | Architecture model and discovery | A typed, versioned model of a repository's architecture (system, actors, external systems, containers, components with their layers, data model, relations, environments, CI/CD pipelines, deploy flows, configuration names), discovered deterministically, offline and in the same bytes every time, from Cargo, npm, pnpm and Yarn manifests, Python (`pyproject.toml`, requirements files, `Pipfile`, `setup.cfg`, `setup.py`), Go (`go.mod`), Maven and Gradle builds, .NET solutions and projects, Dockerfiles, compose files and their overlays, Procfiles, hosting files, Kubernetes manifests and kustomize overlays, Helm charts, Terraform, Pulumi projects and their stacks, CloudFormation and SAM templates, GitHub Actions workflows and GitLab CI pipelines, Prisma schemas, SQL migrations, TypeORM, Django, SQLAlchemy, Diesel and SeaORM models, and source code in JavaScript, TypeScript, Rust, Python, Go, Java, Kotlin and C# (a catalogue of known external systems, HTTP routes of the common frameworks, webhooks, queue consumers). Test data, test code, build scripts, benches and examples are never read, and neither is anything else under a folder named `examples` (an example app's package manifest, deployment files, schemas and configuration names) or in Xcode's `DerivedData` folders. Up to 32 files are read at once, decided in priority order, and a folder in which nothing changed since its last read is not read again (its last model is kept in the app's data with the stats of the files read, never their content). The user can rename a part, add a note to it or hide it, and the corrections are saved with the model ([What Gitaverse reads](desktop-ui.md#what-gitaverse-reads), [Correcting what is shown](desktop-ui.md#correcting-what-is-shown)). Every part and link cites the file and lines that prove it, inferred ones say so (exact, heuristic or guess), every budget that is hit is reported, and configuration variables are kept by name only, never by value (an `.env` file is reduced to its names before anything else sees it). Read by the core's `architecture.discover` over the working folder, never writing; saved, only when the user asks, as `.gitaverse/architecture.json` with the user's corrections and export choices ([ADR-0009](../management/decisions/0009-repository-architecture.md); [Architecture](desktop-ui.md#architecture)). | P1 | 0.6.0 | Done |
| F-197 | Architecture view | A second view of a repository or folder tab, next to its history (toolbar button or Ctrl+Shift+A): an overview of the services, five diagrams on one canvas (context, containers and deployment with an environment filter, components by layer, data model, CI/CD), the flows (F-200) and the entry points found, an outline of every part (closed when the view opens, **Ctrl+J** opens it) and the details of the selected part with the file and lines that prove it. Every part is coloured by its kind (ten colours, each with an icon and a word), inferred parts have a dashed border and a confidence chip, hovering or focusing a part lights its neighbours, a legend lists the kinds drawn, dots run along the links in the direction of each call, and what a new read changes is animated. A Motion switch turns the motion off, and the app follows the system's reduced-motion setting. At most 80 parts and 200 links are drawn per tab; the outline lists them all and screen readers read it. The demo repository shows a hand-written shop offline. Changes since a baseline (NEW, CHANGED, REMOVED, age) are F-199. | P1 | 0.6.0 | Done |
| F-198 | Architecture diagrams as Mermaid | Export of the architecture as Markdown with six Mermaid diagrams in colour (system context, containers and deployment, components, data model, key flows, CI/CD), a legend, evidence tables and what was read, into a marked region of `README.md` or into `docs/architecture.md` (or another Markdown file) with a marked link line in the README. The Export dialog previews the files that change and the text; exporting again changes only the text between the markers and gives the same bytes when the architecture did not change; every diagram is checked against the renderer's rules before anything is written. | P1 | 0.6.0 | Done |
| F-199 | Architecture changes over time | The **Since** control of the Architecture view compares the shown model with a baseline: the saved model, the last commit, 10 or 50 commits ago, 7, 30 or 90 days ago, a tag or a revision you type (by default the saved model, else 30 days ago, else nothing). Every part and link that is new, changed or removed since then says so with a badge that holds an icon and the word, the colour of its border and its accessible name; a removed part stays in its place, greyed and hatched, and **Show removed** hides it; the Overview's Changes card, the changes list in Details, the legend's status entries and the outline's chips list and filter them; and a change of Since is animated (and shown at once with Motion off or reduced motion asked for). Without any baseline, a part added in the last 90 days glows and shows its age ("fairly new", four steps: 1, 7, 30 and 90 days), found from the commits' dates and given as a range when the history cannot prove a day. The Export dialog can add a first section "What changed since …" (off by default) against a baseline pinned to a tag or a commit, and the folder home's Repositories list gains a services line per repository, with a "since saved" indicator and an **Architecture** action on its row menu. Models of earlier commits are cached, bounded, by commit and detectors version, and so is the last model of each working folder, by folder, kind of read and the fingerprint of the scan that made it ([ADR-0009](../management/decisions/0009-repository-architecture.md); [What changed](desktop-ui.md#what-changed), [Fairly new](desktop-ui.md#fairly-new)). | P2 | 0.6.0 | Done |

## 13. Platform, packaging & performance

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-149 | Git CLI backend | All mutations through the real git binary (hooks, signing, filters, LFS, SSH config) with explicit flags (--no-color, --no-ext-diff, fixed prefixes); a library only for profiled read paths. | P0 | 0.1.0 | Planned |
| F-150 | No-account / offline operation | Full use with no sign-in and no internet; commercial use allowed. | P0 | 0.1.0 | Planned |
| F-151 | Cross-platform desktop app | Installers for Windows 10+, macOS 12+ (Intel/Apple Silicon) and major Linux distros. | P0 | 1.0.0 | Planned |
| F-152 | Linux packaging | deb, rpm, tar.gz plus Flatpak (Flathub), AppImage and AUR. | P0 | 1.0.0 | Planned |
| F-153 | Large-repo performance tuning | Published benchmarks and memory budget: commit-graph, fsmonitor, porcelain v2 debounced status, batched LFS, virtualised graph. | P0 | 1.0.0 | Planned |
| F-154 | ARM64 builds | Native ARM builds for macOS, Windows and Linux. | P1 | 1.0.0 | Planned |
| F-155 | Bundled Git | Ship a pinned git binary with an option to use the system git. | P1 | 1.0.0 | Planned |
| F-156 | Accessibility | ARIA-accessible commit graph, screen-reader support, keyboard-only operation. | P1 | 1.0.0 | Planned |
| F-157 | Opt-in telemetry | Telemetry off by default and documented. | P1 | 1.0.0 | Planned |
| F-158 | Auto-update | In-app updater on Windows and macOS; package-manager updates on Linux. | P1 | 1.0.0 | Planned |
| F-159 | Companion CLI | CLI for opening repos and multi-repo work items. | P2 | Post-1.0 | Planned |

## 14. Team, cloud & enterprise

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-160 | Patch sharing | Share staged changes or commits without a branch/PR, through format-patch / bundles instead of a cloud service. | P2 | Post-1.0 | Planned |
| F-161 | Org AI / security controls | Org-wide AI on/off, provider allow/deny lists, enforced keys and endpoints (policy file in Gitaverse). | P2 | Post-1.0 | Planned |
| F-162 | Shared workspaces | Team-shareable workspaces built from a provider org/project, as plain workspace files. | P3 | Post-1.0 | Planned |
| F-163 | Repo-wide PR suggestions | Suggest edits anywhere in a repo on a PR; recipient applies them locally. | P3 | Post-1.0 | Planned |
| F-164 | Team conflict detection | Warn about overlapping edits with teammates' unmerged commits (metadata only). | P3 | Post-1.0 | Planned |
| F-165 | Automations | Webhook-driven rules on PR/issue events that notify, assign, label, comment or close. | P3 | Post-1.0 | Planned |
| F-166 | Insights / DORA metrics | Deploy frequency, lead time, MTTR, defect rate, PR cycle time dashboards. | P3 | Post-1.0 | Planned |
| F-167 | Web companion app | Browser hub for the workspace inbox, workspaces, patches and review. | P3 | Post-1.0 | Planned |
| F-168 | Editor extension | VS Code extension sharing workspaces and the workspace inbox with the desktop app. | P3 | Post-1.0 | Planned |
| F-169 | Browser extension | 'Open in Gitaverse' buttons on GitHub/GitLab/Bitbucket/ADO pages. | P3 | Post-1.0 | Planned |
| F-170 | Account sign-in and synced integrations | Integration tokens in the local keychain, with optional settings sync. | P3 | Post-1.0 | Planned |
| F-171 | Organisations and roles | Owner/Admin/User/Billing roles, invites, seat management. | P3 | Post-1.0 | Planned |
| F-172 | Teams | Member groups inside an org that share workspaces. | P3 | Post-1.0 | Planned |
| F-173 | SSO (SAML 2.0) | SAML SSO with Okta, Entra ID, Google, Ping, enforced per domain. | P3 | Post-1.0 | Planned |
| F-174 | Multi-domain SSO | SSO and domain control across several email domains. | P3 | Post-1.0 | Planned |
| F-175 | Audit logs | Security audit logging for the organisation. | P3 | Post-1.0 | Planned |
| F-176 | On-Premise licensing | Self-hosted licence server or air-gapped edition (not needed for an OSS client). | P3 | Post-1.0 | Planned |

## 15. AI & agents (opt-in, bring-your-own-key)

| ID | Feature | Description | Prio | Target version | Status |
|---|---|---|---|---|---|
| F-177 | AI provider settings / BYOK | OpenAI-compatible, Anthropic, Gemini, Azure or local (Ollama, LM Studio); model per feature; unmetered. Done for Anthropic only ("Analyse with Claude", ADR-0007): by default through the Claude Code CLI with the user's own login (no key), or with an API key from `ANTHROPIC_API_KEY` or the OS keychain (never plain text), chosen by `analysis.backend`, model and effort settings, a global and a per-repository switch, and the "Claude analysis settings" dialog (masked key field, Save and Clear, effort, confirmation rules, cache). Other providers are not started. | P2 | Post-1.0 | In progress |
| F-178 | AI custom instructions | Prompt additions per AI feature (commit, explain, stash, PR, conflicts, commit grouping). | P2 | Post-1.0 | Planned |
| F-179 | AI commit message generation | Summary and body from staged changes, also when amending. | P2 | Post-1.0 | Planned |
| F-180 | AI explain commits | Natural-language summary of one or more selected commits. A commit's impact map (F-191), gained / lost ledger (F-192) and review tour (F-193) from Claude, every claim tied to deterministic evidence (ADR-0007). Several commits at once are not yet. | P2 | Post-1.0 | In progress |
| F-181 | AI conflict resolution | Suggested resolutions with per-hunk explanation and confidence; never auto-stages. | P2 | Post-1.0 | Planned |
| F-182 | AI explain branch / working changes | Summarise a branch since its base, or uncommitted changes. The staged and unstaged changes can be analysed like a commit, with the same boards (ADR-0007); a branch since its base is not yet. | P3 | Post-1.0 | In progress |
| F-183 | AI stash message | Editable stash message generated from changes. | P3 | Post-1.0 | Planned |
| F-184 | AI PR title and description | PR text following PR templates, for all providers. | P3 | Post-1.0 | Planned |
| F-185 | AI commit grouping | Group WIP, or regroup a commit range, into logical commits, with preview and undo. | P3 | Post-1.0 | Planned |
| F-186 | AI usage display | Local token/cost usage per provider. Per analysis: the estimate before sending (consent dialog, Analyse button tooltip), then the tokens (exactly counted input on the API backend), the cost (reported by Claude Code, or an estimate on the API backend) and the model and backend that answered in the boards' footer; a charged failure shows its real cost. No running total yet. | P3 | Post-1.0 | In progress |
| F-187 | Agent Sessions view | Dashboard of coding-agent CLI sessions (Claude Code, Codex, Copilot CLI, Cursor, OpenCode) per worktree with live status. | P3 | Post-1.0 | Planned |
| F-188 | Agent session from issue | Create branch + worktree from an issue and launch a coding agent with its context. | P3 | Post-1.0 | Planned |
| F-189 | MCP server | Expose Gitaverse/git tools to MCP clients. | P3 | Post-1.0 | Planned |
| F-191 | AI impact map | Board B of "Analyse with Claude": the changed files by layer with their changed symbols, links between them from deterministic evidence (approximate links dashed), unchanged code a text match found as dashed candidates with a popover, and Claude's chains of effect step by step; an accessible "Impact list" carries the same content; at most 80 nodes and 200 links drawn, the rest listed. | P2 | Post-1.0 | Done |
| F-192 | AI gained / lost ledger | Board C: what a change gained, lost (with its replacement), changed (before → after) and needs a human look ("Looks right" / "Open issue" marks, never preset), the removed public symbols listed from the code, the verdict as "AI opinion" beside deterministic signals, and "Copy as PR notes" (escaped: no links, HTML or mentions). | P2 | Post-1.0 | Done |
| F-193 | AI review tour | Board D: Claude's reading order in chapters (read, skim, skip), each step a hunk with a note pinned to its lines and one question, "Step N of M", Previous and Next (also `[` and `]`), and an automatic "Not covered by the tour" chapter. | P2 | Post-1.0 | Done |
| F-200 | Runtime flows with Claude | The two to four key runtime flows of a repository as sequence diagrams on the Architecture view's Flows tab, with failure and retry branches, found by Claude on request (**Find flows with Claude**) after a consent dialog that lists the files and the numbered lines that go (each file can be unchecked) and previews the exact prompt. Git repositories only; the two Analyse with Claude switches turn it off; a short file goes whole only when the lines around what was found cover it from its first line to its last, and the dialog marks it "the whole file"; binary, ignored, secret-looking and submodule files and environment values are never sent, and a prompt that trips the credential rules sends nothing. Every step must name two parts of the model that a link joins and cite lines of the calling part's source, and what does not is dropped and counted; a flow about money, sign-in or a callback with no cited failure path says so; each flow is marked "AI, cited". A participant is a part's card in its kind's colour, hovering one lights its messages and a dot runs along them (Motion), and each step is also a numbered list for screen readers. A result is cached by the exact request, comes back without asking again, and is saved with the model and exported as `sequenceDiagram` blocks ([ADR-0009](../management/decisions/0009-repository-architecture.md); [Flows](desktop-ui.md#flows)). | P2 | Post-1.0 | Done |

## Coverage summary

### By priority

| Priority | Features |
|---|---|
| P0 | 65 |
| P1 | 62 |
| P2 | 42 |
| P3 | 31 |
| **Total** | **200** |

### By target version

| Target version | P0 | P1 | P2 | P3 | Total |
|---|---|---|---|---|---|
| 0.1.0 | 20 | 4 | 0 | 0 | 24 |
| 0.2.0 | 12 | 13 | 4 | 0 | 29 |
| 0.3.0 | 11 | 4 | 1 | 0 | 16 |
| 0.4.0 | 9 | 5 | 3 | 1 | 18 |
| 0.5.0 | 5 | 12 | 4 | 0 | 21 |
| 0.6.0 | 5 | 19 | 11 | 1 | 36 |
| 1.0.0 | 3 | 5 | 4 | 1 | 13 |
| Post-1.0 | 0 | 0 | 15 | 28 | 43 |
| **Total** | **65** | **62** | **42** | **31** | **200** |
