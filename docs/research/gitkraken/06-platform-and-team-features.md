# GitKraken platform & team features

Purpose: list GitKraken's cloud, team, organisation and licensing features (beyond the core Git GUI), and decide which ones Git-Averse should copy, replace with local or self-hostable versions, or skip.

> Research date: 2026-10-20. Latest GitKraken Desktop release seen: 12.6.0 (12.5.0 shipped 2026-09-15). Pricing changed in June/July 2026, and the official pricing page does not show prices in a form we could extract, so the dollar amounts below come from resellers and review sites. Check them before quoting.

## Summary

- GitKraken is now a **platform**, not just a desktop Git GUI. It covers GitKraken Desktop, GitLens (VS Code), the `gk` CLI, GitKraken.dev (web app), a browser extension, Insights (engineering metrics) and an AI layer with agent sessions, MCP, Code Review and a Commit Composer. Most of the "platform" value runs through a **GitKraken account plus cloud organisation** at gitkraken.dev.
- **The main paywall is private repositories.** The Free/Community tier allows only local repos and public remotes. Many features on Free are marked "Public Repos Only": merge-conflict tool output editing, interactive rebase, worktrees, Gitflow, LFS, PR creation and agent sessions. This is the single biggest reason people look for a free alternative, and Git-Averse's main differentiator should be **every feature, any repo, no account**.
- **Tier ladder (2026):** Community (free) -> Pro (up to 2 seats, private repos, Launchpad, cloud workspaces, AI) -> Advanced (up to 10 seats, self-hosted/enterprise integrations, single-domain SSO, Team Launchpad, Automations) -> Business (up to 100 seats, multi-domain SSO, Insights) -> Enterprise (20+ seats, audit logs, SLA). A separate **On-Premise** product (Serverless or Self-Hosted Server with an LDAP license server) drops nearly all cloud features.
- **Team features are cloud-dependent.** These include Cloud Workspaces, Cloud Patches, Code Suggest, Team Launchpad, Org-member conflict prevention and Insights. They are not available On-Premise. Git-Averse can offer local or self-hostable versions: workspaces as local files, patches as plain `git format-patch`/bundles over any transport, and a Launchpad built on provider APIs with the user's own tokens.
- **Recent direction (12.x, 2026):** AI agent orchestration. This covers the Agent Sessions view, embedded multi-tab terminal, live status for Claude Code / Codex / Copilot CLI / Cursor CLI / OpenCode, worktree-per-agent, stacked PRs on GitHub, an org shared AI credit pool and `gk mcp`. It is a fast-moving area. We should track it but not chase it for the MVP.

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Private repo access | Open/push/pull private remote repos in the GUI | Pro | P0 | GitKraken's core paywall; Git-Averse must be unrestricted |
| Local Workspaces | Named groups of local repos (manual, from a folder, or from `.code-workspace`; "sync with local directory") | Free | P1 | Simple local JSON/TOML file; no account |
| Workspace bulk actions | Clone / fetch / pull / open / locate / remove across selected repos | Free (local) / Pro (cloud) | P1 | Parallel `git fetch`; progress per repo |
| Cloud Workspaces | Workspaces stored in the GitKraken account, built from a provider org/project, shareable with teams/users, cross-device | Pro | P3 | Replace with a shareable workspace file committed to a repo, or optional self-host sync |
| Launchpad (personal) | Unified PR / Issue / WIP dashboard across repos and providers; pin, snooze, saved views, status-bar summary | Pro (snooze needs paid; saved views since 10.5) | P1 | High value; build on provider REST/GraphQL with user PATs |
| Team Launchpad | Launchpad items not tied to you, filterable by contributor | Advanced | P2 | Same data source, just different filter |
| Launchpad PR actions | Open in browser, checkout branch, checkout in new worktree, close/merge PR, open Code Suggestions, in-app review (GitHub) | Pro | P1 | Checkout-to-worktree is especially useful |
| Launchpad issues | Jira, GitHub Issues, GitLab, Azure DevOps, Trello issues; filter by label/milestone/sprint; create branch from issue | Pro (Jira Cloud/Trello from Pro) | P2 | Start with GitHub/GitLab issues |
| WIP view | Lists repos in the workspace with uncommitted changes | Pro | P1 | Cheap to do locally (`git status --porcelain` per repo) |
| Cloud Patches | Share staged changes or commits as a link without a branch/PR; access: anyone with link / org / selected collaborators; revoke, archive; optional own S3 storage | Pro (labelled preview) | P2 | Offer "export patch / bundle" + optional self-hosted share server |
| Code Suggest | Suggest edits anywhere in the repo (not only changed lines) on a GitHub PR; recipient applies locally or commits via gitkraken.dev | Pro, github.com only | P3 | Can map to GitHub "suggested changes" + a pushed suggestion branch |
| Conflict Prevention / Detection | Warns when your branch conflicts with its target branch; warns about overlapping edits with org members' unpushed or unmerged commits; branch patterns with `**` and `!` | Pro (docs disagree: Pro vs Advanced); team part needs cloud org | P2 (target-branch part P1) | Target-branch check is purely local (`git merge-tree --write-tree`) |
| GitKraken.dev web app | Browser Launchpad, Workspaces, Cloud Patches, Code Suggest, org admin, Insights, Code Review, sign-in & integration management (12.3) | Free account; most features Pro+ | P3 | Out of scope; desktop-first |
| GitKraken Code Review | AI PR overview and suggestions on gitkraken.dev | Pro | P3 | Optional BYO-key AI plugin later |
| Automations | Rule engine on PR/issue events (conditions: content, review status, branch, CI result, file path, AI analysis; actions: notify, reviewers, assignees, comment, label, close, checklist); installs a webhook | Advanced (was Pro in 2025 docs); preview | P3 | Server-side; leave to CI/GitHub Actions |
| GitKraken Insights | Engineering metrics dashboards: DORA (deploy frequency, change lead time, MTTR, defect/change-failure rate), PR cycle time, AI adoption; release-tracking rules; roles Lead/Admin/Owner | Business (access limits may apply) | P3 | Possible future local "repo stats" view; not MVP |
| Workspace Insights | PR merge history / workflow trends for a cloud workspace on gitkraken.dev | Pro+ (cloud) | P3 | — |
| GitLens (VS Code) | Sister product: blame, CodeLens, hovers (free); Commit Graph, Visual History, Worktrees, Launchpad, AI on private repos (Pro) | Community free / Pro | P3 | Not a competitor target; offer "open in editor" integration |
| GitKraken CLI (`gk`) | `auth`, `provider`, `organization`, `work` (multi-repo work items: start/add/commit/push/pr/end), `workspace`, `graph`, `issue`, `pr`, `repo`, `ai` (commit, compose, changelog, explain, pr, resolve, skill, tokens), `agents`, `mcp`, `setup` | Free CLI; AI & private-repo features paid | P2 | A companion `git-averse` CLI sharing core lib; multi-repo "work items" is a nice idea |
| GitKraken MCP server | `gk mcp` exposes Git, GitKraken, Jira, GitHub, GitLab tools to MCP clients | Pro (listed on all tiers) | P3 | Could expose our core as an MCP server later |
| Browser extension | Chrome/Firefox/Edge: "Open with GitKraken" on GitHub/GitLab/Bitbucket/Azure DevOps repo, commit and PR pages; Launchpad PR list in popup; shows code suggestions | Free | P3 | Implement a `git-averse://` URL handler first (P2) |
| Deep-link URL handler | Open repo/commit/PR in desktop from web links | Free | P2 | Register a custom protocol handler; cheap and useful |
| Organisations | Org with roles: Owner, Admin, User, Billing Contact; invites; seat usage; access requests; bulk actions | Pro+ (Community = single user) | P3 | Not needed for a free local tool |
| Teams | Groups inside an org; share workspaces; Pro = 1 team, Advanced/Business = multiple | Pro / Advanced | P3 | — |
| SSO (SAML 2.0) | Okta, Entra ID, Google, Ping; enforce SSO per email domain; create connection disabled first | Advanced (single domain), Business (multi-domain) | P3 | Not applicable without a cloud service |
| Security / AI controls | Org-wide enable/disable AI, allow/deny providers, enforce org API keys, custom endpoints for self-hosted models; policies propagate to Desktop/GitLens/CLI/extension | Advanced/Business (sources disagree) | P2 (as local config) | Git-Averse: AI off by default, BYO key, config file policy |
| Audit logs | Security audit logs | Enterprise | P3 | — |
| Self-hosted / enterprise integrations | GitHub Enterprise Server/Cloud, GitLab Self-Managed, Bitbucket Data Center, Azure DevOps Server, Jira Data Center | Advanced | P1 | Free in Git-Averse: just a configurable base URL + PAT |
| Cloud integrations | GitHub.com, GitLab.com, Bitbucket.org, Azure DevOps (OAuth) | Free | P1 | OAuth device flow or PAT |
| On-Premise (Serverless / Self-Hosted Server) | Desktop without cloud; LDAP license server or manual annual true-up; ~$24/user/mo historically, $336/user/yr from mid-2026 | Separate licence | P3 | Git-Averse is inherently "on-prem": no account, no telemetry by default |
| AI credits & BYOK | Weekly AI credits: Free ~250k (GitLens), Pro 1M, Advanced 2M (doubled July 2026), Business 3M, Enterprise 4M; BYO API key; org shared credit pool (12.3) | All (varies) | P3 | Optional plugin with BYO key only |
| Agent Sessions view | Run and watch coding agents (Claude Code, Codex, Copilot CLI, Cursor CLI, OpenCode) in worktrees with live status, permission prompts, multi-tab terminal | Free on public repos; Pro for private | P3 | Watch the trend; worktree + terminal basics first |
| Stacked PRs (GitHub) | Create and manage stacked pull requests (12.6) | Pro (assumed) | P3 | — |
| Free trial | 14-day Advanced/Pro trial on sign-up | — | — | Not applicable |

### Workspaces

- **Types.** *Local* workspaces live on the machine, need no integration and can't be shared. *Cloud* workspaces live in the account, need a connected provider integration, can be shared with org teams or individual users, and work across devices. A local workspace can be converted to a cloud workspace ("Create cloud workspace").
- **UI.** Open with the folder icon at top left, or `Alt+O` (Win/Linux) / `Cmd+O` (macOS). The **+ New Workspace** wizard asks for: type -> name -> provider -> repos -> optional icon, description, sharing. Local workspaces add repos individually, from a directory, or from a VS Code `.code-workspace` file, with a "Sync with local directory" toggle that auto-adds repos found in a folder.
- **Bulk actions** (checkbox selection): Clone (only the repos not yet cloned; HTTPS unless SSH is configured), Fetch, Pull (with a dropdown for pull mode), Open (in GitKraken or the editor), Locate (fix a moved path), Remove.
- **Management.** The ellipsis menu has edit, colour, hide, delete and leave. Workspaces can be reordered by drag-and-drop. Built-in groups (Recents, Favorites) can be hidden and unhidden.
- **Edge cases.** Azure DevOps needs "third-party application access via OAuth" enabled in the org policies. Cloud workspaces, Workspace Insights and Team Launchpad are not available On-Premise.

### Launchpad

- **Tabs.** Pull Requests, Issues, WIPs, All, Snoozed. **Personal view** shows items you created, are assigned to, are reviewing or are mentioned in. **Team view** shows other items and can be filtered by contributor (Advanced+). The Workspace dropdown has a "None" option that aggregates across all connected services.
- **PR table columns.** Last Updated, Status (open / draft / at-risk, review state, build state), Title, Author(s), Collaborators, Repository & Branch, Actions.
- **PR actions.** Open in browser, view repo, open Code Suggestions, review PR (GitHub only; a PR details panel opens inside Launchpad for GitHub.com workspaces), checkout branch, checkout in a new worktree, close. GitKraken.dev also offers merge.
- **Issues.** Providers are Jira, GitHub, GitLab, Azure DevOps and Trello, chosen from a provider dropdown. Filters cover creator, assignee, mentions, labels and milestones/sprints (Jira Fix Versions and Sprints). Actions include "create branch from issue" and, since 12.4, "Start an Agent Session" from an issue.
- **Prioritisation.** Pin moves an item to the top. Snooze hides it for 1h, 4h, until tomorrow or indefinitely; snoozed items move to the Snoozed tab, and snoozing needs a paid plan.
- **Saved views** (10.5) are named filter sets, scoped to Personal or Team mode, and deleted via View Settings.
- **Status bar summary** (10.1) shows your most important PRs. Clicking it opens Launchpad with that group expanded, and it respects the current filters.
- **History.** Focus View was renamed Launchpad in 10.0. 10.2 added Team Launchpad (preview), 10.3 label filters, 10.4 time-based filters, 10.5 saved views, 12.3 GitKraken Code Review linkage and 12.4 agent sessions from issues.
- **On-Premise.** Pinning, snoozing, Team Launchpad and saved views are disabled; filtering and unsaved view settings still work.

### Cloud Patches and Code Suggest

- **Cloud Patch creation.** Stage files, then use the Cloud Patch icon in the Commit Panel to get a link. Alternatively, right-click a commit and choose "Share commit as Cloud Patch". GitLens can also create one from working changes, stashes or comparisons.
- **Access levels.** Anyone with the link; anyone in the org (login required); selected collaborators only. Patches can be revoked, archived or deleted. Storage is GitKraken servers or the customer's own AWS S3 bucket.
- **Applying.** Open the link or the Left Panel entry, preview the diff, choose a target branch and apply. Patches are managed on gitkraken.dev under "Created by me" and "Shared with me". The feature has been gated behind Preferences > Experimental in some versions and is still labelled "preview" on the pricing page.
- **Code Suggest** works on github.com PRs only. Check out the PR branch, use "Start Review", edit any file (not only lines in the diff), then "Suggest Changes for PR". A PR comment appears with links to review on gitkraken.dev or open in Desktop/GitLens. Accepting on gitkraken.dev creates a commit on the remote branch; locally the suggestion can be applied to any branch.

### Conflict Prevention

- This started as a 10.8 (March 2025) preview. It has two levels:
  1. **Target-branch check** (local only). Your branch is checked against its configured target branch, with prompts to rebase or merge, stop detecting, or change target settings.
  2. **Team overlap.** GitKraken compares metadata of org members' committed but unmerged changes, without sharing code. A conflict-alert icon offers "share as Cloud Patch", "push your changes" or "copy summary".
- **Configuration.** Preferences > Conflict Prevention, per repo, with branch patterns that support `**` and `!` exclusions.

### GitKraken.dev, Insights and Automations

- **GitKraken.dev** is the web hub: Launchpad, Workspaces, Cloud Patches, Code Suggest, Insights, org/users/teams/subscription, SSO and security controls, and Automations. Since 12.3, Desktop sign-in and integration management go through gitkraken.dev.
- **Insights** runs in the browser only and needs the Lead, Admin or Owner role. Its DORA metrics:
  - Deploy Frequency, counted per timeframe using **Release tracking rules**.
  - Change Lead Time: first commit linked to an issue -> deploy, in days, 7-day rolling.
  - MTTR, in business hours.
  - Defect Rate / Change Failure Rate.

  Other metrics include PR Cycle Time (first commit -> merge) and an AI adoption/impact dashboard. Insights was marketed through 2025–2026 as "proving AI impact".
- **Automations.** Owner or Admin creates a rule, which installs a webhook. Conditions are combined with All or Any logic; there is an optional draft-PR toggle; and the PR author is never auto-assigned as a reviewer.

### Organisations, SSO, security, On-Premise

- **Roles.** Owner (single, full admin and billing, uses a seat); Admin (can't remove the owner); User; Billing Contact (no seat). Users are added through gitkraken.dev -> org dropdown -> Users -> Add Users.
- **SSO.** SAML 2.0 via gitkraken.dev Settings > Single sign-on, using the callback/Entity ID `https://api.gitkraken.com/oauth/sso/callback`. IdP-initiated login from the Okta dashboard is not supported. A connection can be created disabled and enabled later. SSO can be enforced per domain, and multi-domain needs Business. No SCIM was found.
- **Security controls.** AI on/off org-wide, provider allow/deny lists, enforced org API keys, custom model endpoints, Cloud Patch S3 storage, seat and access-request management. Policies propagate immediately to Desktop, GitLens, CLI and the extension.
- **On-Premise.** *Serverless* has no licence server and uses an annual manual true-up. *Self-Hosted Server* has a licence server with LDAP and controlled upgrades. Both lack Cloud Workspaces, Team Launchpad, Insights, Cloud Patch sharing and org-member conflict detection.

### CLI and browser extension

- **`gk` install options.** brew `gitkraken-cli`, winget `gitkraken.cli`, snap, npm `@gitkraken/gk`, `.deb`/`.rpm`, or a binary.
- **Main `gk` commands.**
  - Work items: `gk work start|add|commit|push|pr|end|list|set|info`. A work item spans several repos and gives a "monorepo-like" experience.
  - AI: `gk ai commit|compose|changelog|explain|pr|resolve|models|provider|skill|tokens`.
  - Agents and MCP: `gk agents list`, `gk ai hook uninstall <agent>`, `gk mcp`.
  - Other: `gk graph` (terminal graph), `gk whoami`.
  - Deprecated: `gk workspace` was deprecated in 3.1.76.
- **Browser extension.** Adds "Open with GitKraken" or GitLens buttons to the GitHub Code dropdown, the GitLab Clone dropdown and commit pages on GitHub, GitLab, Bitbucket and Azure DevOps, plus "Open Comparison in VS Code" on PR pages. The popup lists Launchpad PRs grouped by status and shows code suggestions. On Firefox, the user must grant site permission per service.

### Licence tiers and pricing (as of Oct 2026)

| Tier | Price (verify) | Seats | Key unlocks |
|---|---|---|---|
| Community (Free) | $0 | 1 (pricing table shows 2) | Desktop, GitLens Community, CLI, GitKraken.dev, cloud integrations; **only local repos and public remotes**; many features "Public Repos Only" |
| Pro | ~$4.95–8/user/mo (historic; 2026 not confirmed) | up to 2 | Private repos, Launchpad, shared Cloud Workspaces, conflict detection, Jira Cloud/Trello, AI (1M credits/wk), Code Review, BYOK, MCP, Agent Sessions on private repos |
| Advanced | $14/user/mo annual from 2026-07-08 (was ~$12) | up to 10 | Self-hosted and enterprise integrations, single-domain SSO, Team Launchpad, Automations (preview), AI security controls, private AI providers, 2M credits/wk (20% to org pool), multiple teams |
| Business | $216/user/yr (new sales from 2026-06-16) | up to 100 | Multi-domain SSO, Insights, internal software directory, CSM, admin conflict-prevention control, org-level BYOK, Git training, 3M credits/wk |
| Enterprise | $336/user/yr; custom quote, 20+ seats | 20+ | Custom MSA, security questionnaires, audit logs, 6-hour support SLA, dedicated CSM, all AI models, 4M credits/wk |
| On-Premise | $336/user/yr (from mid-2026; earlier $19–24/user/mo) | — | No cloud features; LDAP licence server or Serverless |

**Paywalled on Free, per the pricing page:** private remote repos; merge-conflict output editing on private repos; interactive rebase, worktrees, Gitflow, LFS, PR creation and agent sessions limited to public repos; Launchpad, Cloud Workspaces, conflict detection, snooze, Team view, SSO and Insights.

## Implementation notes for Git-Averse

- **No account, no repo gating.** Treat everything above that GitKraken gates by "private repo" as free. That is the product pitch, so put it in the README.
- **Workspaces** become a local `workspaces.toml`/JSON in the config dir, with an optional "import from directory" scan for folders containing `.git`, "import `.code-workspace`" support and a "sync with directory" watcher. Making workspace files exportable or committable gives sharing without a server. Run bulk fetch/pull with a bounded worker pool (libgit2 `git_remote_fetch` per repo, or the `git fetch` CLI), with progress shown per repo and errors kept per repo instead of aborting the batch.
- **WIP view:** `git status --porcelain=v2 --branch` per workspace repo, or libgit2 `git_status_list_new`. Show ahead/behind using `git_graph_ahead_behind`.
- **Launchpad:** a provider abstraction with the user's PAT or OAuth device flow, stored in the OS keychain (libsecret/Keychain/Credential Manager).
  - Data sources: GitHub GraphQL `search(type: ISSUE, query: "is:pr is:open review-requested:@me")`; GitLab `/merge_requests?scope=assigned_to_me`; Bitbucket and Azure DevOps REST.
  - Pin and snooze state stays local, with snooze-until timestamps.
  - Saved views are local filter presets.
  - Self-hosted instances are just a base URL. GitKraken charges Advanced for this, and we make it free.
- **Checkout PR in worktree:** `git fetch origin pull/<n>/head:pr/<n>` (GitHub) or `refs/merge-requests/<n>/head` (GitLab), then `git worktree add ../<repo>-pr-<n> pr/<n>`.
- **Conflict prevention (local part):** run `git merge-tree --write-tree --name-only <target> HEAD` (Git 2.38+) in the background after fetch. A non-zero exit means conflicts, so show a badge with the conflicting files. Make target branches configurable per repo with glob and `!` patterns, as GitKraken does. The team overlap part needs a server, so skip it or do a P3 opt-in self-hosted version.
- **Cloud Patches alternative:** "Share as patch" with three options: `git format-patch --stdout` for commits, `git diff --cached --binary` for staged changes, and `git bundle create` for multiple commits. Copy to clipboard, save as a file, or create a GitHub Gist. "Apply patch" previews the diff, picks a target branch, then runs `git apply --3way` or `git am -3`. An optional self-hostable share server could follow later (P3).
- **Code Suggest alternative:** push the suggestion to a branch `suggest/<pr>-<user>` and comment on the PR with a link. Use GitHub's native `suggestion` blocks for lines inside the diff.
- **Deep links:** register a `git-averse://open?repo=<url>&commit=<sha>` protocol handler (Electron `setAsDefaultProtocolClient`, Tauri deep-link plugin, or `.desktop` `MimeType=x-scheme-handler/git-averse`). A browser extension can come later and simply build these URLs.
- **CLI:** share the core library between GUI and a `ga` CLI. GitKraken's multi-repo "work item" (one branch name across N repos, commit/push/PR all at once) is a good P2 idea for monorepo-less teams.
- **AI and agents (P3):** opt-in only, BYO key, provider-agnostic, off by default, with a config-file policy so companies can disable it (our equivalent of GitKraken's "AI controls"). Agent support = worktree-per-agent + embedded terminal, which needs no proprietary cloud.
- **Insights (P3):** a local "repo stats" panel computed from `git log --numstat`, covering commit frequency, PR cycle time (from provider API) and contributors. DORA needs deploy data, which is out of scope.
- **Avoid copying:** the forced sign-in flow (12.3 moved sign-in to the browser), features hidden behind Preferences > Experimental, and inconsistent tier gating. Even GitKraken's own docs disagree on whether Conflict Prevention and Automations are Pro or Advanced. Keep a single, clear feature matrix.

## Sources

- https://www.gitkraken.com/pricing
- https://www.schneider.im/lu/gitkraken-new-list-prices-for-new-sales-and-renewals/
- https://toolradar.com/tools/gitkraken/pricing
- https://thesoftwarescout.com/gitkraken-pricing-2026-plans-costs-is-it-really-worth-it/
- https://www.capterra.com/p/10035742/GitKraken-Desktop/reviews/
- https://alternativeto.net/software/gitkraken/
- https://help.gitkraken.com/gitkraken-desktop/workspaces/
- https://help.gitkraken.com/gitkraken-desktop/gitkraken-launchpad/
- https://www.gitkraken.com/features/cloud-patches
- https://help.gitkraken.com/gitlens/gl-cloud-patches/
- https://help.gitkraken.com/gitlens/gl-code-suggest/
- https://help.gitkraken.com/gk-dev/gk-dev-home
- https://help.gitkraken.com/gk-dev/gk-dev-automations/
- https://help.gitkraken.com/gitkraken-desktop/automations/
- https://help.gitkraken.com/gk-insights/gk-insights-dora-metrics/
- https://help.gitkraken.com/gk-dev/gk-dev-dashboard-management/
- https://help.gitkraken.com/gk-insights/ai-adoption/
- https://help.gitkraken.com/gitkraken-desktop/conflict-prevention
- https://help.gitkraken.com/release-notes/current/
- https://help.gitkraken.com/gitkraken-desktop/11x/
- https://gitkraken.com/blog/gitkraken-desktop-11-10-from-top-requests-to-todays-release
- https://help.gitkraken.com/cli/cli-home/
- https://gitkraken.github.io/gk-cli/docs/gk.html
- https://gitkraken.github.io/gk-cli/docs/gk_work.html
- https://gitkraken.github.io/gk-cli/docs/gk_ai.html
- https://mcpservers.org/servers/gitkraken/gk-cli
- https://www.gitkraken.com/features/security-controls
- https://help.gitkraken.com/?p=11633 (SSO setup)
- https://help.gitkraken.com/gitlens/gitkraken-organization/
- https://help.gitkraken.com/gitlens/gitlens-community-vs-gitlens-pro/
- https://www.gitkraken.com/git-client/on-premise
- https://gitkraken.com/git-client/on-premise-pricing
- https://addons.mozilla.org/firefox/addon/gitkraken-browser-extension/
- https://chromewebstore.google.com/detail/egmopflbpgdjmmkeabegohajillnebco
