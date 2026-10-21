/**
 * M-35 `adapter-hosting-gitlab` (milestone 0.5): `HostingProviderPort` for GitLab.com and
 * self-managed GitLab over the REST API v4 (F-103, F-110). PAT and OAuth tokens are both sent as
 * `Authorization: Bearer`; SSH key upload is `POST /user/keys`.
 *
 * Deviations from the plan, kept minimal:
 *
 * 1. Port types. The hosting port lives in `application/src/integrations/ports.ts` (M-33) and
 *    adapters may not import `application`, so `provider-types.ts` repeats its type-only
 *    declarations. TypeScript is structural, so `gitlabProvider` is a `ProviderFactory` of M-33
 *    as is. It becomes a re-export when the lead moves the ports into `@git-averse/ports`.
 *    The shared contract suite is vendored the same way (`hosting-provider.contract.ts`).
 * 2. `createGitlabProvider(options)` is additive: it takes a `RetryPolicy` (attempts, backoff,
 *    longest `Retry-After` waited for); `gitlabProvider` is `createGitlabProvider()`.
 * 3. Cursors are `p<page>` (GitLab offset pagination, `x-next-page`).
 * 4. Requests never follow redirects (the token must not travel to another origin); a 3xx is an
 *    `Io` error that names the base URL as the likely cause.
 * 5. Limits of the GitLab REST API, surfaced as documented behaviour:
 *    - `review` with `requestChanges` is `Unsupported` (`details.feature`
 *      `review.requestChanges`); there is no REST endpoint for it.
 *    - A review posts line comments, then the summary note, then the approval; a failure part
 *      way leaves the earlier ones posted and reports `details.postedComments` (and, when the
 *      approval fails, `details.postedSummary`).
 *    - `merge` resolves an abbreviated `expectedHeadSha` to the full head first (GitLab compares
 *      `sha` exactly).
 *    - `merge` with `rebase` rebases first (polling up to 20 s), then merges the new head;
 *      GitLab applies the project's merge method otherwise.
 *    - `pullRequests.list` filters `head` by branch name only (`owner:` is ignored).
 *    - `reviewState` of a listing comes from `detailed_merge_status` only; `get` also reads the
 *      approvals (best effort).
 *    - Labels must not contain commas (the API takes a comma-separated list).
 *    - `diff` uses `raw_diffs` and falls back to rendering `/changes` on older servers.
 */
import { GitlabClient, defaultRetryPolicy, type RetryPolicy } from './client.js';
import { gitlabOAuth, parseGitlabRemotePath } from './oauth.js';
import type { ProviderContext, ProviderFactory } from './provider-types.js';
import { GitlabProvider } from './provider.js';

export { GitlabClient, defaultRetryPolicy, type RetryPolicy } from './client.js';
export { GitlabProvider } from './provider.js';
export { gitlabOAuth, gitlabScopes, parseGitlabRemotePath } from './oauth.js';
export { mapHttpError, parseRetryAfter } from './errors.js';
export type * from './provider-types.js';

/** Options of {@link createGitlabProvider}. */
export interface GitlabProviderOptions {
  readonly retry?: Partial<RetryPolicy>;
}

/** Builds the GitLab factory; the retry policy applies to every connection it creates. */
export function createGitlabProvider(options: GitlabProviderOptions = {}): ProviderFactory {
  const retry: RetryPolicy = { ...defaultRetryPolicy, ...options.retry };
  return {
    id: 'gitlab',
    displayName: 'GitLab',
    defaultHosts: ['gitlab.com'],
    matches: (host) => host.toLowerCase().replace(/:443$/, '') === 'gitlab.com',
    parseRemotePath: parseGitlabRemotePath,
    oauth: gitlabOAuth,
    create: (ctx: ProviderContext) => new GitlabProvider(ctx, new GitlabClient(ctx, retry)),
  };
}

/** The GitLab provider factory (GitLab.com and self-managed). */
export const gitlabProvider: ProviderFactory = createGitlabProvider();
