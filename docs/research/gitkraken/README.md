# GitKraken Feature Research

**Date:** 2026-10-20 · **Subject:** GitKraken Desktop up to 12.6 and the GitKraken platform (gitkraken.dev, CLI, GitLens) · **Backlog item:** GA-003

## Purpose

This is an inventory of what GitKraken offers, which licence tier unlocks each feature, and where users run into problems. Git-Averse, a free and open-source alternative, uses it to choose its scope and priorities. Each area file has full feature tables, notes and sources. The deduplicated and prioritised result is the [feature catalogue](../../documentation/features.md).

## Area files

| # | File | Summary |
|---|---|---|
| 01 | [Commit graph & navigation](01-commit-graph-and-navigation.md) | Graph lanes, WIP/stash nodes, columns, hide/solo, search, diff viewer, file history and blame, tabs, left panel, large-repo loading. |
| 02 | [Local Git operations](02-local-git-operations.md) | Staging, commit and amend, signing, branches, tags, stash, reset/revert, undo/redo, worktrees, submodules, LFS, hooks, Gitflow, .gitignore. |
| 03 | [Merge, rebase & conflicts](03-merge-rebase-conflicts.md) | Merge and fast-forward, rebase, the interactive rebase editor, cherry-pick, the 3-pane merge tool, conflict prevention, AI resolution, external tools. |
| 04 | [Remotes & integrations](04-remotes-integrations.md) | Fetch/pull/push, auth (HTTPS, SSH), hosting providers (cloud and self-hosted), pull requests, issue trackers, Launchpad. |
| 05 | [Productivity & UX](05-productivity-ux.md) | Command palette, shortcuts, themes, profiles, editor and terminal, notifications, the AI feature set and how its credits work. |
| 06 | [Platform & team features](06-platform-and-team-features.md) | Workspaces, Launchpad, Cloud Patches, Code Suggest, Insights, CLI/MCP, organisations, SSO, on-premise, tier gating. |
| 07 | [Technical profile & market](07-technical-and-market.md) | Architecture (moving from NodeGit to the git CLI), performance, packaging, user pain points, competitor landscape. |

## Key insights

1. **The paywall is based on repository type, not on features.** GitKraken Community/Free works only with local repos and public remotes. On private repos, hide/solo, file history and blame, worktrees, interactive rebase, Gitflow, LFS, undo/redo, PRs and integrations all need Pro or higher. Free commercial use is not allowed, and an account is required even for local repos.
2. **Self-hosted hosting costs extra.** GitHub Enterprise Server, GitLab Self-Managed, Bitbucket Data Center, Azure DevOps Server and Jira Data Center all need the Advanced tier ($14/user/month from July 2026). Each one only needs a base URL and a PAT to support.
3. **Using the git CLI beats using a library.** GitKraken got its biggest speedups (11.5: commits and checkouts more than 100% faster, large repos opening up to 480% faster, up to 20% less RAM) by moving from NodeGit/libgit2 to the system git binary, and it now bundles Git 2.54. Many 12.x diff bugs were caused by user git config (diff.noprefix, color.ui, CRLF), so every git call needs explicit flags.
4. **Performance is the top technical complaint.** Users report it is about 5-10x slower than the CLI on large repos and 2-10x slower with LFS, with CPU spikes on huge commits and Electron memory growth (GitKraken's own docs suggest restarting daily). Commit search only covers loaded commits (2000 by default).
5. **Authentication is fragile.** GitKraken does not read `~/.ssh/config`, supports only Pageant on Windows, uses a browser OAuth flow that fails with errors 1002-1007, and needs separate profiles for multiple accounts.
6. **Undo is GitKraken's best safety feature, but it is shallow.** It covers one level only. It was extended to the rebase family, cherry-pick and AI compose in 2025-26, but several bugs caused WIP loss (fixed in 12.5 and 12.6).
7. **Interactive rebase is limited.** It offers no fixup, edit, exec, `--rebase-merges` or root rebase, and a rebase started in GitKraken must be finished in GitKraken. One visual editor drives both rebase and multi cherry-pick, and that design is worth copying.
8. **GitKraken is moving to the cloud and to AI.** Since 12.3, sign-in happens in the browser at gitkraken.dev, integrations sync through the account, Launchpad pin, snooze and saved views are cloud-only, and in-app PR review moved to the web. The 12.x roadmap centres on AI coding agents (Agent Sessions, Commit Composer, MCP). AI usage is metered in weekly credits, and BYOK still uses credits.
9. **Features are being removed.** Custom themes were disabled in 11.8 and the GitHub Actions panel was removed in 11.10. Shortcuts still cannot be rebound (a request open since 2022), and there is no graph minimap.
10. **Smaller gaps:** no tag rename or move, no submodule removal flow, no LFS lock UI, only the root .gitignore can be edited, and external tools come from a fixed whitelist. On Linux there is no Flatpak, AppImage or AUR package, and no accessibility statement or VPAT exists.
11. **No competitor covers all of this.** GitHub Desktop is basic. Fork has no Linux build. Sublime Merge and SmartGit are paid for commercial use. GitButler is FSL rather than OSI open source. Gittyup is small. Lazygit and gitui are terminal-only.

## Licence tiers at a glance

| Tier | Price (2026) | What it unlocks |
|---|---|---|
| **Community / Free** | $0, account required, non-commercial | All core local operations, graph, diff, merge tool (read-only output), clone/fetch/pull/push. Hide/solo, file history, blame, worktrees, interactive rebase, Gitflow, LFS, undo, PRs and integrations work on **local and public repos only**. Jira and Trello are view-only. |
| **Pro** | Paid per user | **Private repos** for everything above, editable merge output, multiple profiles, built-in editor and terminal on private repos, Azure DevOps, Launchpad, Cloud Workspaces/Patches, Code Suggest, Conflict Prevention, AI features (about 1M credits/week), stacked PRs, one team. |
| **Advanced** | $14/user/month (from July 2026) | Self-hosted integrations (GHE, GitLab SM, Bitbucket DC, ADO Server, Jira DC), Team Launchpad, team conflict detection, Automations, SAML SSO, org AI/security controls, several teams, doubled AI credits. |
| **Business** | $216/user/year | Insights/DORA dashboards, multi-domain SSO, a larger AI allowance. |
| **Enterprise / On-Premise** | $336/user/year | Audit logs, On-Premise Serverless (offline, no account, 10-user minimum) or a self-hosted licence server, about 4M AI credits/week. |

GitKraken's own documentation is inconsistent on gating. For example, Conflict Prevention and Automations are listed as both Pro and Advanced. Treat these tiers as indicative.

## Opportunities for Git-Averse

- **Every feature on every repo, free, no account, commercial use allowed, works offline.** This is the core value proposition.
- **Free self-hosted integrations** that only need a base URL and a PAT, plus Gitea/Forgejo, which GitKraken does not support.
- **Use system git as the transport**: credential helpers, GCM, OpenSSH agent and `~/.ssh/config`, with accounts matched to remote hosts. That fixes most auth complaints.
- **Fast by design**: a git CLI engine, commit-graph, fsmonitor, porcelain v2 status, batched LFS and a virtualised graph, with published benchmarks and a memory budget.
- **Full-history commit search** in the backend (`--grep`, `--author`, `-S`, `-G`, paths, dates).
- **A multi-level, persistent undo journal** built on reflog and snapshot refs, with auto-stash before rewrites.
- **A complete, CLI-compatible interactive rebase** (fixup, edit, exec, rebase-merges, root) using git's sequencer.
- **Editable merge output and local conflict prevention for free**, the latter through `git merge-tree --write-tree` after each fetch.
- **Native PR review on all providers**, kept local-first, with Launchpad state stored on disk.
- **Open customisation**: a rebindable keybindings.json with GitKraken-compatible defaults, JSONC/CSS-variable themes with live reload, and free profiles, editor and terminal.
- **Opt-in AI only**: bring your own key or a local model, unmetered, never auto-staging. It ships after 1.0.
- **Strong Linux and accessibility support**: Flathub, AppImage and AUR packages, ARM64 builds, and an ARIA-accessible graph you can use from the keyboard alone.
- **A single, clear feature matrix** (there are no tiers) as a UX advantage in its own right.
