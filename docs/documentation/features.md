# Feature Catalogue

Target features for Gitaverse, derived from the [GitKraken research](../research/gitkraken/README.md).

Columns: **GK tier** = GitKraken licence needed (Free / Pro / Advanced / Business / Enterprise) · **Prio** = our priority · **Target** = target version from the [release plan](../versions/release-plan.md) · **Status** = Planned / In progress / Done.

"Not in GK" marks gaps where GitKraken has no equivalent. Duplicates found across research areas are merged into one entry, which keeps the highest priority. Last updated: 2026-10-31.

## 1. Commit graph & visualisation

Research: 01 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-001 | Commit graph with lanes | Visual commit DAG with coloured branch lanes and merge lines, newest on top, virtualised rows/canvas rendering. | Free | P0 | 0.1.0 | Planned |
| F-002 | WIP node(s) | Synthetic top row for working-directory changes, one per worktree; selecting it opens staging. | Free | P0 | 0.1.0 | Planned |
| F-003 | Configurable graph columns | Branch/Tag, Graph, Message plus optional Author, Date/Time, SHA; reorder/resize, layout saved per repo. | Free | P0 | 0.1.0 | Planned |
| F-004 | Ref labels with PR/worktree indicators | Branch, tag and remote pills with PR, merged-PR and worktree icons; grouping of several refs on one commit. | Free | P0 | 0.1.0 | Planned |
| F-005 | Hide refs | Hide branches, tags, remotes or stashes from the graph (display only), with bulk Hide All / Show All. | Free (public) / Pro | P0 | 0.1.0 | Planned |
| F-006 | Solo refs | Show only explicitly soloed branches/remotes until unsoloed. | Free (public) / Pro | P0 | 0.1.0 | Planned |
| F-007 | Large-repo commit loading controls | Initial commits in graph (GK default 2000), lazy loading and Show All Commits. | Free | P0 | 0.1.0 | Planned |
| F-008 | Avatars or initials | Gravatar/provider avatars on commit nodes, or author initials and generic remote icons. | Free | P1 | 0.1.0 | Planned |
| F-009 | Branch hover highlight | Hovering a ref highlights its commits and dims the rest; toggleable. | Free | P1 | 0.1.0 | Planned |
| F-010 | Multi-commit selection and combined diff | Shift/Ctrl-click a range to view the combined diff (optionally with WIP); basis for multi cherry-pick and patch creation. | Free | P1 | 0.1.0 | Planned |
| F-011 | Stash nodes in graph | Stashes drawn as nodes off their base commit, with bulk hide/show. | Free | P1 | 0.2.0 | Planned |
| F-012 | Smart Branch Visibility | Automatic filter showing HEAD, its target branch and their upstreams (GK 11.10). | Unknown | P1 | 0.6.0 | Planned |
| F-013 | Author/team graph filter | Filter commits by author or team from the Author column; case-insensitive, grouped emails. | Free | P1 | 0.6.0 | Planned |
| F-014 | Compact graph column | Narrower lane layout to reduce the graph's visual width. | Free | P2 | 0.6.0 | Planned |
| F-015 | Ghost branch | Hover/select a commit to show its nearest containing branch; double-click to check it out. | Free | P2 | 0.6.0 | Planned |
| F-016 | Pin branch to left | Keep a chosen branch in the leftmost lane, with a header icon to jump to it. | Unknown | P2 | 0.6.0 | Planned |
| F-017 | Graph minimap / activity strip | Overview strip of the whole graph for fast navigation. GitKraken has none (only a diff minimap). | Not in GK | P2 | 1.0.0 | Planned |
| F-018 | Dim merge commits | De-emphasise merge commits in the graph. | Free | P3 | 0.6.0 | Planned |

## 2. Repository management & navigation

Research: 01, 05, 06, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-019 | Open repository and CLI launcher | Open a local repo via folder picker, Ctrl/Cmd+O or a `gitaverse <path>` shell command. | Free | P0 | 0.1.0 | Planned |
| F-020 | Repository tabs | Multiple repos in draggable tabs with aliases, Ctrl+1-9 / Ctrl+Tab switching, persistence and worktree grouping. Wired so far: Ctrl+1-9 / Ctrl+Tab switching and persistence: every tab (repositories, folders without git, Imagination, new tabs, the demo) reopens in the same order with the same active tab and what each showed, with the window's bounds and layout ([desktop-ui.md](desktop-ui.md#reopening-where-you-left-off)). Dragging tabs, aliases and worktree grouping are pending. | Free | P0 | 0.1.0 | In progress |
| F-021 | New Tab / start screen | Recent and favourite repos with search, plus Open / Clone / Init entry points. | Free | P0 | 0.1.0 | Planned |
| F-022 | Left panel: local/remote branches | Branch folder trees with ahead/behind counts, filter bar (Ctrl/Cmd+Alt+F), search and context actions. | Free | P0 | 0.1.0 | Planned |
| F-023 | Left panel: tags | Lightweight and annotated tags, annotation on hover, checkout of a tag's commit, hide/show all. | Free | P0 | 0.1.0 | Planned |
| F-024 | Left panel: stashes | List of stashes; apply/pop/drop (also several at once) arrive with stash operations. | Free | P0 | 0.1.0 | Planned |
| F-025 | Commit search | Ctrl/Cmd+F search by message, SHA or author. Gitaverse searches full history in the backend (--grep/--author/-S/-G, paths, dates), not just loaded commits. | Free | P0 | 0.1.0 | Planned |
| F-026 | Keyboard graph navigation | J/K/H/L or arrows (J/K only through the lanes the graph shows), Home/End or Shift+H/Shift+L for the branch's first and newest commit, Ctrl+Home/End for the graph's, Ctrl+G Go to branch (branches, remote branches, tags, merged work); shortcut list on Ctrl+/. | Free | P0 | 0.1.0 | In progress |
| F-027 | Commit details panel | Message, author, co-authors, changed files with status icons; in-place amend of the latest commit message. | Free | P0 | 0.1.0 | Planned |
| F-028 | Init repository | Create or reinitialise a repo with optional .gitignore template, licence and README. Wired so far: "Initialize git repository" (default branch, one .gitignore template, README, licence, an optional first commit) from a folder without git (its folder tab, Imagination's History panel, the palette) and the start screen's "Init new"; the folder tab becomes the repository's tab ([desktop-ui.md](desktop-ui.md#folders-without-git)). Reinitialising an existing repository and several .gitignore templates at once are pending (the core's `init.create` takes them). | Free | P1 | 0.2.0 | In progress |
| F-029 | Repository Management screen | Overview of repos, favourites and coloured, reorderable, hideable groups; relocate missing repos. | Free | P1 | 0.6.0 | Planned |
| F-030 | Local workspaces and bulk actions | Named repo groups (manual, synced folder or .code-workspace) with bulk clone/fetch/pull/open/locate/remove. | Free | P1 | 0.6.0 | Planned |
| F-031 | Zoom and fullscreen | Zoom presets/shortcuts (GK 50-300%), fullscreen and panel toggles (Ctrl/Cmd+J/K, Esc). | Free | P1 | 0.6.0 | Planned |

## 3. Diff, file history & blame

Research: 01, 05 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-032 | Diff viewer (Hunk / Inline / Split) | Three switchable diff modes with syntax highlighting and word diff (GK uses Monaco). | Free | P0 | 0.1.0 | Planned |
| F-033 | File History | Per-file commit list that follows renames, with diff per commit; opened from diff, context menu or Ctrl/Cmd+Shift+H. | Free (public) / Pro | P0 | 0.1.0 | Planned |
| F-034 | Blame | Per-line/per-hunk author colouring in File View, sharing the File History view. | Free (public) / Pro | P0 | 0.6.0 | Planned |
| F-035 | Diff/file viewer options | Ignore whitespace, encoding, word wrap, syntax toggle, line numbers, font, tab size, correct CRLF handling. | Free | P1 | 0.1.0 | Planned |
| F-036 | External diff tool integration | Open diffs in Beyond Compare, Kaleidoscope, P4Merge, Araxis, KDiff3, Meld, VS Code or git's diff.tool. | Free | P1 | 0.6.0 | Planned |
| F-037 | File view with Markdown preview | Full file at a commit with blame, plus Code/Preview toggle for Markdown. | Free | P2 | 0.6.0 | Planned |
| F-038 | Diff minimap and change navigation | File minimap with previous/next change arrows in the diff viewer. | Free | P2 | 0.6.0 | Planned |
| F-039 | Image diff | Show image files (including extensionless) in commit diffs. | Free | P2 | 0.6.0 | Planned |
| F-190 | Change map: grouped file tree and composition bar | A commit's, the staged and the unstaged files as a tree by crate, folder and file with `+`/`−` bars, new/deleted/renamed/binary/untracked badges, tests under the code they test, a filter, and a bar splitting the added lines by layer (configurable `ui.diffLayers`), code vs tests or crate. Git only. | Not in GK | P1 | 0.6.0 | Done |

## 4. Working tree, staging & commits

Research: 02 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-040 | Stage/unstage files and all | Single files, multi-selection or all changes; S/U and Ctrl+Shift+S/U shortcuts; literal pathspecs. | Free | P0 | 0.2.0 | Planned |
| F-041 | Hunk and line staging | Stage or unstage individual hunks or selected lines from the diff view. | Free | P0 | 0.2.0 | Planned |
| F-042 | Discard changes | Discard all changes, files, hunks or lines, undoable. | Free | P0 | 0.2.0 | Planned |
| F-043 | Commit | Summary + description fields; Ctrl+Enter to commit, Ctrl+Shift+Enter to stage all and commit. | Free | P0 | 0.2.0 | Planned |
| F-044 | Amend commit | Fold staged changes into HEAD or edit only its message; warn when a force push will be needed. | Free | P0 | 0.2.0 | Planned |
| F-045 | Revert/discard hunk | Revert a single hunk from a commit diff, or discard a hunk in the working directory. | Free | P1 | 0.2.0 | Planned |
| F-046 | Restore file(s) from commit | Restore selected files to their content at a commit, staged. | Free | P1 | 0.2.0 | Planned |
| F-047 | Skip hooks per commit | Checkbox to commit with --no-verify. | Free | P1 | 0.2.0 | Planned |
| F-048 | Commit templates | Read commit.template (repo, then global), edit in preferences, auto-apply and strip comment lines. | Free | P1 | 0.2.0 | Planned |
| F-049 | GPG commit/tag signing | Pick or generate a GPG key, set the GPG program, sign commits and tags by default. | Free | P1 | 0.2.0 | Planned |
| F-050 | SSH commit signing | gpg.format=ssh with a .pub key and allowed_signers file (GK: Git Executable backend only). | Free | P1 | 0.2.0 | Planned |
| F-051 | .gitignore management | Ignore by file, extension or directory; Ignore and Stop Tracking. Gitaverse adds nested .gitignore and .git/info/exclude. | Free | P1 | 0.2.0 | Planned |
| F-052 | Commit and push | Option to push immediately after committing. | Free | P1 | 0.3.0 | Planned |
| F-053 | Co-author trailers | Co-authored-by trailers in commit messages, shown in history. | Free | P2 | 0.2.0 | Planned |
| F-054 | Signature verification badge | Badge next to the SHA with GOODSIG/BADSIG/EXPSIG status on hover. | Free | P2 | 0.2.0 | Planned |

## 5. Branches, tags & stashes

Research: 02 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-055 | Create/checkout/rename/delete branch | Create from any commit (Ctrl+B), double-click checkout (optionally bringing changes), rename, delete local/remote/both, bulk delete. | Free | P0 | 0.2.0 | Planned |
| F-056 | Upstream tracking and ahead/behind | Set/unset/track upstream branch from the context menu; ahead/behind counts. | Free | P0 | 0.2.0 | Planned |
| F-057 | Lightweight and annotated tags | Create tag or annotated tag at a commit, annotate an existing tag, annotation tooltips. | Free | P0 | 0.2.0 | Planned |
| F-058 | Stash, apply, pop, drop | Toolbar stash/pop, named stashes, apply/pop/drop one or several stashes. | Free | P0 | 0.2.0 | Planned |
| F-059 | Partial stash and single-file apply | Stash only selected files; apply one file from a stash. | Free | P1 | 0.2.0 | Planned |
| F-060 | Stash management | Edit stash message, delete, hide or show stashes. | Free | P2 | 0.2.0 | Planned |
| F-061 | Tag rename / move | Rename or move a tag. Missing in GitKraken (only fast-forward). | Not in GK | P2 | 0.2.0 | Planned |

## 6. History safety: reset, revert, undo

Research: 02, 03, 05 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-062 | Reset soft/mixed/hard | Reset a branch to a commit from the context menu or by dragging the branch label onto a commit. | Free | P0 | 0.2.0 | Planned |
| F-063 | Revert commit | Create an inverse commit for published history. | Free | P0 | 0.2.0 | Planned |
| F-064 | Undo / redo of git actions | GK: single-level undo for checkout, commit, discard, branch delete, remote removal, reset, rebase family, cherry-pick. Gitaverse: multi-level persistent journal on reflog and snapshot refs, extended to rewrites in 0.4.0. | Free (public) / Pro | P1 | 0.2.0 | Planned |

## 7. Worktrees, submodules, LFS, hooks & Gitflow

Research: 01, 02, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-065 | Git hooks | Run .git/hooks, core.hooksPath or a per-repo path (pre-commit, commit-msg, post-commit, pre-push, post-merge, post-rewrite); non-zero exit blocks. | Free | P0 | 0.2.0 | Planned |
| F-066 | Worktrees | Create, open (also in new tab), lock/unlock, remove (optionally with branch); WIP node per worktree, grouped tabs, inherited hide/solo. | Free (public) / Pro | P1 | 0.2.0 | Planned |
| F-067 | Submodules | List (alphabetical), add, init, update, open as repo, delete; auto-update preference and init prompt on clone. Gitaverse adds a proper removal flow. | Free | P1 | 0.2.0 | Planned |
| F-068 | Git LFS | Init, track patterns, LFS badges, pull/prune, auto-pull after clone; batched commands with real progress; lock UI (missing in GK). | Free (public) / Pro | P1 | 0.3.0 | Planned |
| F-069 | Gitflow | Init with branch names/prefixes, Gitflow panel, start/finish feature/release/hotfix, tag prefix and message. | Free (public) / Pro | P2 | 0.4.0 | Planned |
| F-070 | Repo maintenance / health action | One-click git maintenance, gc, commit-graph write and LFS prune, with results shown. | Free | P2 | 1.0.0 | Planned |

## 8. Remotes, transport & authentication

Research: 04, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-071 | Private repository access | Open, push and pull private remotes. GitKraken's free tier allows only local repos and public remotes. | Pro | P0 | 0.3.0 | Planned |
| F-072 | Clone (shallow / sparse / blobless) | Clone from URL or integration picker; depth, since date, single branch, custom flags, sparse paths, blobless. | Free (private: Pro) | P0 | 0.3.0 | Planned |
| F-073 | Fetch / Fetch All | Fetch one or all remotes and refresh ahead/behind counts. | Free | P0 | 0.3.0 | Planned |
| F-074 | Auto-fetch | Background fetch on a configurable interval (0-60 min, 0 = off). | Free | P0 | 0.3.0 | Planned |
| F-075 | Pull modes | Fast-forward if possible, fast-forward only, rebase (with autostash); default stored in git config (pull.rebase, pull.ff). | Free | P0 | 0.3.0 | Planned |
| F-076 | Push with upstream creation | Push current branch; prompt for remote and branch name when no upstream exists. | Free | P0 | 0.3.0 | Planned |
| F-077 | Force push (with lease) | Offered after a non-fast-forward rejection with a warning; Gitaverse uses --force-with-lease. | Free | P0 | 0.3.0 | Planned |
| F-078 | Push/delete tags and remote branches | Push one or all tags; delete remote branches/tags (local, remote or both) from context menus. | Free | P0 | 0.3.0 | Planned |
| F-079 | Remote management | Add (URL or provider fork list), edit, rename, remove and hide remotes. | Free | P0 | 0.3.0 | Planned |
| F-080 | HTTPS credential handling | Prompt for username/password or token; use git credential helpers / GCM; Forget All Credentials. | Free | P0 | 0.3.0 | Planned |
| F-081 | SSH keys and agent | Generate/select SSH keys, use the system agent (OpenSSH on all OSes, Pageant), honour ~/.ssh/config (GK does not). | Free | P0 | 0.3.0 | Planned |
| F-082 | Auto-prune | Remove stale remote-tracking refs during fetch. | Free | P1 | 0.3.0 | Planned |
| F-083 | Drag-and-drop push | Drag a local branch onto a remote branch to push. | Free | P1 | 0.3.0 | Planned |
| F-084 | Proxy and custom CA certificates | Proxy credentials and settings, self-signed / custom CA certificates. | Free | P2 | 0.3.0 | Planned |

## 9. Merge, rebase, cherry-pick & conflicts

Research: 03, 06 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-085 | Merge branch | Merge a branch into the checked-out branch; merge commit or fast-forward per settings. | Free | P0 | 0.4.0 | Planned |
| F-086 | Fast-forward | 'Fast-forward X to Y' when the target is an ancestor. | Free | P0 | 0.4.0 | Planned |
| F-087 | Rebase branch onto branch | Replay current branch onto a target, pausing on conflicts with continue/skip/abort. | Free | P0 | 0.4.0 | Planned |
| F-088 | Interactive rebase editor | Visual pick/reword/squash/drop with drag reorder and P/S/R/D keys. Gitaverse adds fixup, edit, exec, --rebase-merges and root, CLI-compatible. | Free (public) / Pro | P0 | 0.4.0 | Planned |
| F-089 | Cherry-pick single commit | Right-click a commit or branch to cherry-pick onto the current branch. | Free | P0 | 0.4.0 | Planned |
| F-090 | In-progress operation banner | Persistent banner during merge/rebase/cherry-pick with conflicted files and Continue/Skip/Abort. | Free | P0 | 0.4.0 | Planned |
| F-091 | Quick resolve: take current/incoming | Take the whole current or incoming version of a conflicted file; sides labelled by branch name. | Free | P0 | 0.4.0 | Planned |
| F-092 | 3-pane merge tool | Current and incoming panes over a live output pane; hunk/line checkboxes, base toggle, conflict navigation, search. | Free | P0 | 0.4.0 | Planned |
| F-093 | Editable merge output | Type freely in the merged output pane, save and mark resolved. | Pro | P0 | 0.4.0 | Planned |
| F-094 | Drag-and-drop merge/rebase | Drag a branch label onto another for fast-forward, merge, rebase, interactive rebase or create PR. | Free | P1 | 0.4.0 | Planned |
| F-095 | Reword / drop commit from graph | Edit a message or drop a commit from the context menu; descendants rebased automatically. | Free | P1 | 0.4.0 | Planned |
| F-096 | Multi-commit cherry-pick | Cherry-pick several commits through the interactive editor (reorder, squash, reword, drop). | Free | P1 | 0.4.0 | Planned |
| F-097 | External merge tool integration | Honour git merge.tool with presets (Beyond Compare, KDiff3, P4Merge, Araxis, Meld, VS Code). | Free | P1 | 0.4.0 | Planned |
| F-098 | Conflict prevention (target branch) | Background check against target branches via `git merge-tree --write-tree` after each fetch; offers rebase/merge. | Pro | P1 | 0.4.0 | Planned |
| F-099 | Squash merge | Stage all source-branch changes without committing so the user writes one commit. | Free | P2 | 0.4.0 | Planned |
| F-100 | Rebase commit range / onto commit | Rebase a selected range or pivot commit onto a branch; 'Rebase onto this commit'. | Free | P2 | 0.4.0 | Planned |
| F-101 | Word wrap in merge panels | Toggle word wrap in diff and merge-conflict panels. | Free | P3 | 0.4.0 | Planned |

## 10. Hosting integrations & pull requests

Research: 04, 06 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-102 | GitHub.com integration | Connect (OAuth/PAT), browse repos, clone, fork, create repo, add remote from forks, PRs and issues. | Free (public) / Pro | P0 | 0.5.0 | Planned |
| F-103 | GitLab.com integration | Connect, repos, clone, fork, create repo, merge requests, issues, SSH key upload. | Free (public) / Pro | P0 | 0.5.0 | Planned |
| F-104 | Create pull request | Via drag-and-drop, context menu or + button; title, description, reviewers, assignees, labels, conflict warning. | Free (public) / Pro | P0 | 0.5.0 | Planned |
| F-105 | PR list panel | Left-panel PR list with My/All/custom filters, CI and review-state icons, hover details. | Free (public) / Pro | P0 | 0.5.0 | Planned |
| F-106 | Checkout PR (incl. new worktree) | Check out a PR branch, including from forks or hidden remotes, optionally into a new worktree. | Free / Pro (worktree) | P0 | 0.5.0 | Planned |
| F-107 | Bitbucket Cloud integration | Connect, repo list, clone, PRs, SSH key copy. | Free (public) / Pro | P1 | 0.5.0 | Planned |
| F-108 | Azure DevOps integration | OAuth/PAT connect, repos, clone, create repo, PRs with reviewers, SSH. | Pro | P1 | 0.5.0 | Planned |
| F-109 | GitHub Enterprise Server integration | GitHub features against a self-hosted host with a PAT. | Advanced | P1 | 0.5.0 | Planned |
| F-110 | GitLab Self-Managed integration | GitLab features against a self-hosted host with a PAT. | Advanced | P1 | 0.5.0 | Planned |
| F-111 | Multiple accounts per provider | Several accounts per provider, matched to remotes by host/owner (GK needs separate profiles). | Pro | P1 | 0.5.0 | Planned |
| F-112 | Per-integration SSH key upload | Generate an SSH key and upload it to the provider, or copy it. | Free (public) / Pro | P1 | 0.5.0 | Planned |
| F-113 | PR templates and drafts | Fill description from the repo's PR template; submit draft PRs. | Free (public) / Pro | P1 | 0.5.0 | Planned |
| F-114 | PR detail view and merge | Edit metadata, read/reply to comments, check out, build status, merge (merge/squash/rebase) on all providers. | Free (public) / Pro | P1 | 0.5.0 | Planned |
| F-115 | View changes in PR | Full PR diff from a right-click on a PR or branch. | Free (public) / Pro | P1 | 0.5.0 | Planned |
| F-116 | PR code review and suggestions | Native in-app review with comments and suggested changes on all providers (GK moved review to gitkraken.dev in 12.3). | Pro | P1 | 0.5.0 | Planned |
| F-117 | Bitbucket Data Center integration | Repos, PRs and SSH against a self-hosted Bitbucket with a PAT. | Advanced | P2 | 0.5.0 | Planned |
| F-118 | Gitea / Forgejo integration | Repos, PRs and issues for Gitea/Forgejo hosts (in our release plan; not offered by GK). | Not in GK | P2 | 0.5.0 | Planned |
| F-119 | Merged PR pill and CI status | Merged-PR indicator on branches and CI status icons that open the CI page. | Free (public) / Pro | P2 | 0.5.0 | Planned |
| F-120 | Deep-link URL handler | Open a repo, commit or PR in the app from web links via a custom protocol. | Free | P2 | 1.0.0 | Planned |
| F-121 | Stacked PRs | Create PRs targeting another PR's branch, with stack position in header and graph. | Pro | P2 | Post-1.0 | Planned |
| F-122 | Azure DevOps Server integration | On-premises Azure DevOps hosting integration. | Advanced | P3 | Post-1.0 | Planned |

## 11. Issue trackers & Launchpad

Research: 04, 06 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-123 | GitHub/GitLab Issues | List, filter (native syntax), preview, create, edit, branch from and open issues. | Free (view) / Pro | P1 | 0.5.0 | Planned |
| F-124 | Branch from issue | Create a branch named from the issue via a naming template; tracker icon on the branch label. | Pro | P1 | 0.5.0 | Planned |
| F-125 | Default issue tracker per repo | Set the default tracker for one or all repos. | Free | P2 | 0.5.0 | Planned |
| F-126 | Launchpad (local) | Unified inbox of PRs, issues and WIP across a workspace with filters, status-bar summary and checkout/worktree/merge actions; local state only. | Pro | P1 | 0.6.0 | Planned |
| F-127 | WIP view | List workspace repos with uncommitted changes. | Pro | P1 | 0.6.0 | Planned |
| F-128 | Jira Cloud integration | JQL filters with autocomplete, create, edit, change status, assign, comment, branch from issue. | Pro (Community view-only) | P2 | Post-1.0 | Planned |
| F-129 | Team Launchpad | Teammates' PRs and issues, filterable by contributor. | Advanced | P2 | Post-1.0 | Planned |
| F-130 | Launchpad pin/snooze and saved views | Pin items, snooze them, save named filter views (stored locally, not cloud). | Pro | P3 | Post-1.0 | Planned |
| F-131 | Jira Data Center integration | Jira features via PAT against on-premises Jira. | Advanced | P3 | Post-1.0 | Planned |
| F-132 | Trello integration | View, filter, create, edit cards; branch from card. | Pro (Community view-only) | P3 | Post-1.0 | Planned |
| F-133 | Azure DevOps work items | ADO work items as an issue provider. | Pro | P3 | Post-1.0 | Planned |

## 12. Productivity, UX & customisation

Research: 05, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-134 | Command Palette | Fuzzy, context-aware launcher (Ctrl/Cmd+P) for commands, files, branches, repos, worktrees, profiles and settings, on one command registry. | Free | P0 | 0.6.0 | Planned |
| F-135 | Keyboard shortcuts | Full shortcut set (~50 in GK) for staging, committing, panels and tabs; GK-compatible defaults. | Free | P0 | 0.6.0 | Planned |
| F-136 | Built-in themes | Light, dark and high-contrast, switchable from preferences or palette. | Free | P0 | 0.6.0 | Planned |
| F-137 | Open in external terminal / file manager | Alt/Opt+T and Alt+O open the OS terminal or file manager at the repo; custom terminal command template. | Free | P0 | 0.6.0 | Planned |
| F-138 | Customisable keybindings | VS Code-style keybindings.json to rebind any shortcut (GK has no remapping). | Not in GK | P1 | 0.6.0 | Planned |
| F-139 | Custom themes | Open JSONC / CSS-variable theme files with live reload (GK disabled custom themes in 11.8.0). | Unknown (disabled) | P1 | 0.6.0 | Planned |
| F-140 | System theme sync | Follow OS light/dark setting. | Free | P1 | 0.6.0 | Planned |
| F-141 | Multiple profiles | Separate identity, integrations, preferences, tabs and avatar per profile; optional global .gitconfig sync. Wired so far: the active profile's editor (title-bar profile button: display name, git name, email, SSH key pair (separate private and public key fields with a file picker and the keys of `~/.ssh`) and signing (SSH key or GPG key id, with `gpg.format`), "Use this identity for git") and the global git config sync; the first profile is seeded from the global git identity, and an untouched "Default" profile adopts it. Switching and creating profiles in the window are pending (the `profiles.*` API exists). | Pro | P1 | 0.6.0 | In progress |
| F-142 | UI customisation | Date/time locale, initials vs avatars, notification position, hide optional panels. | Free | P1 | 0.6.0 | Planned |
| F-143 | External editor integration | Configure an external IDE/editor; detected editors offered in the palette. | Free | P1 | 0.6.0 | Planned |
| F-144 | Built-in code editor | Edit files in-app with save, Save and stage, encoding, search, Markdown preview. | Pro (Community: public/local) | P2 | 0.6.0 | Planned |
| F-145 | Integrated terminal | Multi-tab terminal per repo/worktree (xterm.js) with git autocomplete and drag-drop paths. | Pro (Community: public/local) | P2 | 0.6.0 | Planned |
| F-146 | Notifications | In-app toasts and desktop notifications, configurable position; no marketing notifications. | Free | P2 | 0.6.0 | Planned |
| F-147 | Onboarding (no account) | First-run flow: identity, git detection, optional provider connection; no sign-in required. | Free | P2 | 1.0.0 | Planned |
| F-148 | Logs & diagnostics | Activity, error and performance logs, extended logging, in-app release notes. Wired so far: in-app release notes in plain language, "What's new in Gitaverse" after an update ([desktop-ui.md](desktop-ui.md#whats-new)). | Free | P3 | 1.0.0 | Planned |
| F-194 | Imagination sketchbook | A drawing space per repository in its own tab (toolbar, palette, Ctrl+Shift+D): pen (pressure on X11) or mouse, pencil, ink, marker, airbrush and eraser, layers, pan, zoom, rotation and a symmetry ruler, and a gallery of drawings grouped into ideas, stored as diff-friendly vector JSON in the repository's committed `.imagination/` folder ([imagination.md](imagination.md)). Each drawing's git history (commits following renames, thumbnails, a visual compare of any two versions, restore as an undoable uncommitted change, commit counts and "Uncommitted" badges in the gallery), drawings and PNG images as pictures in the diff pane with "Open in Imagination", a paint bucket stored as a vector fill, and PNG export at 1× or 2×. Pen-only use: hand, zoom and rotate tools, a navigation puck, barrel-button pan and zoom, pinch, a pressure curve, per-brush smoothing and dynamics kept as presets (`ui.imagination`). The pencil follows pen pressure: a light touch is faint and grainy (only the paper's ridges), a firm one solid black, half to full width. It also works in a folder without git (a folder tab), where the History panel offers to initialise git instead. | Not in GK | P2 | 0.6.0 | Done |

## 13. Platform, packaging & performance

Research: 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-149 | Git CLI backend | All mutations through the real git binary (hooks, signing, filters, LFS, SSH config) with explicit flags (--no-color, --no-ext-diff, fixed prefixes); a library only for profiled read paths. | Free | P0 | 0.1.0 | Planned |
| F-150 | No-account / offline operation | Full use with no sign-in and no internet; commercial use allowed (GK: paid On-Premise Serverless only). | Enterprise | P0 | 0.1.0 | Planned |
| F-151 | Cross-platform desktop app | Installers for Windows 10+, macOS 12+ (Intel/Apple Silicon) and major Linux distros. | Free | P0 | 1.0.0 | Planned |
| F-152 | Linux packaging | deb, rpm, tar.gz plus Flatpak (Flathub), AppImage and AUR (GK has none of the latter). | Free | P0 | 1.0.0 | Planned |
| F-153 | Large-repo performance tuning | Published benchmarks and memory budget: commit-graph, fsmonitor, porcelain v2 debounced status, batched LFS, virtualised graph. | Free | P0 | 1.0.0 | Planned |
| F-154 | ARM64 builds | Native ARM builds for macOS, Windows and Linux. | Free | P1 | 1.0.0 | Planned |
| F-155 | Bundled Git | Ship a pinned git binary with an option to use the system git. | Free | P1 | 1.0.0 | Planned |
| F-156 | Accessibility | ARIA-accessible commit graph, screen-reader support, keyboard-only operation (GK documents none). | Free | P1 | 1.0.0 | Planned |
| F-157 | Opt-in telemetry | Telemetry off by default and documented. | Free | P1 | 1.0.0 | Planned |
| F-158 | Auto-update | In-app updater on Windows and macOS; package-manager updates on Linux. | Free | P1 | 1.0.0 | Planned |
| F-159 | Companion CLI | CLI for opening repos and multi-repo work items (GK `gk`: work items, terminal graph, AI commands). | Free | P2 | Post-1.0 | Planned |

## 14. Team, cloud & enterprise

Research: 06, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-160 | Patch sharing (Cloud Patches alternative) | Share staged changes or commits without a branch/PR; Gitaverse uses format-patch / bundles instead of a cloud. | Pro | P2 | Post-1.0 | Planned |
| F-161 | Org AI / security controls | Org-wide AI on/off, provider allow/deny lists, enforced keys and endpoints (policy file in Gitaverse). | Advanced | P2 | Post-1.0 | Planned |
| F-162 | Shared workspaces (Cloud Workspaces alternative) | Team-shareable workspaces built from a provider org/project; plain workspace files in Gitaverse. | Pro | P3 | Post-1.0 | Planned |
| F-163 | Code Suggest | Suggest edits anywhere in a repo on a PR; recipient applies them locally. | Pro | P3 | Post-1.0 | Planned |
| F-164 | Team conflict detection | Warn about overlapping edits with teammates' unmerged commits (metadata only). | Advanced | P3 | Post-1.0 | Planned |
| F-165 | Automations | Webhook-driven rules on PR/issue events that notify, assign, label, comment or close. | Advanced | P3 | Post-1.0 | Planned |
| F-166 | Insights / DORA metrics | Deploy frequency, lead time, MTTR, defect rate, PR cycle time dashboards. | Business | P3 | Post-1.0 | Planned |
| F-167 | Web companion app | Browser hub for Launchpad, workspaces, patches and review (GK: gitkraken.dev). | Free | P3 | Post-1.0 | Planned |
| F-168 | Editor extension (GitLens-like) | VS Code extension sharing workspaces and Launchpad with the desktop app. | Free | P3 | Post-1.0 | Planned |
| F-169 | Browser extension | 'Open in Gitaverse' buttons on GitHub/GitLab/Bitbucket/ADO pages. | Free | P3 | Post-1.0 | Planned |
| F-170 | Account sign-in and synced integrations | GK: browser sign-in and cross-device integration sync. Gitaverse: local keychain tokens, optional settings sync. | Free (account) | P3 | Post-1.0 | Planned |
| F-171 | Organisations and roles | Owner/Admin/User/Billing roles, invites, seat management. | Pro | P3 | Post-1.0 | Planned |
| F-172 | Teams | Member groups inside an org that share workspaces. | Pro | P3 | Post-1.0 | Planned |
| F-173 | SSO (SAML 2.0) | SAML SSO with Okta, Entra ID, Google, Ping, enforced per domain. | Advanced | P3 | Post-1.0 | Planned |
| F-174 | Multi-domain SSO | SSO and domain control across several email domains. | Business | P3 | Post-1.0 | Planned |
| F-175 | Audit logs | Security audit logging for the organisation. | Enterprise | P3 | Post-1.0 | Planned |
| F-176 | On-Premise licensing | Self-hosted licence server or air-gapped edition (not needed for an OSS client). | Enterprise | P3 | Post-1.0 | Planned |

## 15. AI & agents (opt-in, bring-your-own-key)

Research: 03, 05, 06, 07 (see [research index](../research/gitkraken/README.md)).

| ID | Feature | Description | GK tier | Prio | Target version | Status |
|---|---|---|---|---|---|---|
| F-177 | AI provider settings / BYOK | OpenAI-compatible, Anthropic, Gemini, Azure or local (Ollama, LM Studio); model per feature; unmetered. Done for Anthropic only ("Analyse with Claude", ADR-0007): by default through the Claude Code CLI with the user's own login (no key), or with an API key from `ANTHROPIC_API_KEY` or the OS keychain (never plain text), chosen by `analysis.backend`, model and effort settings, a global and a per-repository switch, and the "Claude analysis settings" dialog (masked key field, Save and Clear, effort, confirmation rules, cache). Other providers are not started. | Pro | P2 | Post-1.0 | In progress |
| F-178 | AI custom instructions | Prompt additions per AI feature (commit, explain, stash, PR, conflicts, composer). | Pro | P2 | Post-1.0 | Planned |
| F-179 | AI commit message generation | Summary and body from staged changes, also when amending. | Pro | P2 | Post-1.0 | Planned |
| F-180 | AI explain commits | Natural-language summary of one or more selected commits. A commit's impact map (F-191), gained / lost ledger (F-192) and review tour (F-193) from Claude, every claim tied to deterministic evidence (ADR-0007). Several commits at once are not yet. | Pro | P2 | Post-1.0 | In progress |
| F-181 | AI conflict resolution | Suggested resolutions with per-hunk explanation and confidence; never auto-stages. | Pro | P2 | Post-1.0 | Planned |
| F-182 | AI explain branch / working changes | Summarise a branch since its base, or uncommitted changes. The staged and unstaged changes can be analysed like a commit, with the same boards (ADR-0007); a branch since its base is not yet. | Pro | P3 | Post-1.0 | In progress |
| F-183 | AI stash message | Editable stash message generated from changes. | Pro | P3 | Post-1.0 | Planned |
| F-184 | AI PR title and description | PR text following PR templates, for all providers. | Pro | P3 | Post-1.0 | Planned |
| F-185 | AI Commit Composer | Group WIP or recompose a commit range into logical commits, with preview and undo. | Pro | P3 | Post-1.0 | Planned |
| F-186 | AI usage display | Local token/cost usage per provider (GK: weekly credit gauge, BYOK still uses credits). Per analysis: the estimate before sending (consent dialog, Analyse button tooltip), then the tokens (exactly counted input on the API backend), the cost (reported by Claude Code, or an estimate on the API backend) and the model and backend that answered in the boards' footer; a charged failure shows its real cost. No running total yet. | Pro | P3 | Post-1.0 | In progress |
| F-187 | Agent Sessions view | Dashboard of coding-agent CLI sessions (Claude Code, Codex, Copilot CLI, Cursor, OpenCode) per worktree with live status. | Pro | P3 | Post-1.0 | Planned |
| F-188 | Agent session from issue | Create branch + worktree from an issue and launch a coding agent with its context. | Pro | P3 | Post-1.0 | Planned |
| F-189 | MCP server | Expose Gitaverse/git tools to MCP clients (GK: `gk mcp`). | Pro | P3 | Post-1.0 | Planned |
| F-191 | AI impact map | Board B of "Analyse with Claude": the changed files by layer with their changed symbols, links between them from deterministic evidence (approximate links dashed), unchanged code a text match found as dashed candidates with a popover, and Claude's chains of effect step by step; an accessible "Impact list" carries the same content; at most 80 nodes and 200 links drawn, the rest listed. | Not in GK | P2 | Post-1.0 | Done |
| F-192 | AI gained / lost ledger | Board C: what a change gained, lost (with its replacement), changed (before → after) and needs a human look ("Looks right" / "Open issue" marks, never preset), the removed public symbols listed from the code, the verdict as "AI opinion" beside deterministic signals, and "Copy as PR notes" (escaped: no links, HTML or mentions). | Not in GK | P2 | Post-1.0 | Done |
| F-193 | AI review tour | Board D: Claude's reading order in chapters (read, skim, skip), each step a hunk with a note pinned to its lines and one question, "Step N of M", Previous and Next (also `[` and `]`), and an automatic "Not covered by the tour" chapter. | Not in GK | P2 | Post-1.0 | Done |

## Coverage summary

### By priority

| Priority | Features |
|---|---|
| P0 | 65 |
| P1 | 58 |
| P2 | 40 |
| P3 | 31 |
| **Total** | **194** |

### By target version

| Target version | P0 | P1 | P2 | P3 | Total |
|---|---|---|---|---|---|
| 0.1.0 | 20 | 4 | 0 | 0 | 24 |
| 0.2.0 | 12 | 13 | 4 | 0 | 29 |
| 0.3.0 | 11 | 4 | 1 | 0 | 16 |
| 0.4.0 | 9 | 5 | 3 | 1 | 18 |
| 0.5.0 | 5 | 12 | 4 | 0 | 21 |
| 0.6.0 | 5 | 15 | 10 | 1 | 31 |
| 1.0.0 | 3 | 5 | 4 | 1 | 13 |
| Post-1.0 | 0 | 0 | 14 | 28 | 42 |
| **Total** | **65** | **58** | **40** | **31** | **194** |
