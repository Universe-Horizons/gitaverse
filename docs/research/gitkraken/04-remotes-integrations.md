# Remotes & hosting / issue-tracker integrations

Purpose: list what GitKraken Desktop does for remotes (fetch, pull, push, auth), hosting-provider integrations, pull requests, issue trackers and Launchpad, so Git-Averse can decide what to build and in what order.

> Researched 2026-10-20 against GitKraken Desktop v12.x (v12.0 to v12.6, April to September 2026). Tier information comes from gitkraken.com/pricing and the help center.

## Summary

- **Core remote operations are free and simple.** These are Fetch / Fetch All, Pull with three modes (fast-forward if possible, fast-forward only, rebase), Push (it asks to create the upstream if none exists), Force Push (offered when a push is rejected), drag-and-drop push onto a remote branch, Set Upstream, and add/remove remotes. Auto-fetch runs every minute by default and can be set from 0 to 60 minutes (0 turns it off). Auto-prune is also available.
- **Auth uses three methods.** These are HTTPS username/password or token (stored, with a "Forget All Credentials" button), SSH keys (generated or chosen in Preferences > SSH, with an optional "Use local SSH agent"), and per-integration OAuth or PAT connections. Each integration can also generate an SSH key and upload it to the host. GitKraken's FAQ says it does **not** read `~/.ssh/config`, and on Windows the only supported agent is Pageant. Both are long-standing complaints.
- **Hosting integrations** cover GitHub.com, GitHub Enterprise Server, GitLab.com, GitLab Self-Managed, Bitbucket Cloud, Bitbucket Data Center and Azure DevOps. With one, you can browse and clone repos, create repos (with .gitignore and license), fork, add remotes from a fork list, create and view PRs, and set up SSH keys. Each profile allows one account per provider; using several accounts means several profiles, which is a paid feature.
- **Pull requests:** you can create a PR by dragging one branch onto another, with templates, drafts (GitHub), reviewers, assignees and labels. PRs appear in a list in the Left Panel with filters and CI or review icons. On GitHub only, the PR View lets you edit metadata, merge (merge commit, squash or rebase), use code suggestions and stacked PRs (v12.6). Merged-PR "pills" were added in v12.1.2 for GitHub and v12.2.1 for GitLab. **In v12.3.0, in-app PR review was replaced by links to GitKraken Code Review on gitkraken.dev.** This is a clear opening for a local-first clone.
- **Issue trackers** are Jira Cloud and Jira Data Center, Trello, GitHub Issues, GitLab Issues (including self-managed) and Azure DevOps. Each lets you list and filter issues using the tracker's own syntax (JQL, GitHub filter syntax and so on), preview on hover, create, edit, change status, comment, and create a branch from an issue. The branch name comes from the issue title and the branch shows the tracker's icon. On the free tier, issue trackers are view-only.
- **Launchpad** is one inbox for PRs, issues and WIP (uncommitted changes) across a workspace. It has Personal and Team views, pinning, snoozing, saved views, and filters for sprint, milestone and label. Its actions include checkout, checking out a PR in a new worktree, and starting an agent session from an issue (v12.4). Snoozing needs a paid plan, and Team view needs Advanced.
- **The paywall drives most complaints.** The free Community tier covers local repos and public remotes only: PR creation and integrations with private repos need Pro. Self-hosted providers (GitHub Enterprise, GitLab Self-Managed, Bitbucket Data Center, Azure DevOps Server, Jira Data Center) need Advanced. Since v12.3, an account and browser sign-in are required, and integrations are synced through gitkraken.dev.

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Fetch / Fetch All | Fetch one remote or all remotes and update ahead/behind counts | Free | P0 | Under the Pull dropdown |
| Auto-fetch | Fetches in the background on an interval (0–60 min, default 1 min) | Free | P0 | 0 turns it off; pause it while offline |
| Auto-prune | Removes stale remote-tracking refs during fetch | Free | P1 | `fetch --prune` |
| Pull (fast-forward if possible) | Fetches, then fast-forwards or merges | Free | P0 | Default mode |
| Pull (fast-forward only) | Fails with no changes if a fast-forward is impossible | Free | P0 | `pull --ff-only` |
| Pull (rebase) | Rebases local commits onto the upstream | Free | P0 | Can autostash |
| Default pull mode | Remembers the chosen pull mode | Free | P0 | Selector in the dropdown |
| Push | Pushes the current branch, asking to create the upstream if none exists | Free | P0 | Asks for the remote branch name |
| Force push | Offered when a push is rejected as non-fast-forward | Free | P0 | Clone should default to `--force-with-lease` |
| Drag-and-drop push | Drag a local branch onto a remote branch in the graph or Left Panel | Free | P1 | Also does fast-forward, merge and rebase actions |
| Set / unset upstream | Choose the tracking branch from the context menu | Free | P0 | `branch --set-upstream-to` |
| Ahead/behind indicators | Arrows and counts on branch labels | Free | P0 | Based on fetch |
| Push/pull tags | Push one tag or all tags, and delete remote tags | Free | P1 | Context menu on a tag |
| Delete remote branch | Context menu on a remote branch | Free | P0 | `push origin --delete` |
| Remote management | Add (by URL or from the provider's fork list), edit, remove and rename remotes; hide or show them in the graph | Free | P0 | Fork list only when an integration is connected |
| Hidden remotes | Hide a remote's branches from the graph | Free | P2 | v12.5 fixed checking out a PR whose branch is on a hidden remote |
| Shallow-clone remote options | Depth, since-date and custom flags when adding a remote to a shallow clone | Free | P3 | Edge case |
| HTTPS credentials | Asks for username and password or token, stores them, has "Forget All Credentials" | Free | P0 | Clone should use the OS keychain or git-credential-manager |
| SSH key in Preferences | Generate a key pair or browse for existing private and public keys | Free | P0 | Global default key |
| Use local SSH agent | Uses system ssh-agent (Pageant on Windows) | Free | P0 | GK does not read `~/.ssh/config`, which is a pain point |
| Per-integration SSH key | Generates a key and uploads it to the host through the API, or adds an existing key | Free (public) / Pro | P1 | GitHub, GitLab, Bitbucket, GHE, Bitbucket DC and Azure DevOps |
| Proxy support | Asks for proxy credentials; `--proxy-server` flag on Linux | Free | P2 | Respect `http.proxy` and env vars |
| Self-signed certificates | Help article for custom CA | Free | P2 | Respect `http.sslCAInfo` |
| GitHub.com integration | OAuth in the browser (or pasted token); repo list, clone, fork, create repo, PRs, issues | Free (public) / Pro (private) | P0 | One account per profile |
| GitHub Enterprise Server | Host and PAT; same features as GitHub.com | Advanced | P1 | Supports GHES releases from the past year |
| GitLab.com integration | OAuth or token; repos, clone, fork, create repo, MRs, issues, SSH upload | Free (public) / Pro | P0 | Calls MRs "pull requests" |
| GitLab Self-Managed | Host and PAT; same features | Advanced | P1 | Needs GitLab 13.1 or later for issues |
| Bitbucket Cloud | OAuth or token; repos, clone, PRs, SSH key copy | Free (public) / Pro | P1 | Reviewers only shown if the user is a Project Admin |
| Bitbucket Data Center | Host and PAT; repos, PRs, SSH | Advanced | P2 | Supports versions from the past year |
| Azure DevOps | OAuth (org must allow third-party OAuth) or PAT; repos, clone, create repo, PRs, reviewers, SSH | Pro | P1 | Needs `dev.azure.com/org` URLs, not `*.visualstudio.com` |
| Azure DevOps Server | On-prem ADO | Advanced | P3 | |
| Multiple accounts per provider | Through separate profiles | Pro | P1 | Clone should allow several accounts per profile, matched by remote host |
| Account-synced integrations | Integrations connect through the gitkraken.dev account and sync across devices (v12.3.0); signing in auto-connects linked providers (v12.4.0) | Free (needs account) | P3 | Clone stays local-first; optional settings sync |
| Auto token refresh | Refreshes expired integration sign-ins automatically (v12.4.1) | Free | P1 | Refresh OAuth tokens, warn about PAT expiry |
| Create PR | Drag branch onto target, use the context menu, or the "+" in the PR section; title, description, reviewers, assignees, labels; conflict warning | Free (public) / Pro | P0 | Branch must be pushed (clone could offer to push) |
| PR templates | Fills the description from the repo's template (GitHub, GitLab, ADO) | Free/Pro | P1 | Template must be on the checked-out branch |
| Draft PRs | "Submit as draft" | Free/Pro | P1 | GitHub only in GK; GitLab and ADO also support drafts |
| Stacked PRs | Create a PR targeting another PR's branch; the header and graph tooltip show position in the stack | Pro | P2 | Added in v12.6 (GitHub.com) |
| PR list in Left Panel | Filters (My PRs, All PRs, custom); CI and review-state icons; hover details | Free/Pro | P0 | |
| PR View (details) | Edit title, description, reviewers, assignees, milestones and labels; checkout; build status link | Free/Pro | P1 | GitHub only in GK, so other providers are a gap to fill |
| Merge PR | Merge commit, squash or rebase-merge from the app | Free/Pro | P1 | GitHub only in GK |
| PR comments | View the comment feed, comment, reply with quote, refresh | Free/Pro | P1 | |
| Code suggestions | Suggest changes as PR comments; apply or reject them in the Commit Panel | Pro | P2 | GitHub only |
| In-app PR review | Replaced in v12.3.0 by "Review on GitKraken.dev" (web Code Review with AI) | Pro (web) | P1 | Opening for the clone: a full local diff review with line comments |
| View changes in PR | Right-click a PR or branch to see the full PR diff (v12.4.1) | Free/Pro | P1 | `merge-base` diff |
| Checkout PR | Check out the PR branch, including from forks | Free/Pro | P0 | Use `refs/pull/N/head` or `refs/merge-requests/N/head` |
| Checkout PR in new worktree | Separate working directory for review or agents | Pro | P2 | `git worktree add` |
| Merged PR pill | Toolbar, commit details and worktree cards show the branch's PR was merged | Free/Pro | P2 | GitHub v12.1.2, GitLab v12.2.1 |
| CI/build status | Status icons, with click-through to CI in the browser | Free/Pro | P2 | Commit statuses and checks API |
| Jira Cloud | OAuth; My Issues, JQL custom filters with autocomplete, hover preview, create, edit, status, assign, comment, branch from issue | Pro (Community: view-only) | P2 | Project filter matches names (v12.3.1) |
| Jira Data Center | Same features through a PAT | Advanced | P3 | |
| Trello | Token; All Cards and custom filters; edit list, members and comments; create card; branch from card | Pro (Community: view-only) | P3 | |
| GitHub Issues | Shares the GitHub connection; My Open and All Open filters, GitHub filter syntax, create, edit, branch from issue, open in browser or copy link | Free (public) / Pro | P1 | |
| GitLab Issues (incl. self-managed) | Same capabilities | Free (public) / Pro / Advanced (SM) | P1 | |
| Azure DevOps work items | Issue provider in Launchpad | Pro | P3 | |
| Default issue tracker per repo | Preferences > Issue Tracker, "Use this as default for all repositories" | Free | P2 | A disconnected default causes startup errors in GK |
| Branch from issue | Prefilled branch name from the issue title; tracker icon on the branch | Pro | P1 | Make the naming template configurable (`{key}-{slug}`) |
| Launchpad | Tabs for PRs, Issues, WIPs, All and Snoozed; workspace selector; status-bar summary of actionable PRs | Pro | P2 | Started as Focus View (v9.9); renamed in v10.0 |
| Launchpad filters | Creator, assignee, mentions, labels, project, Jira sprint and fix version, GitHub/GitLab milestones, time | Pro | P2 | |
| Pin / snooze | Pin to top; snooze for 1 h, 4 h, until tomorrow, or indefinitely | Pro (snooze paid) | P2 | Cloud-only in GK |
| Saved views | Named filter sets saved per mode | Pro | P3 | |
| Team Launchpad | Team members' PRs and issues, filtered by collaborator | Advanced | P3 | |
| Agent session from issue | Creates a branch and worktree, then launches a coding agent with the issue context (v12.4.0) | Pro | P3 | |

### Fetch, pull and push

- **Toolbar:** Pull is a split button. Its dropdown holds Fetch All, the three pull modes and "Set default". Push is a single button. Undo and Redo sit next to them, and push is not undoable.
- **Push with no upstream:** a modal asks for the remote (default `origin`) and the branch name (defaults to the local name), then pushes with `-u`.
- **Rejected push:** GK offers "Force Push" after a non-fast-forward rejection, with a warning dialog.
- **Graph interactions:** dragging local `feature` onto `origin/feature` offers Push or Force Push. Dragging onto another branch offers fast-forward, merge, rebase or "Create pull request". v12.6 fixed fast-forward and merge being offered for remote branches that are behind the checked-out branch, an edge case worth testing.
- **Pull rebase internals:** GK stashes local changes, pulls and then reapplies them (autostash).
- **Auto-fetch** runs per open tab and refreshes ahead/behind counts and the PR and issue panels.
- **Edge cases:** a push fails when the local and remote branch names differ only in case ("Cannot read property 'fullName' of undefined"). Case-insensitive filesystems cause missing branches.
- **Left Panel search** matches remote branches when the remote name is included, e.g. `origin/feat` (v12.4.1).

### Remotes and authentication

- **Add remote:** hover REMOTE in the Left Panel and click "+". Tabs cover URL and each connected provider, and provider tabs list forks of the repo only.
- **HTTPS** is the default. Clone uses HTTPS unless an SSH key is configured for that integration.
- **SSH preferences:** Generate (GK generated weak keys in v7.6 to v8.0 and GitHub revoked them in 2021, so use well-reviewed crypto libraries), choose existing private and public keys, and toggle "Use local SSH agent".
- **Supported SSH URL forms:** `ssh://user@host/repo`, `user@host:repo` and `ssh://user@host:port/repo`.
- **Windows:** Pageant is the only supported agent. Plink needs `GIT_SSH` or `core.sshCommand`.
- **Proxy:** OS prompt on Windows. On Linux you may need to launch with `--proxy-server`.
- **Git engine:** GK uses NodeGit (libgit2) by default, with an experimental option to use the system git executable. Many auth issues are fixed by switching to system git.
- **Integration errors 1002, 1003, 1005 and 1007:** the OAuth browser flow failed. The documented fix is to clear the browser cache or switch browsers, which shows the browser OAuth flow is fragile.

### Hosting integrations

- **Common capabilities per provider:** OAuth or PAT connect, a searchable repo list in the Clone dialog, Create repo (with .gitignore and license), Fork, an Add Remote fork list, SSH key generate and upload, PRs, and avatars in the graph.
- **Auth by provider:**

  | Provider | Auth method |
  |---|---|
  | GitHub.com | OAuth (browser), or paste a token |
  | GitHub Enterprise Server | PAT + host |
  | GitLab.com | OAuth |
  | GitLab Self-Managed | PAT + host |
  | Bitbucket Cloud | OAuth |
  | Bitbucket Data Center | PAT + host (from the "Generate token" link) |
  | Azure DevOps | OAuth (the org must enable "Third-party application access via OAuth"), or a PAT, which is shown once |

- **Self-hosted** integrations try token auth before reporting "host unreachable" (v12.5.0).
- **Known issues:** private GitHub organization repos are missing until org access is granted to the OAuth app. Azure DevOps PRs are missing when the remote uses `visualstudio.com` URLs. Bitbucket reviewers only show for Project Admins.

### Pull requests

- **Create:** the dialog has from and to branch (from and to repo for forks), title, description (template-filled), reviewers, assignees, labels and a draft checkbox. It warns about conflicts before submitting.
- **PR list** in the Left Panel is grouped per remote, with My PRs, All PRs and custom filters. Icons show CI pass, fail or pending and review approved or changes-requested.
- **PR View (GitHub):** editable metadata, a comment feed with reply-with-quote, Checkout, Merge (method selector), build status link, and "Review on GitKraken.dev".
- **Stacked PRs (v12.6):** a PR can target another open PR's branch, and the stack position shows in the header and graph tooltip.
- **Review direction:** v12.3.0 removed the in-app review flow in favour of the web Code Review. For Git-Averse, a native, offline-capable diff review with inline comments for all providers would set it apart.

### Issue trackers

- **Left Panel ISSUES section:** a provider dropdown, a default filter (My Issues or All), custom filters written in the tracker's own query language, and a "+" to create.
- **Hover card** shows the title, description, status, assignee, reporter and labels.
- **Detail view:** edit title and description, change status, assign, comment, open in browser, copy link, and "Create a branch for this issue".
- **Tier pattern:** viewing and filtering is free everywhere. Create, edit and branch are paid (or public repos only for GitHub and GitLab).

### Launchpad

- Tabs: PRs, Issues, WIPs, All and Snoozed, plus Personal and Team modes.
- Workspace selector: "None" shows everything tied to your identity.
- Status bar summary shows "N PRs ready to merge" or "N with conflicts".
- PR actions: open in browser, review, checkout, checkout in worktree, close, and code suggestions.
- On-premise and serverless builds lose pinning, snoozing, saved views and Team view, because those are cloud-backed.

## Implementation notes for Git-Averse

- **Fetch:** use libgit2 `git_remote_fetch` with `GIT_FETCH_PRUNE` for auto-prune, or shell out to `git fetch --all --prune`. Run auto-fetch on a background scheduler per repo with jitter and backoff. Skip it on metered or offline networks, and never prompt for credentials during a background fetch: surface a badge instead.
- **Pull modes:**
  - "FF if possible" maps to `git pull --no-rebase` (or `merge --ff`).
  - "FF only" maps to `git pull --ff-only`.
  - "Rebase" maps to `git pull --rebase --autostash`.
  - Read the default from `pull.rebase` and `pull.ff` in git config and write it back there, so the CLI and GUI agree.
- **Push:**
  - Use `git push -u <remote> <branch>` when there is no upstream.
  - Make force push `--force-with-lease` (plus `--force-if-includes`) by default. Add a typed-confirmation dialog for protected names such as `main` and `master`. This improves on GK's plain force.
  - Push tags with `git push <remote> <tag>` or `--tags`. Delete remote branches and tags with `push --delete`.
- **Ahead/behind:** use `git_graph_ahead_behind`, or `git rev-list --left-right --count A...B`.
- **Auth: use system git as the transport by default.** That way `~/.ssh/config`, ssh-agent (OpenSSH on Windows), `credential.helper`, git-credential-manager (GCM), proxies and `http.sslCAInfo` all work without extra code, which removes GK's biggest auth pain points. If libgit2 is used, implement credential callbacks that call `git credential fill/approve/reject`.
  - **SSH key generation:** ed25519 by default (RSA 4096 as an option), with a passphrase option. Add the key to the agent, and upload it through the provider API (GitHub `POST /user/keys`, GitLab `POST /user/keys`, Bitbucket and ADO through their APIs or a copy-to-clipboard fallback).
- **Integrations: use a provider abstraction**, a `HostingProvider` interface with these methods: listRepos, createRepo, fork, listForks, listPRs, getPR, createPR, updatePR, mergePR, comments, reviews, checks, uploadSshKey, listIssues, createIssue and so on. Implement GitHub (REST plus GraphQL), GitLab (REST v4), Bitbucket Cloud (2.0), Bitbucket DC (REST 1.0) and Azure DevOps (REST 7.x).
  - **Map remotes to providers** by parsing the remote URL's host and checking it against configured accounts. This allows several accounts per provider with no "profiles" (a free win over GK's Pro gate).
  - **OAuth:** use device flow (GitHub, GitLab) or loopback-redirect PKCE so no backend server is needed. Accept PATs everywhere, and store tokens in the OS keychain (libsecret, Keychain, Credential Manager).
  - **Self-hosted** should be free: same code with a custom base URL and custom CA support. Remember Azure DevOps `visualstudio.com` URLs and normalise them to `dev.azure.com`.
- **PR checkout:** `git fetch <remote> pull/<n>/head:pr/<n>` (GitHub), `merge-requests/<n>/head` (GitLab), and for forks add a temporary remote. Then offer "Checkout in new worktree" with `git worktree add`.
- **PR diff ("View changes in PR"):** `git diff <base>...<head>` using the merge-base. Render it with the app's diff viewer and allow inline comments mapped to the provider's review-comment API (GitHub's `line`/`side` or GitLab's `position`).
- **Templates:** look for `.github/pull_request_template.md`, `.github/PULL_REQUEST_TEMPLATE/*.md`, `docs/`, the repo root, `.gitlab/merge_request_templates/*.md` and `.azuredevops/pull_request_template.md`.
- **Issue → branch:** use a configurable template such as `{type}/{key}-{slug}`, store the link in `branch.<name>.description` or app metadata, and show the tracker icon on the branch label. Add an optional commit-message prefix with the issue key (smart commits for Jira).
- **Launchpad equivalent:** an "Inbox" that merges PRs (review requested, authored, assigned, mentioned), issues and repos with uncommitted changes. Keep pin and snooze state **locally** (an SQLite or JSON settings file) so they work offline and for free.
- **UX worth copying:** split Pull button with default mode, drag-and-drop to push or create a PR, the upstream-creation prompt, CI and review icons in the PR list, hover preview cards, and the merged-PR pill (with a nudge to delete the branch).
- **UX to improve:**
  - Never require an account sign-in.
  - Keep all integrations local.
  - Give clear auth error messages that show the underlying git or HTTP error.
  - Detect branch-name case collisions before pushing.
  - Warn when the default issue tracker is disconnected, instead of failing at startup.

## Sources

- https://help.gitkraken.com/gitkraken-desktop/pushing-and-pulling/
- https://help.gitkraken.com/gitkraken-desktop/pull-requests/
- https://www.gitkraken.com/pricing
- https://help.gitkraken.com/gitkraken-desktop/github-gitkraken-desktop/
- https://help.gitkraken.com/gitkraken-desktop/github-enterprise/
- https://help.gitkraken.com/gitkraken-desktop/github-issues/
- https://help.gitkraken.com/gitkraken-desktop/gitlab-gitkraken-desktop/
- https://help.gitkraken.com/gitkraken-desktop/gitlab-self-managed/
- https://help.gitkraken.com/gitkraken-desktop/bitbucket/
- https://help.gitkraken.com/gitkraken-desktop/bitbucket-data-center
- https://help.gitkraken.com/gitkraken-desktop/azure-devops/
- https://help.gitkraken.com/gitkraken-desktop/jira/
- https://help.gitkraken.com/gitkraken-desktop/trello/
- https://help.gitkraken.com/gitkraken-desktop/gitkraken-launchpad/
- https://help.gitkraken.com/gitkraken-desktop/authentication/
- https://help.gitkraken.com/gitkraken-desktop/preferences/
- https://help.gitkraken.com/gitkraken-desktop/common-issues/
- https://help.gitkraken.com/gitkraken-desktop/current/ (release notes v12.0–v12.6)
- https://www.componentsource.com/product/gitkraken/releases (release-notes mirror, v9.9 / v10.0 / v12.x)
- https://forum.gitlab.com/t/gitkraken-constant-oauth-token-issues/38867?page=2 (pain points)
- https://thehackernews.com/2021/10/github-revoked-insecure-ssh-keys.html (GK weak SSH key incident)
- https://alternativeto.net/software/gitkraken/reviews/ (pain points: private-repo paywall, mandatory login)
- https://confluence.atlassian.com/bitbucketserver0716/personal-access-tokens-1086402495.html
