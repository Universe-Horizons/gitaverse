/**
 * M-39 `adapter-hosting-gitea` (milestone 0.5): `HostingProviderPort` for Gitea and Forgejo
 * (REST API v1, personal access tokens). Feature F-118. Every request goes through
 * `HttpClientPort`, so the host's proxy/CA settings apply and tests use recorded HTTP.
 *
 * Deviations and as-built notes (kept minimal):
 *
 * 1. Port types. `@git-averse/ports` has no hosting ports yet, so `hosting-port.ts` is a verbatim
 *    copy of integration-core's `ports.ts` (types only); `hosting-provider.contract.ts` is a copy
 *    of its contract suite. Both become re-exports when the lead moves them into `ports`.
 * 2. Additive exports next to `giteaProvider`: the `GiteaProvider` class (direct construction in
 *    tests and for a custom `id`, e.g. a Forgejo-labelled connection) and `GiteaClient`.
 * 3. Gitea has no server-side filter for pull request `assignee`, `reviewer`, `head`, `base` and
 *    `search`, nor for the `merged` state: they are applied to each page, so a page may hold fewer
 *    than `perPage` items while `nextCursor` still points on. `search` is a case-insensitive
 *    substring match on title and body (Gitea has no PR search syntax); for repositories it is
 *    `/repos/search`. Gitea clamps `perPage` to its `MAX_RESPONSE_ITEMS` (50 by default).
 * 4. Drafts are the `WIP:` title prefix (Gitea's default and Forgejo's); `title` is returned
 *    without it and `draft` is true. `warning` commit statuses map to `pending` (not green).
 * 5. `pullRequests.get` also reads the review list (open pull requests only) for `reviewState`;
 *    the list view derives only `reviewRequired` from the requested reviewers.
 * 6. Multi-step writes roll back: a `pullRequests.create` whose reviewer request fails closes
 *    the new pull request again and returns the reviewer error; an `issues.update` whose label
 *    write fails restores the previous title, body, state and assignees.
 * 7. Pull request templates are found by reading the root, `.gitea`, `.github` and `docs`
 *    directories (`PULL_REQUEST_TEMPLATE[.md|.txt]` is `default`; a `PULL_REQUEST_TEMPLATE/`
 *    directory yields one template per file), at most 20.
 * 8. OAuth: authorization-code with PKCE against `<web>/login/oauth/*`; Gitea has no device flow.
 *    The OAuth application (client id) is registered per server, so the host supplies it.
 * 9. `parseRemotePath` takes the last two path segments as `owner/name`, so remotes of a sub-path
 *    installation (`https://example.com/gitea/owner/name.git`) are recognised.
 * 10. `pullRequests.merge` with `expectedHeadSha` (full or abbreviated) checks it against the
 *    pull request first and sends the full head as `head_commit_id` (Gitea compares it exactly).
 */
export { giteaProvider } from './factory.js';
export { GiteaProvider, type GiteaProviderOptions } from './provider.js';
export { GiteaClient, defaultRetryPolicy, type RetryPolicy } from './client.js';
export { resolveEndpoints, type Endpoints } from './config.js';
