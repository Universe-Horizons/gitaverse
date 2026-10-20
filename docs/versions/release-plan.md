# Release Plan

Scope per version. Feature IDs refer to [`../documentation/features.md`](../documentation/features.md).

## 0.0.x — Foundations
- Project hub, research, ADRs, CI skeleton.

## 0.1.0 — Read-only viewer
- Open local repository, repo tabs.
- Commit graph with branches/tags/remotes.
- Commit details, file diff (unified & split), file history.

## 0.2.0 — Local operations
- Stage/unstage files & hunks/lines, commit, amend.
- Create/rename/delete/checkout branches, tags.
- Stash, discard, reset (soft/mixed/hard), revert.

## 0.3.0 — Remotes
- Clone, fetch, pull (merge/rebase/ff-only), push, force-push with lease.
- HTTPS credentials & SSH keys management.

## 0.4.0 — History rewriting & conflicts
- Merge, rebase, interactive rebase, cherry-pick.
- Merge conflict editor.

## 0.5.0 — Integrations
- GitHub, GitLab, Bitbucket, Azure DevOps, Gitea: PRs/MRs, issues.

## 0.6.0 — Productivity
- Command palette, fuzzy search, blame, profiles, themes, keyboard shortcuts.

## 1.0.0 — Stable
- Performance targets met, installers for all OSes, auto-update.
