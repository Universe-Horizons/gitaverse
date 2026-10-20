# Local Git operations

Purpose: a list of GitKraken Desktop's local, single-repository Git operations, to set the feature scope and priorities for Git-Averse.

> Researched 2026-10-20 against GitKraken Desktop 12.x (latest listed: 12.6.0; bundled Git 2.54.0 since 12.3.1).

## Summary

GitKraken Desktop does most local Git work from two places: the **Commit Graph**, where you right-click commits, branches and tags, and the **Commit Panel**, which opens when you select the `// WIP` node. The core local workflow runs on every tier, and none of it needs an account for local repos: stage, commit, amend, branch, tag, stash, discard, reset and revert. The paid tiers gate by **repository type**, not by operation. Free covers local repos and public remotes only. Pro and above unlock private and hosted repos. The pricing table also marks some features as "public repos only" on Free: **Gitflow, Git LFS, worktrees, undo/redo, interactive rebase/cherry-pick, diff editing, file history/blame, and hiding/soloing**.

What changed recently (2025–2026):
- **Undo/redo** now covers rebases, interactive rebase, multi-commit cherry-pick, drop/reword and AI compose (11.7/11.8, Dec 2025). Many fixes for edge cases followed in 12.x, including detached HEAD, dropping HEAD with a dirty tree, and undoing a discard of staged files.
- **Worktrees** are now central. 12.0 (Apr 2026) added the Agent Sessions View with one card per worktree. Later releases added a WIP node per worktree in the graph (12.3), "Remove worktree and delete branch" (12.1), worktree tab grouping (12.4.1), and inherited view settings (12.1).
- **AI** writes commit messages and stash messages (11.1, May 2025). "Compose/Recompose commits with AI" now keeps original authors and adds co-authors (12.5).
- **SSH commit signing** is supported, but only through the experimental *Git Executable* backend.
- Recent fixes worth learning from: staging pathspec-glob bugs with names containing `[` or `*` (12.5), `.gitignore` escaping of backslashes (12.6), file/dir name collisions (12.1.2, 12.6), and rename detection (12.6).

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| WIP node / working-tree status | A `// WIP` pseudo-commit at the top of the graph opens the Commit Panel, which lists unstaged and staged files | Free | P0 | 12.3 adds one WIP node per worktree with changes |
| Stage/unstage file | Stage or unstage one file from the hover button or context menu, with multi-select | Free | P0 | Shortcuts: `S` / `U` on the open file |
| Stage/unstage all | Stage all or unstage all changes | Free | P0 | Ctrl/Cmd+Shift+S, Ctrl/Cmd+Shift+U |
| Stage/unstage hunk | Stage or unstage a hunk from the diff view | Free | P0 | Hunk buttons in the diff header |
| Stage selected lines | Select lines in the diff, right-click and choose "Stage selected lines" | Free | P0 | Unstage lines from the staged diff too |
| Discard changes | Discard all, selected files, a hunk or lines. Trash icon on WIP | Free | P0 | Can be undone in GitKraken (it snapshots first) |
| Commit | Summary + description fields, Commit button, Ctrl/Cmd+Enter | Free | P0 | Ctrl/Cmd+Shift+Enter = stage all + commit |
| Commit and push | "Push after committing" option | Free | P1 | |
| Amend previous commit | "Amend" checkbox adds staged changes to HEAD. You can also edit only the message ("Update Message" / "Cancel Amend") | Free | P0 | Warns that a pushed commit needs a force push |
| Co-authors | `Co-authored-by:` trailers, shown in history | Free | P2 | Add a picker UI |
| Skip hooks for this commit | Checkbox that runs commit with `--no-verify` | Free | P1 | |
| Commit templates | Reads `commit.template` (repo, then global). Edit it in Preferences > Commit and save to `.git/gkcommittemplate.txt`. Options to auto-apply and strip `#` lines | Free | P1 | |
| AI commit / stash message | Generates a summary and description from staged changes | Free (limited credits) / Pro+ | P3 | Users report quality regressions |
| Compose commits with AI | Splits or recomposes working changes into several commits | Pro+ (AI credits) | P3 | Can be undone |
| GPG commit signing | Pick or generate a GPG key, set the GPG program path, sign commits and tags by default | Free | P1 | Badge shows GOODSIG/BADSIG/EXPSIG/etc. |
| SSH commit signing | `gpg.format=ssh`, choose a `.pub` key, set the `allowed_signers` file | Free (needs experimental Git Executable) | P1 | GitHub and GitLab verify. Bitbucket does not |
| Signature verification badge | Badge next to the SHA in the commit panel, with details on hover | Free | P2 | |
| Create branch | "Create branch here" on any commit, Ctrl/Cmd+B, inline name entry | Free | P0 | Fixed in 12.3.1 for commits outside the graph |
| Checkout branch | Double-click a branch label in the graph or Left Panel, or use the context menu | Free | P0 | Auto-selects WIP after checkout (12.3) |
| Rename branch | Context menu or Command Palette "Rename Branch" | Free | P0 | |
| Delete branch | Delete the local branch, the remote branch, or both. Multi-select deletes in bulk. Can be undone | Free | P0 | Must not be the current branch |
| Upstream tracking | Set or change upstream. Ahead/behind counts | Free | P0 | Little documented. Pull, push and fast-forward cover it |
| Pin branch / Smart Branch Visibility | Pin a branch (e.g. main) to the left. Show only relevant branches | Free | P2 | Hide/solo is public-only on Free |
| Lightweight tag | "Create tag here" | Free | P0 | |
| Annotated tag | "Create annotated tag here", or annotate an existing tag. Message appears as a tooltip | Free | P0 | |
| Push/delete tags | Push a tag. Delete it locally, on the remote, or both | Free | P0 | No rename (delete and recreate). Can only move by fast-forward |
| Tag navigation | Double-click a tag to jump to its commit. Hide/show all tags, filter | Free | P2 | |
| Stash | Toolbar Stash button, named from the WIP field. Stashes appear as nodes in the graph | Free | P0 | |
| Partial stash | Stash only the selected staged files ("Stash file") | Free | P1 | `git stash push -- <paths>` |
| Apply / pop stash | Apply keeps the stash, Pop removes it. Toolbar Pop for the latest | Free | P0 | Also apply a single file from a stash |
| Edit stash message / delete / hide | Rename the stash message, delete, hide one or all | Free | P2 | Renaming needs a drop and re-store |
| Reset soft/mixed/hard | Right-click a commit and choose "Reset <branch> to this commit", or drag a branch | Free | P0 | Can be undone |
| Revert commit | Creates an inverse commit | Free | P0 | |
| Restore file from commit | Restores the selected files to their content at a commit and stages them | Free | P1 | `git restore --source=<sha> --staged --worktree` |
| Undo / redo | Ctrl/Cmd+Z, Ctrl/Cmd+Y or Ctrl/Cmd+Shift+Z. Covers checkout, commit, discard, delete branch, remove remote, reset, rebase family | Free for public repos; Pro+ for private | P1 | Main selling point. Only the most recent action |
| Worktrees | Create from a branch, open (also in a new tab), lock/unlock, remove, or remove and delete the branch | Free for public repos; Pro+ for private | P1 | Since 10.5. Heavily expanded in 12.x for AI agents |
| Agent Sessions View | Worktree cards showing branch, dirty state, ahead/behind and a merged-PR pill | Pro+ (public on Free) | P3 | 12.0, Apr 2026 |
| Submodules | Add (URL + path), initialize, update, open (drill in), delete. Auto-update preference | Free | P1 | No subtree support |
| Git LFS | Initialize, track patterns (UI or `.gitattributes`), LFS badge on files, pull, prune. Auto-pull after clone | Free for public repos; Pro+ for private | P2 | No lock/unlock UI documented. Performance complaints |
| Git hooks | Runs `.git/hooks` or `core.hooksPath`, with a per-repo custom path. Covers pre-commit, commit-msg, post-commit, pre-push, post-merge, post-rewrite | Free | P0 | A non-zero exit blocks the action. Warns about non-executable hooks |
| Gitflow | Initialize (creates main/develop), prefixes, tag prefix, Gitflow panel, start/finish feature, release and hotfix | Free for public repos; Pro+ for private | P2 | Finish feature can rebase first. Finish release asks for a tag message |
| .gitignore management | Right-click to ignore by file, extension or directory. "Ignore and Stop Tracking" | Free | P1 | Writes only the root `.gitignore`. Nested ones are not parsed |
| .gitignore templates at init | Pick a template when creating a repo | Free | P2 | Covered in the repo management area |
| Command Palette | Ctrl/Cmd+P runs any of the actions above | Free | P1 | |

## Feature details

### Staging (files, hunks, lines)
- **Entry point:** select `// WIP`. The right-hand Commit Panel shows *Unstaged Files* and *Staged Files*. There are path and tree views and file-count headers.
- **File level:** a hover button stages or unstages one file. "Stage all changes" / "Unstage all changes" buttons. Multi-select with Shift and Ctrl/Cmd.
- **Hunk and line level:** open a file diff, then use the hunk header buttons to stage or unstage a hunk. Select lines, right-click and choose *Stage selected lines*. The same works in reverse from the staged diff.
- **Keyboard:** `S` stages and `U` unstages the open file. Ctrl/Cmd+Shift+S stages all and Ctrl/Cmd+Shift+U unstages all. Ctrl/Cmd+Shift+M focuses the commit message.
- **Edge cases GitKraken fixed in 2026:**
  - Names containing glob characters (`[`, `*`) staged other matching files (12.5). Use literal pathspecs.
  - A deleted file and a new folder with the same name (12.6).
  - Typechange files missing from the lists (12.0).
  - Rename detection while staging a renamed file (12.4, 12.6).

### Discard
- Discard all from the trash icon on WIP, discard selected files, discard a hunk or lines from the diff, or right-click and choose *Discard Changes*.
- GitKraken makes discard **undoable**. This is a big safety feature. Bug fixed in 12.6: undoing a discard of selected staged files must not stash staged changes in other files.

### Commit, amend, templates
- The message box has a **Summary** field (with a character counter) and a **Description** field. Ctrl/Cmd+Enter commits. Ctrl/Cmd+Shift+Enter stages all and commits.
- Options: *Push after committing*, *Amend the previous commit*, *Commit and skip hooks* (`--no-verify`).
- Amend has two modes:
  - Staged changes plus the message are folded into HEAD.
  - Selecting HEAD lets you edit only the message: **Update Message** / **Cancel Amend**.
  - If HEAD is already pushed, GitKraken warns that a force push will be needed.
- Templates: GitKraken reads `commit.template` from the repo `.git/config`, then from the global `.gitconfig`. The Preferences > Commit editor saves to `.git/gkcommittemplate.txt` and points `commit.template` at it. Options: auto-apply and strip `#` comment lines.
- Co-authors: plain `Co-authored-by:` trailers.

### Commit signing (GPG / SSH)
- Settings live in Preferences > Commit Signing:
  - **Signing key** picker, or *Generate new GPG key* (optional passphrase)
  - **GPG program** path
  - **Sign commits by default** and **Sign tags by default**
  - **GPG format**: openpgp or ssh
- SSH signing needs Preferences > Experimental > *Git Executable* (and Git Bash on Windows), a `.pub` key and an `allowed_signers` file.
- Verification: a badge next to the SHA, with signature status on hover. The status codes come from GPG: GOODSIG, EXPSIG, EXPKEYSIG, REVKEYSIG, BADSIG, ERRSIG.

### Branches
- **Create:** right-click any commit and choose *Create branch here*, or press Ctrl/Cmd+B. The name is typed inline in the graph and Enter confirms.
- **Checkout:** double-click a label, or use the context menu. GitKraken handles local branches, remote branches (creates a tracking branch) and commits (detached HEAD).
- **Rename / delete:** from the context menu, or the Command Palette. You can delete local, remote or both. Bulk delete works with multi-select in the Left Panel. Deleting a branch can be undone.
- **Visibility:** pin a branch to the left. *Smart Branch Visibility* shows only HEAD, its target branch and the upstreams. Hide/solo of refs.
- With uncommitted changes, the docs recommend stash, switch, pop. (Not verified: whether 12.x auto-stashes on checkout. Pull uses an autostash flow.)
- Worktree-aware: right-clicking a branch checked out in another worktree offers to remove that worktree, optionally deleting the branch (12.4).

### Tags
- Lightweight: *Create tag here*. Annotated: *Create annotated tag here*, or *Annotate tag* on an existing one. The annotation shows as a tooltip.
- Push a single tag. Delete it locally, remotely or both. There is no rename (delete and recreate), and a tag can only "move" by fast-forward.
- Double-click a tag to jump to its commit. Hide/show all tags (12.4 fixed this for repos with only annotated tags). Tags are filterable in the Left Panel.
- Signed tags come from *Sign tags by default*.

### Stash
- Toolbar **Stash** and **Pop** buttons. The stash message comes from the WIP summary field, or from AI. Each stash appears as a node in the graph and in the Left Panel stash list.
- **Partial stash:** right-click selected staged files and choose *Stash file*. Applying one file from a stash does not drop the stash.
- Apply, Pop, Delete, *Edit stash message*, Hide, Hide all, Show all hidden.
- 12.0 fixed a bug where CLI-created stashes with unstaged changes showed no content (stash `^3` untracked parent and index/worktree parents).

### Reset, revert, restore
- Reset: right-click a commit and choose *Reset <branch> to this commit*, with Soft, Mixed or Hard. You can also **drag a branch label onto a commit**. Reset can be undone.
- Revert: right-click and choose *Revert commit*, which creates the inverse commit (you may be asked whether to commit immediately).
- Restore: in the commit panel, right-click a file and choose *Restore file from this commit*. Multi-select works, and the result is staged in WIP.

### Undo / redo
- Toolbar buttons, Ctrl/Cmd+Z, Ctrl/Cmd+Y or Ctrl/Cmd+Shift+Z. Single-level: the most recent *supported* action only.
- Supported: checkout, commit, discard, delete branch, remove remote, reset, and (since 11.7/11.8) interactive rebase, multi-commit cherry-pick, drop/reword, and AI compose.
- Pushes and other remote actions are not reversible. Revert is suggested instead.
- Fixes in 12.x: undo of reset or rebase with a detached HEAD (12.6). Undoing a "drop HEAD" now asks to stash a dirty tree first instead of discarding it (12.5).
- Gated: undo/redo is public-repos-only on Free.

### Worktrees
- Create from a branch (*Create worktree*). In the Left Panel and list view: open, open in a new tab, lock/unlock, remove, remove and delete branch. You can remove the active worktree, and GitKraken switches to the main one first (12.1.1).
- Each worktree has its own WIP node in the graph. Its folder name is shown when it differs from the branch name, and search matches both. Hover shows the full path. Worktree tabs are grouped in the tab bar.
- Agent Sessions View (12.0+): a card per worktree showing branch, uncommitted changes, ahead/behind and a merged PR pill (GitHub, and GitLab since 12.2.1). Starting an agent session from an issue creates a branch and a worktree.

### Submodules
- The Left Panel has a *Submodules* pane (enabled from the panel header menu):
  - **+** adds a submodule from a URL and a path, writing `.gitmodules`.
  - On clone, GitKraken prompts to initialize submodules.
  - Context menu: *Initialize*, *Update*, *Open* (drill into the submodule as a repo and come back to the parent), delete.
  - Auto-update is a global or per-repo preference.
- Status markers such as "out of sync". Subtrees are not supported.
- 12.2.1 fixed the parent WIP not refreshing after a commit made inside the submodule outside the app. Watch submodule paths.

### Git LFS
- Initialize from Preferences > LFS, or with "Initialize with LFS" at repo creation. This creates `.gitattributes`.
- Track patterns from preferences, from a file's context menu (*LFS > Track file pattern*), or by editing `.gitattributes`. LFS files get a badge.
- The toolbar LFS menu offers pull and prune (prune is destructive). LFS pull runs automatically after clone or submodule init.
- Requirements: system Git ≥ 2.39.3 and git-lfs ≥ 3.0.0 on PATH. No lock/unlock UI is documented.
- 12.4 fixed LFS detection when a subfolder has its own `.gitattributes`.
- Users report LFS repos can be 2–10x slower, and some fall back to the CLI.

### Git hooks
- Runs hooks from `.git/hooks`, from global or local `core.hooksPath` (since 7.7.2), or from a per-repo custom path in Preferences > Git Hooks.
- Documented hooks: pre-commit (also on amend and merge-resolve commits), commit-msg, post-commit, pre-push, post-merge, post-rewrite.
- A non-zero exit blocks the action and shows the output. Non-executable hooks produce a warning or exit 126.
- 12.6: AI compose no longer shows hook output. Fixed hooks being skipped after rapid add/remove (cache invalidation).

### Gitflow
- Preferences > Gitflow: branch names (main/develop), prefixes (feature/, release/, hotfix/), and a version tag prefix (e.g. `v`). Initializing creates any missing main/develop branches.
- The Gitflow panel in the Left Panel lists only prefixed branches. The green button starts a branch, and right-click *Finish* ends it:
  - Feature: merges into develop and deletes the branch. Can rebase onto develop first.
  - Release: merges into main and develop, and tags the release (name from the branch, plus the prefix, with an optional message).
  - Hotfix: merges into main and develop, plus a tag.
- GitKraken has its own implementation and does not need the git-flow CLI.

### .gitignore
- Right-click an unstaged file and choose *Ignore*, then pick *this file*, *all files with extension*, or *the directory*.
- *Ignore and Stop Tracking* also runs `git rm --cached`. Fixed in 12.4.1 for mixed selections.
- Writes only the root `.gitignore`. Nested `.gitignore` files are not parsed for editing. Bug fixed in 12.6 for names containing backslashes, which need escaping.

## Implementation notes for Git-Averse

- **Backend strategy:** GitKraken started on NodeGit (libgit2) and is moving to the **Git executable**. Rebase moved in 9.13, and SSH signing and LFS need it. A bundled Git (2.54) is the default. Recommendation: use `git` CLI plumbing for mutations (hooks, signing, LFS, filters, credential helpers and config all just work), and libgit2/gitoxide only for fast reads (status, diff, graph walk).
- **Staging lines and hunks:** build a patch from the selected lines (`git diff -U0`-style), then apply it with `git apply --cached --unidiff-zero` (or `--recount`). Use `git apply -R --cached` to unstage and `git apply -R` to discard. With libgit2, use `git_apply(repo, diff, GIT_APPLY_LOCATION_INDEX)` on a filtered `git_diff`. Always pass **literal pathspecs** (`--literal-pathspecs`, or `GIT_PATHSPEC_LITERAL` / `GIT_DIFF_DISABLE_PATHSPEC_MATCH`) to avoid the `[`/`*` bug GitKraken shipped.
- **Undo journal:** before each mutating action, record `{action, HEAD, ref targets, index tree (git write-tree), worktree snapshot}`. For discard, the snapshot is a dangling stash-like commit from `git stash create`, kept in a custom ref like `refs/git-averse/undo/<n>` so gc does not collect it. Undo means restoring refs (`git update-ref`) and checking out the snapshot. Unlike GitKraken, keep a **multi-level** history and **persist it across restarts**. Show a toast saying what will be undone, and refuse to undo once something has been pushed.
- **Commit:** use `git commit -F <msgfile>` (`--amend`, `--no-verify`, `-S`, `--trailer "Co-authored-by: …"`) so hooks and signing work exactly like the CLI. Respect `commit.template`, `commit.cleanup` and `core.commentChar`. Add a 50/72 counter.
- **Signing:** read `gpg.format`, `user.signingkey`, `commit.gpgsign`, `tag.gpgsign`, `gpg.ssh.allowedSignersFile`. Verify with `git log --format=%G?%x00%GS%x00%GK`. Support SSH signing as a first-class option, not an experimental one.
- **Branches and tags:** use `git branch -m/-d/-D`, `git push origin --delete`, `git branch -u`, `git tag [-a -m] [-s]`, `git push origin <tag>`, `git push origin :refs/tags/<t>`. Let users **rename and move tags**, which GitKraken does not: delete and recreate locally, and push with a confirmation.
- **Checkout with a dirty tree:** offer "Stash and switch", "Bring changes" (`git switch --merge`) and "Cancel". GitKraken only tells you to stash by hand.
- **Stash:** `git stash push -m <msg> [--staged | -- <paths>] [--include-untracked]`, `git stash apply/pop/drop stash@{n}`, `git checkout stash@{n} -- <file>` for applying one file. To render a stash, read all 2 or 3 parents (index, worktree and the untracked `^3`). Edit a message with `git stash drop` + `git stash store -m <new> <sha>`.
- **Reset, revert, restore:** `git reset --soft|--mixed|--hard <sha>` (drag-and-drop branch-to-commit is a good UX to copy), `git revert [--no-commit] <sha>`, `git restore --source=<sha> --staged --worktree -- <paths>`.
- **Worktrees:** use `git worktree list --porcelain` (lock reasons, prunable), `add [-b]`, `lock/unlock`, `remove [--force]`, `prune`. Watch every worktree's index and HEAD for live WIP nodes.
- **Submodules:** `git submodule add`, `update --init --recursive`, `status`, `deinit -f` + `git rm` for removal (a real delete flow, which GitKraken barely documents). Show dirty and out-of-sync badges from `git status --porcelain=v2` (`S...` field).
- **LFS:** shell out to `git lfs` (`install`, `track`, `ls-files`, `pull`, `prune`, `lock`/`unlock`/`locks`). Adding the **lock UI** is cheap and closes a gap in GitKraken. Read `.gitattributes` in every directory.
- **Hooks:** never reimplement hook running. Calling the `git` CLI runs hooks for free. Stream hook stdout and stderr into a collapsible log panel, and detect non-executable hooks up front.
- **Gitflow:** implement it natively from config (`gitflow.branch.*`, `gitflow.prefix.*`, compatible with git-flow AVH config keys) so repos set up with the CLI are recognized.
- **.gitignore:** offer a choice of target: root `.gitignore`, the nearest nested `.gitignore`, or `.git/info/exclude` (GitKraken lacks this). Escape special characters (`\`, `#`, `!`, `[`, spaces). Use `git check-ignore -v` to show which rule ignores a file.
- **File watching:** debounce filesystem events and coalesce them into one `git status --porcelain=v2 -z --untracked-files=all`. Use fsmonitor (`core.fsmonitor`) on large repos. Performance complaints (LFS, large commits) are GitKraken's most common weakness.

## Sources

- https://help.gitkraken.com/gitkraken-desktop/staging/
- https://help.gitkraken.com/gitkraken-desktop/commits/
- https://help.gitkraken.com/gitkraken-desktop/branching-and-merging/
- https://help.gitkraken.com/gitkraken-desktop/stashing/
- https://help.gitkraken.com/gitkraken-desktop/tags/
- https://help.gitkraken.com/gitkraken-desktop/commit-signing-with-gpg/
- https://help.gitkraken.com/gitkraken-desktop/worktrees/
- https://help.gitkraken.com/gitkraken-desktop/submodules/
- https://help.gitkraken.com/gitkraken-desktop/git-lfs/
- https://help.gitkraken.com/gitkraken-desktop/git-flow/
- https://help.gitkraken.com/gitkraken-client/undo-and-redo
- https://help.gitkraken.com/gitkraken-client/githooks/
- https://help.gitkraken.com/gitkraken-desktop/keyboard-shortcuts/
- https://help.gitkraken.com/gitkraken-desktop/current (release notes 12.0.0–12.6.0)
- https://www.gitkraken.com/blog/gitkraken-desktop-11-8-visibility-where-it-matters-undo-when-it-doesnt
- https://www.gitkraken.com/blog/gitkraken-desktop-11-1-ai-that-pulls-its-weight
- https://www.gitkraken.com/pricing
- https://www.componentsource.com/product/gitkraken/releases (release dates)
- https://feedback.gitkraken.com/suggestions/191601/comment/283827 (core.hooksPath on Windows)
- https://feedback.gitkraken.com/suggestions/196652/comment/355456 (LFS performance)
- https://feedback.gitkraken.com/suggestions/261897/comment/357505 (rebase performance)
- https://feedback.gitkraken.com/suggestions/221522/improve-performance-for-very-large-commits
- https://redlib.hbubli.cc/r/gitkraken (AI commit message quality complaint)
