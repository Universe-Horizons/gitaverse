/** URL building and parsing for Bitbucket Data Center: base URLs with context paths, repo paths. */
import type { Result } from '@git-averse/kernel';

import type { HostedRepoId, RemotePathInput } from './ports.js';
import { dcFail, hasControlChar, hostName, normalizeHost } from './util.js';

/** REST families of a Data Center server, each below `<root>/rest/<family>/1.0`. */
export type ApiFamily = 'api' | 'ssh' | 'build' | 'branchUtils' | 'root';

/** The resolved server location. */
export interface ServerBase {
  /** `https://host[:port][/context]` without trailing slash; the web UI lives here. */
  readonly root: string;
}

const restSuffix = /\/rest(?:\/(?:api|latest)(?:\/(?:1\.0|latest))?)?$/i;

/**
 * Resolves the server root from the configured base URL (web or REST URL, with or without a
 * context path such as `/bitbucket`) or, when absent, from the host name over HTTPS.
 * Credentials embedded in the URL are dropped; only `http:` and `https:` are accepted.
 */
export function resolveServerBase(host: string, baseUrl: string | undefined): Result<ServerBase> {
  const raw = baseUrl === undefined || baseUrl.trim() === '' ? `https://${host}` : baseUrl.trim();
  let u: URL;
  try {
    u = new URL(raw);
  } catch (e: unknown) {
    if (e instanceof TypeError) {
      return dcFail('InvalidArgument', 'baseUrl', 'The Bitbucket base URL is not a valid URL.');
    }
    throw e;
  }
  if (u.protocol !== 'https:' && u.protocol !== 'http:') {
    return dcFail('InvalidArgument', 'baseUrl.scheme', 'The Bitbucket base URL must be http(s).');
  }
  let path = u.pathname.replace(/\/{2,}/g, '/').replace(/\/+$/, '');
  path = path.replace(restSuffix, '');
  return { ok: true, value: { root: `${u.protocol}//${u.host}${path}` } };
}

/** Absolute URL of `path` (starts with `/`) in `family`. */
export function familyUrl(root: string, family: ApiFamily, path: string): string {
  switch (family) {
    case 'api':
      return `${root}/rest/api/1.0${path}`;
    case 'ssh':
      return `${root}/rest/ssh/1.0${path}`;
    case 'build':
      return `${root}/rest/build-status/1.0${path}`;
    case 'branchUtils':
      return `${root}/rest/branch-utils/1.0${path}`;
    case 'root':
      return `${root}${path}`;
  }
}

/** Query string of the defined values, keys in insertion order; `undefined` values skipped. */
export function queryString(q: Readonly<Record<string, string | number | undefined>>): string {
  const parts: string[] = [];
  for (const [k, v] of Object.entries(q)) {
    if (v === undefined) continue;
    parts.push(`${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`);
  }
  return parts.length === 0 ? '' : `?${parts.join('&')}`;
}

/** A project key / repository slug / user name usable as one URL path segment. */
export function validSegment(s: string): boolean {
  return (
    s.length > 0 &&
    s.length <= 255 &&
    !s.includes('/') &&
    !s.includes('\\') &&
    s !== '.' &&
    s !== '..' &&
    !hasControlChar(s)
  );
}

/** `/projects/<key>/repos/<slug>` for a validated id, or `Err(InvalidArgument)`. */
export function repoPath(id: HostedRepoId): Result<string> {
  if (!validSegment(id.owner) || !validSegment(id.name)) {
    return dcFail(
      'InvalidArgument',
      'repo',
      'The repository id is not a valid project key and slug.',
    );
  }
  return {
    ok: true,
    value: `/projects/${encodeURIComponent(id.owner)}/repos/${encodeURIComponent(id.name)}`,
  };
}

/** Removes `user[:password]@` from an absolute URL (clone links of Data Center embed the user). */
export function stripUserinfo(href: string): string {
  try {
    const u = new URL(href);
    if (u.username === '' && u.password === '') return href;
    u.username = '';
    u.password = '';
    return u.toString();
  } catch (e: unknown) {
    if (e instanceof TypeError) return href;
    throw e;
  }
}

/** Whether `a` and `b` name the same server host, ignoring ports (ssh and https differ). */
export function sameServerHost(a: string, b: string): boolean {
  return hostName(normalizeHost(a)) === hostName(normalizeHost(b));
}

/**
 * Repository named by a remote path: `[context/]scm/<KEY>/<slug>` for HTTP(S) and
 * `<KEY>/<slug>` for ssh / git URLs (`ssh://git@host:7999/KEY/slug.git`). Personal projects use
 * `~user` as the key. Anything else is not a Data Center repository.
 */
export function parseDcRemotePath(input: RemotePathInput): HostedRepoId | undefined {
  const segs = input.path.split('/');
  if (segs.some((s) => s.length === 0)) return undefined;
  if (input.scheme === 'https' || input.scheme === 'http') {
    const i = segs.length - 3;
    const marker = segs[i];
    if (marker?.toLowerCase() !== 'scm' || i < 0) return undefined;
    return idOf(input.host, segs[i + 1], segs[i + 2]);
  }
  if (segs.length !== 2) return undefined;
  return idOf(input.host, segs[0], segs[1]);
}

function idOf(
  host: string,
  owner: string | undefined,
  name: string | undefined,
): HostedRepoId | undefined {
  if (owner === undefined || name === undefined) return undefined;
  if (!validSegment(owner) || !validSegment(name)) return undefined;
  return { host, owner, name };
}
