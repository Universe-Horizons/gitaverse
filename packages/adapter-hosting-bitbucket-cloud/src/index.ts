/**
 * M-36 `adapter-hosting-bitbucket-cloud`: `HostingProviderPort` for Bitbucket Cloud (REST 2.0).
 *
 * Deviations from the plan and decisions (all minimal and justified):
 *
 * 1. Port types are mirrored in `provider-types.ts`. They are declared in application
 *    (`integrations/ports.ts`), which an L4 adapter may not import; the file is a verbatim copy
 *    and becomes a re-export when the lead moves the declarations into `@git-averse/ports`. The
 *    contract suite is mirrored the same way (`hosting-provider.contract.ts`).
 * 2. Credentials: a stored token containing `:` is an app password (`user:app_password`, HTTP
 *    Basic); otherwise it is an OAuth 2 access token (Bearer). The header is a `Secret`.
 * 3. Bitbucket has no PR labels or assignees, no PR checkout ref and no PR templates API:
 *    labels/assignees give `Unsupported` (`details.feature`) rather than being dropped silently,
 *    `checkoutRef` is absent and `templates()` is empty. Issues have one assignee and no labels.
 * 4. `mergeable` is always `null` (not reported). `expectedHeadSha` is checked against a fresh
 *    read of the pull request just before merging (Bitbucket has no atomic guard).
 * 5. Retry with backoff (3 attempts, 200 ms then 800 ms, on the injected clock) applies to GET and
 *    HEAD only: transport `Io`, 502/503/504 and rate limits that ask for <= 5 s. Writes never retry.
 *    `o.timeoutMs` is one deadline per public operation (all requests, retry waits, merge polls).
 * 6. Credentials never leave the API origin: pagination cursors and redirects that point elsewhere
 *    are refused.
 * 7. `review` posts line comments, the body, then approves/requests changes; on a failure it
 *    deletes the comments already posted and reports `details.partial`.
 * 8. OAuth endpoints are the documented authorize/token URLs; Bitbucket needs the consumer secret
 *    (`OAuthClient.clientSecret`) and has no device flow.
 */
import { DEFAULT_API_BASE } from './api.js';
import type {
  HostedRepoId,
  OAuthEndpoints,
  ProviderContext,
  ProviderFactory,
  RemotePathInput,
} from './provider-types.js';
import { BitbucketCloudProvider, DEFAULT_HOSTS, PROVIDER_ID } from './provider.js';

const oauthScopes = [
  'account',
  'repository',
  'repository:write',
  'pullrequest',
  'pullrequest:write',
  'issue',
  'issue:write',
] as const;

/** The plug-in registered in `ProviderRegistry`. */
export const bitbucketCloudProvider: ProviderFactory = {
  id: PROVIDER_ID,
  displayName: 'Bitbucket Cloud',
  defaultHosts: ['bitbucket.org'],
  matches: (host: string): boolean => DEFAULT_HOSTS.includes(host.toLowerCase()),
  parseRemotePath(input: RemotePathInput): HostedRepoId | undefined {
    const [owner, name, ...rest] = input.path.split('/');
    if (owner === undefined || name === undefined || rest.length > 0) return undefined;
    if ([owner, name].some((p) => p === '' || p === '.' || p === '..')) return undefined;
    return { host: input.host, owner, name };
  },
  oauth(host: string): OAuthEndpoints | undefined {
    if (!DEFAULT_HOSTS.includes(host.toLowerCase())) return undefined;
    return {
      authorizeUrl: 'https://bitbucket.org/site/oauth2/authorize',
      tokenUrl: 'https://bitbucket.org/site/oauth2/access_token',
      scopes: oauthScopes,
    };
  },
  create: (ctx: ProviderContext) => new BitbucketCloudProvider(ctx),
};

export { BitbucketCloudProvider, DEFAULT_API_BASE };
