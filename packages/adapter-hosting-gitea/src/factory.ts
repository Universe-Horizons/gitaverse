/** The `ProviderFactory` of Gitea and Forgejo. */
import { normalizeHost, resolveEndpoints } from './config.js';
import type {
  HostedRepoId,
  OAuthEndpoints,
  ProviderContext,
  ProviderFactory,
  RemotePathInput,
} from './hosting-port.js';
import { GiteaProvider } from './provider.js';

/** SaaS hosts served without an account configuration. */
const defaultHosts: readonly string[] = ['codeberg.org'];

const segment = /^[A-Za-z0-9_.-]+$/;
const dotsOnly = /^\.+$/;

/**
 * `owner/name` of a remote path: the last two segments. Gitea has no deeper layout, so leading
 * segments are the sub-path of an installation (`https://example.com/gitea/owner/name.git`).
 */
function parseRemotePath(input: RemotePathInput): HostedRepoId | undefined {
  const parts = input.path.split('/').filter((s) => s !== '');
  if (parts.length < 2) return undefined;
  if (parts.some((p) => !segment.test(p) || dotsOnly.test(p))) return undefined;
  const owner = parts[parts.length - 2];
  const name = parts[parts.length - 1];
  if (owner === undefined || name === undefined) return undefined;
  return { host: normalizeHost(input.host), owner, name };
}

/**
 * Gitea / Forgejo plug-in. `defaultHosts` lists Codeberg (a Forgejo SaaS); every other server is
 * self-hosted and reached through an account with its host (and `baseUrl` for sub-path installs).
 */
export const giteaProvider: ProviderFactory = {
  id: 'gitea',
  displayName: 'Gitea / Forgejo',
  defaultHosts,
  matches: (host) => defaultHosts.includes(normalizeHost(host)),
  parseRemotePath,
  oauth(host: string, baseUrl?: string): OAuthEndpoints | undefined {
    const eps = resolveEndpoints(host, baseUrl);
    if (!eps.ok) return undefined;
    return {
      authorizeUrl: `${eps.value.web}/login/oauth/authorize`,
      tokenUrl: `${eps.value.web}/login/oauth/access_token`,
      scopes: ['read:user', 'write:repository', 'write:issue', 'write:user'],
      pkce: true,
    };
  },
  create: (ctx: ProviderContext) => new GiteaProvider(ctx),
};
