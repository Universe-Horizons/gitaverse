/** OAuth 2 endpoints of GitLab (authorization code with PKCE, device authorization grant). */
import type { OAuthEndpoints, RemotePathInput, HostedRepoId } from './provider-types.js';
import { splitFullPath, webBase } from './urls.js';

/** Scopes GitLab's connection needs: the REST API (merge requests, issues, keys). */
export const gitlabScopes: readonly string[] = ['api'];

/** The endpoints below the instance's web root; `undefined` for an invalid host or base URL. */
export function gitlabOAuth(host: string, baseUrl?: string): OAuthEndpoints | undefined {
  const web = webBase(host, baseUrl);
  if (web === undefined) return undefined;
  return {
    authorizeUrl: `${web}/oauth/authorize`,
    tokenUrl: `${web}/oauth/token`,
    deviceAuthorizationUrl: `${web}/oauth/authorize_device`,
    scopes: gitlabScopes,
    pkce: true,
  };
}

/**
 * Subgroups make the owner several segments (`group/sub/project`): everything before the last
 * segment. A path with fewer than two segments, or an empty or dot segment, is no repository.
 */
export function parseGitlabRemotePath(input: RemotePathInput): HostedRepoId | undefined {
  const segments = input.path.split('/');
  if (segments.length < 2 || segments.some((s) => s === '' || s === '.' || s === '..'))
    return undefined;
  return splitFullPath(input.host, input.path);
}
