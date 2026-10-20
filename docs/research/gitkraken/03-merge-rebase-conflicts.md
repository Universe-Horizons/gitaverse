# Merge, rebase & conflict resolution

Purpose: catalogue how GitKraken Desktop (as of v12.6, October 2026) handles merging, rebasing, cherry-picking and conflicts, so that Git-Averse can decide what to copy, improve or skip.

## Summary

- GitKraken organises history integration around **drag-and-drop on the commit graph / left panel**. Dropping one branch onto another opens a context menu: fast-forward, merge, rebase, interactive rebase (plus push/PR options when dropped on remotes).
- **Interactive rebase** is a visual list editor with single-key actions (P/S/R/D), drag-to-reorder and a Reset button. Since 10.8 (March 2025) the same editor drives **multi-commit cherry-pick**. Since 11.7 (Dec 2025) rebase, interactive rebase, multi cherry-pick, drop and reword can all be **undone and redone**.
- The **Merge Tool** is a 3-pane conflict editor: current branch (left), incoming branch (right), editable output (bottom). You pick lines or hunks with checkboxes, step between conflicts with the arrow keys and search with Ctrl/Cmd+F. Right-clicking a file gives quick "Take current / Take incoming" options. The **editable output pane is behind a paid licence**. Free users can still choose a side or use an external tool.
- **AI auto-resolve** ("Auto-resolve with AI") arrived as a preview in 11.2 (June 2025). It gives a per-hunk explanation and confidence level, and 11.6 synced suggestions to exact lines. It works for merge, rebase, cherry-pick and stash-pop conflicts, and you can add custom instructions in Preferences > GitKraken AI. It is a Pro+ feature and spends AI credits.
- **Conflict Prevention / Conflict Detection** (10.8+) compares your branch with a configured target branch, and with teammates' unmerged work through GitKraken Orgs. It warns about overlapping edits before a PR exists and offers rebase, merge, push or Cloud Patch actions. Target-branch detection works offline and on-prem. The team part needs GitKraken cloud. GitKraken's own docs disagree on the tier (Pro or Advanced).
- **External merge/diff tools** come from a fixed whitelist (Beyond Compare, FileMerge, Kaleidoscope, KDiff3, Araxis, P4Merge), or from "Git Config Default" for anything else, such as Meld or WinMerge.
- The **Community (free) tier** only works with local repos and public remotes. Visual interactive rebase is tagged "Public repos only" on the free tier. Git-Averse can stand out simply by making all of the above free everywhere.

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Merge branch (context menu) | Right-click a source branch and choose "Merge X into Y" (Y is checked out). | Free (local/public); Pro for private remotes | P0 | Creates a merge commit, or fast-forwards when possible depending on settings. |
| Drag-and-drop merge/rebase | Drag a branch label onto another branch in the graph or left panel; a menu offers FF / merge / rebase / interactive rebase. | Free (local/public); Pro | P1 | Signature GitKraken UX. Needs drop-target highlighting. |
| Fast-forward | "Fast-forward X to Y" offered when the target is a strict ancestor; also pull modes "fast-forward if possible" / "fast-forward only". | Free | P0 | 12.6 fixed FF wrongly offered for remote branches behind HEAD. |
| Squash merge | Preference (Commit > Merge Behavior) that stages all source changes without committing; user writes the commit. | Free | P2 | 11.9 adds a "Squash" option under the experimental Git executable backend. |
| Rebase branch onto branch | Replays the current branch's commits on top of the target branch. | Free (local/public); Pro | P0 | Conflicts pause the rebase; banner with continue/skip/abort. |
| Rebase commit range / pivot commit | Shift-select a range, or choose a pivot commit, then "Rebase N commits onto [branch]". | Free | P2 | No merge commits allowed between the pivot and HEAD. |
| Rebase onto this commit | Right-click a commit with no branch label and choose "Rebase onto this commit". | Free | P2 | Added in 12.2.0 (June 2026). |
| Interactive rebase editor | Visual list of commits with Pick / Reword / Squash / Drop, drag-to-reorder, Reset, and a Start button. | Free on public repos only; Pro for private | P0 | Shortcuts P/S/R/D. No merge commits, no root commit, can't rebase a parent onto its child. |
| Reword commit | Modal to edit the summary and description, also available outside interactive rebase (right-click a commit). | Free | P1 | GitKraken rebases descendants for you. |
| Drop commit | Remove a commit from history from the graph context menu. | Free | P1 | 12.5 fixed undo of dropping HEAD silently discarding WIP. It now asks to stash. |
| Cherry-pick single commit | Right-click a commit and choose Cherry pick onto the current branch; also works from a branch name (its HEAD commit). | Free | P0 | Offers an option to commit immediately or leave the changes staged. |
| Multi-commit cherry-pick | Ctrl/Cmd/Shift-select several commits; the interactive editor opens to reorder, squash, reword or drop before applying. | Free (local/public); Pro | P1 | Added in 10.8.0 (March 2025). |
| Undo/redo of rebase operations | Toolbar Undo/Redo covers rebase, interactive rebase, multi cherry-pick, drop and reword. | Free | P1 | Added in 11.7.0. Detached-HEAD undo fixed in 12.6. Built on the reflog. |
| In-progress operation banner | When a merge, rebase or cherry-pick is in progress, a banner shows conflicted files with Continue / Skip / Abort. | Free | P0 | Must also detect operations started from the CLI. |
| Conflicted file list | Conflicted files appear at the top of the Commit (WIP) panel with a conflict icon. | Free | P0 | A file is marked resolved when it is staged. |
| Quick resolve (take side) | Right-click a conflicted file and choose "Take current (branch)" or "Take incoming (branch)". | Free | P0 | Same as `git checkout --ours/--theirs`. |
| Merge Tool 3-pane view | Current on the left, incoming on the right, output at the bottom; a hunk header checkbox picks a whole hunk, per-line checkboxes pick lines. | Paid for the editable output; viewing is basic | P0 | Base (ancestor) can be toggled on. Arrow keys jump between conflicts, Ctrl/Cmd+F searches. |
| Editable output editor | Type freely in the output pane, then Save and mark resolved. | Pro+ ("requires paid license") | P0 | Key paywall in GitKraken and a key differentiator for Git-Averse. |
| Word wrap in merge panels | Toggle word wrap in diff, file, history and merge-conflict panels. | Free | P3 | Added in 11.8.0 (January 2026). |
| AI auto-resolve conflicts | "Auto-resolve with AI" fills the output with a suggested resolution, with a per-hunk explanation and confidence level. | Pro+ (spends AI credits) | P2 | Preview since 11.2. Works for merge, rebase, cherry-pick and stash. Custom instructions in Preferences > GitKraken AI. |
| Conflict Prevention: target branch | Background check of the current branch against configured target branches (glob `**`, negation `!`); a status indicator shows conflict-free or a warning with Rebase / Merge / Stop detecting / Settings. | Pro or Advanced (docs conflict); Business adds admin control | P2 | Introduced in 10.8.0. Works without an upstream since 11.1. Per-repo settings. |
| Conflict Prevention: team members | Detects overlapping unmerged edits by GitKraken Org members; offers Cloud Patch, push, or copying a summary. | Pro/Advanced + cloud Org | P3 | Needs a server. Not available on-prem. |
| Team View conflict icons | Teammates' active branches and changed files, with icons marking files likely to conflict. | Advanced / Business | P3 | Needs a backend service. |
| External merge tool | Preferences > External Tools (formerly General): choose Beyond Compare, FileMerge, Kaleidoscope, KDiff3, Araxis or P4Merge, or Git Config Default. | Free | P1 | "Open in external tool" button inside the Merge Tool. |
| External diff tool | Same list, used for "Open in external diff tool" on any file diff. | Free | P2 | Meld, WinMerge and TortoiseMerge only through `.gitconfig` `difftool`. |
| Revert hunk | "Revert Hunk" button in Hunk View applies the inverse of a single hunk to the working directory. | Free | P2 | Added in 11.2. Related to conflict cleanup. |
| Git Flow finish merges | Finishing a release or hotfix merges into master/develop; conflict handling goes through the same tools. | Free | P3 | 11.2 fixed a bug that lost the master merge after a develop conflict. |

### Drag-and-drop merge, rebase & fast-forward

- **Entry points:** you can drag a branch label in the graph onto another label, drag inside the left panel, or right-click a branch. The drop menu adapts to the situation:
  - "Fast-forward *target* to *source*" when the target is an ancestor of the source.
  - "Merge *source* into *target*".
  - "Rebase *target* onto *source*" (or the reverse, depending on the direction).
  - "Interactive rebase *target* onto *source*".
  - Push and PR options when you drop onto a remote branch.
- **Checkout first:** a merge goes into the checked-out branch. GitKraken docs tell users to check out the target first.
- **Uncommitted changes:** GitKraken auto-stashes for some operations. A bug fixed in 11.10 ("Could not apply stash" on FF pull with WIP) shows the edge case: the auto-stash must be restored correctly, or you surface a clear error and keep the stash.
- **Remote branches:** 12.6 fixed FF and merge being offered for remote branches that are *behind* the checked-out branch. Only offer actions that make sense.
- **Squash merge preference:** stages everything and leaves the commit to the user (`git merge --squash`). The docs warn that this loses the individual commits for auditing and debugging.
- **Range rebase:** Shift-click a commit range, then "Rebase N commits onto [branch]". There is also a pivot-commit variant, and since 12.2, "Rebase onto this commit" for a bare commit. These amount to `git rebase --onto`.

### Interactive rebase & multi-commit cherry-pick

- **Start from:** a branch drag-drop, right-clicking the target branch in the left panel, or right-clicking a parent commit in the graph and choosing "Interactive rebase children of <sha>".
- **Editor:** a vertical list of commits (oldest at the bottom, matching the graph). Each row has an action dropdown, the commit summary and the author/avatar.
  - Actions: **Pick, Reword, Squash** (into the parent), **Drop**.
  - Rows can be reordered by dragging.
  - Single-key shortcuts: **P, S, R, D**.
  - **Reset** reverts all edits before you start. A confirm button such as "Start Rebase" executes.
  - Reword opens a modal with the summary and description.
- **Not supported by GitKraken:**
  - **Fixup** (a squash that discards the message). The docs don't list it.
  - **Edit/stop** (pause to amend).
  - **Exec**.
  - **Merge commits** in the range (no `--rebase-merges`).
  - Rebases that include the **root commit**.
  - Rebasing a parent onto its child.

  These are clear opportunities for Git-Averse to beat GitKraken.
- **Must finish in GitKraken:** a rebase started in GitKraken must be finished in GitKraken. Git-Averse should instead be interoperable with the CLI and read `.git/rebase-merge/` state.
- **Multi-commit cherry-pick (10.8+):** select commits with Ctrl/Cmd or Shift, then right-click and choose "Cherry pick N commits". The same editor opens: reorder, squash, reword, drop. This is a strong UX idea, since it unifies cherry-pick with the rebase editor.
- **Undo/redo (11.7+):** covers rebase, interactive rebase, multi cherry-pick, drop and reword. Two later fixes show the edge cases to replicate:
  - Detached HEAD (12.6).
  - Undoing a drop of HEAD must not discard WIP (12.5). The fix is a stash prompt.
- **Performance/robustness fixes:**
  - The interactive rebase editor gets a scrollbar for long lists (12.1).
  - Rebasing across a file↔directory name collision no longer produces repeated "Staging paths failed" errors (12.1.2).

### Merge conflict editor (Merge Tool)

- **Trigger:** when an operation stops with conflicts, the conflicted files show in the Commit panel. Clicking one opens the Merge Tool. It handles one file at a time, and the docs list that as an FAQ limitation.
- **Layout:**
  - Top-left: "current" (ours / HEAD branch). Top-right: "incoming" (theirs).
  - Bottom: **Output**, the live merged result.
  - An optional base/ancestor view can be toggled on. Third-party reviews note it is hidden by default.
  - A **word-wrap toggle** was added in 11.8.
- **Selecting content:**
  - A checkbox on each conflict hunk header takes the whole hunk.
  - Per-line checkboxes or a "+" button take individual lines.
  - Choosing both sides includes both, in selection order.
  - A selected hunk or line is highlighted, and the output updates live.
- **Editing:** with a paid licence you can type in the output pane directly. Free users can only use selections and side-picking, or an external tool.
- **Navigation:**
  - Up/down arrow buttons and the keyboard arrows jump to the previous/next conflict, with a counter such as "conflict 2 of 5".
  - Ctrl/Cmd+F searches inside the panes.
- **Finishing:**
  - **Save** writes the output and stages the file, which marks it resolved.
  - When all files are resolved, **Commit and merge** (or Continue rebase / cherry-pick) is enabled.
  - **Abort** is available from the banner.
- **Quick resolve:** right-click a file and choose "Take current (branch-name)" or "Take incoming (branch-name)". This also works for delete/modify conflicts.
- **Performance:** 12.6 improved performance for merges that add and delete many files. Large conflict lists must stay responsive.

### AI-assisted conflict resolution

- **Release history:**
  - Preview in **11.2.0** (2025-06-17).
  - 11.2.1 fixed it for cherry-pick and stash conflicts.
  - 11.6.0 synced AI resolutions to exact code lines.
  - 12.6 fixed compatibility with newer models (Claude 4.7 Opus+).
- **Flow:**
  1. Open the conflicted file and click **"Auto-resolve with AI"**.
  2. The suggestion fills the Output pane.
  3. Each hunk gets an explanation and a confidence level.
  4. The user accepts, edits, or resets to a manual merge.
- **Custom instructions:** Preferences > GitKraken AI holds free-text guidance, for example "bias toward keeping changes which reduce total line count".
- **Billing:** consumes AI credits. The pricing page lists 1M/2M/3M/4M credits per user per week for Pro/Advanced/Business/Enterprise. Bring-your-own-model/provider is possible in GitKraken AI settings.
- **Related products:** GitLens "Resolve Mode" resolves *all* conflicted files at once with AI reasoning. GitKraken's "Kepler" agents can rebase or merge with automatic conflict resolution.

### Conflict prevention / detection

- **Target branch detection:**
  - Periodically compares the branch against its target (e.g. main/develop) using a merge-tree-style simulation, and flags files that would conflict.
  - A status-bar indicator shows either a "conflict-free" state (with links to open a PR or preferences) or a warning menu: the conflicted branches, plus **Rebase**, **Merge**, **Stop detecting conflicts for target branch** and **Target branch settings**.
- **Org member detection:**
  - Spots overlapping edits in committed but unmerged work by GitKraken Org members.
  - Alerts show the files, the authors (provider avatar since 11.2) and actions: share a Cloud Patch, push, copy a summary, or invite a contributor.
  - Target-branch conflicts take priority over member alerts.
- **Settings:** Preferences > Conflict Prevention, saved per repo. Base branches are matched with `**` globs and excluded with `!` patterns.
- **Version history:** works without an upstream since 11.1.
- **Deployment:** on-prem (Serverless or Self-Hosted) supports only target-branch detection.
- **Tier:** inconsistent in GitKraken's own docs. One page says "Pro or higher" (April 2026), another says "Advanced or higher" (Feb 2026), and the pricing page shows "Conflict Detection" in Pro and admin control in Business.

### External merge / diff tools

- **Location:** Preferences > External Tools in current builds; older docs say Preferences > General. Separate dropdowns for **Diff Tool** and **Merge Tool**.
- **Supported list:** Beyond Compare, FileMerge (macOS), Kaleidoscope (macOS), KDiff3, Araxis, P4Merge. A tool appears only if its CLI is installed.
- **Explicitly unsupported:** Meld, SemanticMerge, TortoiseMerge, WinMerge. The workaround is to set the tool to **"Git Config Default"** and configure `[diff] tool` / `[merge] tool` plus `[mergetool "x"] cmd` in the global `.gitconfig`.
- **Usage:** in the Merge Tool, an "Open in <tool>" button launches the external tool on the conflicted file. The file is treated as resolved when the tool exits successfully or when the user stages it.

## Implementation notes for Git-Averse

**Backend choice**
- Shell out to the `git` executable for all history-rewriting operations rather than reimplementing them in libgit2. This gets correct hooks, `rerere`, `.gitattributes` merge drivers, sparse checkout and LFS for free.
- GitKraken itself is moving there with its "experimental Git Executable" backend (11.5+).
- Use libgit2 (or gitoxide) for fast read-only work: the graph, status, merge-base, and conflict *prediction*.

**Fast-forward detection**
- `git merge-base --is-ancestor A B` (libgit2: `git_graph_descendant_of`, `git_merge_analysis` → `GIT_MERGE_ANALYSIS_FASTFORWARD`).
- Only show "Fast-forward" in the drop menu when it is valid. Hide merge/FF for remote branches behind HEAD.

**Merge**
- `git merge --no-ff|--ff|--ff-only|--squash`. Expose a per-repo default and a per-operation override in the drop menu.

**Rebase**
- `git rebase <upstream>`, plus `git rebase --onto <newbase> <upstream> <branch>` for range/pivot/"onto this commit".
- Read state from `.git/rebase-merge/` (`git-rebase-todo`, `done`, `msgnum`, `end`) so that rebases started on the CLI are also shown and can be continued or aborted. This improves on GitKraken's "must finish in GitKraken".

**Interactive rebase editor**
- Generate the todo list yourself and run `GIT_SEQUENCE_EDITOR="cp <ourfile>"` (or a tiny helper binary) with `git rebase -i`.
- Use `GIT_EDITOR` for reword messages, fed from the UI modal.
- Support **fixup, edit (stop to amend), exec, break and `--rebase-merges`**, which GitKraken lacks. Also allow the root commit (`--root`).
- Keep P/S/R/D shortcuts and add F (fixup) and E (edit). Use Alt+↑/↓ to reorder, plus drag.
- Offer `--autosquash` and `--update-refs`, which keeps stacked branches in sync and is a modern git ≥2.38 feature worth surfacing.

**Multi cherry-pick**
- Reuse the interactive rebase editor. Simplest path: build a temporary todo of `pick` lines and run `git rebase -i` with the todo, `onto` HEAD.
- Alternatively, run `git cherry-pick A B C` sequentially. Handle `--continue/--skip/--abort` through `.git/sequencer/`.

**Undo/redo**
- Record `ORIG_HEAD` / reflog entries before each operation, and undo with `git reset --keep` (not `--hard`) to protect WIP.
- Always auto-stash, or prompt, if the working tree is dirty. GitKraken shipped a WIP-loss bug here (fixed in 12.5).

**Conflict state**
- `git status --porcelain=v2` gives the unmerged entries (`u` lines with stage modes: UU, AA, DU, UD...).
- Load stages 1/2/3 with `git show :1:path`, `:2:`, `:3:` (libgit2: `git_index_conflict_iterator`).
- Treat modify/delete, rename and binary conflicts separately: offer only take-ours/take-theirs and keep/delete for those.

**Merge Tool**
- Compute hunks with a diff3 merge (libgit2 `git_merge_file` with `GIT_MERGE_FILE_STYLE_DIFF3`/`ZDIFF3`), or with `git merge-file -p --diff3`.
- Give the editable output pane to everyone (free), using a proper code editor component (Monaco/CodeMirror 6) with syntax highlighting.
- Show the base pane by default, or one keystroke away.
- Per-hunk "take ours / take theirs / take both (ours first / theirs first)" plus per-line checkboxes.
- Conflict counter with N/P shortcuts, word wrap toggle, and a "next conflicted file" button to fix the one-file-at-a-time friction.
- Mark resolved = write the file + `git add`. Warn if conflict markers remain.

**Quick resolve**
- `git checkout --ours|--theirs -- path && git add path`.
- Remember that during a rebase "ours" is the upstream. Label the sides with *branch names*, as GitKraken does, to avoid the classic ours/theirs inversion confusion.

**Conflict prediction (free alternative to Conflict Prevention)**
- `git merge-tree --write-tree --name-only <HEAD> <target>` (git ≥2.38) gives a conflict list without touching the work tree. Run it after fetch and on a debounce.
- Configure targets per repo with glob/negation patterns, and show a status-bar badge with Rebase/Merge quick actions.
- No server is needed. Teammate-overlap detection can come later, through forge APIs: compare open PR/branch diffs from GitHub/GitLab.

**`rerere`**
- Offer a toggle (`rerere.enabled`) and show "resolved by rerere" badges. GitKraken doesn't surface this.

**AI resolve (later, P2)**
- Make it a pluggable provider: local model through Ollama, or BYO API key.
- Send only the conflict hunks with base/ours/theirs and surrounding context.
- Return a per-hunk resolution, rationale and confidence. Never auto-stage, always require review.
- Keep custom instructions per repo, for example in a `.git-averse/ai.md` file.

**External tools**
- Don't hard-code a whitelist. Read `git config merge.tool` / `diff.tool` and run `git mergetool --tool=<x> -- path` / `git difftool`.
- Offer presets for Meld, KDiff3, Beyond Compare, P4Merge, WinMerge and VS Code (`code --wait --merge`), plus a custom command template with `$BASE $LOCAL $REMOTE $MERGED`.

**Safety UX**
- Warn before rewriting commits that have been pushed or that other branches are based on. Offer `--force-with-lease` on the next push.
- Show a persistent in-progress banner with Continue / Skip / Abort that is always reachable.

## Sources

- https://help.gitkraken.com/gitkraken-desktop/branching-and-merging/
- https://help.gitkraken.com/gitkraken-client/branching-and-merging
- https://help.gitkraken.com/gitkraken-desktop/interactive-rebase/
- https://help.gitkraken.com/gitkraken-client/cherrypick/
- https://help.gitkraken.com/gitkraken-desktop/conflict-prevention
- https://help.gitkraken.com/gitkraken-desktop/current/
- https://help.gitkraken.com/gitkraken-desktop/11x/
- https://help.gitkraken.com/start-here/preferences/
- https://help.gitkraken.com/gitkraken-client/diff
- https://gitkraken.com/features/merge-conflict-resolution-tool
- https://www.gitkraken.com/lp/merge-tool
- https://www.gitkraken.com/pricing
- https://www.gitkraken.com/blog/gitkraken-desktop-11-2-merge-conflicts-meet-ai-and-more-dev-quality-of-life-wins
- https://www.gitkraken.com/blog/stop-merge-conflicts-before-they-happen-with-gitkraken-desktop-10-8
- https://www.componentsource.com/product/gitkraken/releases/2887946
- https://feedback.gitkraken.com/suggestions/200053/comment/388999
- https://www.resumelens.org/blog/git/git-gui-clients-compared
