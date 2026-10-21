/** `githubProvider`: the `ProviderFactory` of GitHub.com, GitHub Enterprise Cloud and Server. */
import { isDotCom, isGheCloud, normalizeHost, resolveEndpoints } from './config.js';
import type { OAuthEndpoints, ProviderContext, ProviderFactory } from './hosting-port.js';
import { GithubProvider } from './provider.js';

/** OAuth scopes: repositories and pull requests, organisation membership, SSH key upload. */
export const githubScopes = ['repo', 'read:org', 'write:public_key'] as const;

export const githubProvider: ProviderFactory = {
  id: 'github',
  displayName: 'GitHub',
  defaultHosts: ['github.com'],
  matches(host: string): boolean {
    const h = normalizeHost(host);
    return isDotCom(h) || isGheCloud(h);
  },
  oauth(host: string, baseUrl?: string): OAuthEndpoints | undefined {
    const eps = resolveEndpoints(host, baseUrl);
    if (!eps.ok) return undefined;
    const web = eps.value.web;
    return {
      authorizeUrl: `${web}/login/oauth/authorize`,
      tokenUrl: `${web}/login/oauth/access_token`,
      deviceAuthorizationUrl: `${web}/login/device/code`,
      scopes: githubScopes,
      pkce: true,
    };
  },
  create(ctx: ProviderContext): GithubProvider {
    return new GithubProvider(ctx, { endpoints: resolveEndpoints(ctx.host, ctx.baseUrl) });
  },
};
