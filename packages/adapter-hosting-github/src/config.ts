/**
 * Endpoint resolution and input validation: which REST/GraphQL/web URLs serve a host, and which
 * user-supplied names may be placed into a URL path or a search query.
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import type { HostedRepoId } from './hosting-port.js';

/** Resolved endpoints of one GitHub installation. */
export interface Endpoints {
  /** REST base without trailing `/` (`https://api.github.com`, `https://ghe.example.com/api/v3`). */
  readonly rest: string;
  /** GraphQL endpoint. */
  readonly graphql: string;
  /** Web origin (`https://github.com`), used for OAuth endpoints. */
  readonly web: string;
  /** The `origin` of `rest`; requests (and redirects) never leave it. */
  readonly origin: string;
}

export const invalid = (key: string, fallback: string, params?: Record<string, string>): AppError =>
  AppError.create({
    code: 'InvalidArgument',
    message: { key: `github.${key}`, fallback, ...(params === undefined ? {} : { params }) },
  });

const dotComHosts: ReadonlySet<string> = new Set([
  'github.com',
  'www.github.com',
  'api.github.com',
]);

/** Lower-cases a host and drops a trailing dot. */
export function normalizeHost(host: string): string {
  return host.trim().toLowerCase().replace(/\.$/, '');
}

/** Whether `host` is github.com (or an alias of it). */
export function isDotCom(host: string): boolean {
  return dotComHosts.has(normalizeHost(host)) || normalizeHost(host) === 'ssh.github.com';
}

/** GitHub Enterprise Cloud with data residency (`octocorp.ghe.com`). */
export function isGheCloud(host: string): boolean {
  return normalizeHost(host).endsWith('.ghe.com');
}

function stripSlashes(path: string): string {
  let end = path.length;
  while (end > 0 && path.charCodeAt(end - 1) === 47) end--;
  return path.slice(0, end);
}

function parseBase(baseUrl: string): Result<URL> {
  let url: URL;
  try {
    url = new URL(baseUrl);
  } catch {
    return err(invalid('config.baseUrl', 'The GitHub base URL is not a valid URL.'));
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:')
    return err(invalid('config.baseUrl', 'The GitHub base URL must be http or https.'));
  if (url.username !== '' || url.password !== '')
    return err(invalid('config.baseUrl', 'The GitHub base URL must not contain credentials.'));
  return ok(url);
}

/**
 * The endpoints for `host`, optionally overridden by `baseUrl` (web or API URL).
 *
 * - github.com: `https://api.github.com`, GraphQL `https://api.github.com/graphql`.
 * - `*.ghe.com`: `https://api.<host>`.
 * - GitHub Enterprise Server: `https://<host>/api/v3` and `https://<host>/api/graphql`.
 * - A `baseUrl` ending in `/api/v3` is taken as the REST base; `https://api.github.com` and
 *   `https://api.*.ghe.com` bases use the `/graphql` form; any other base gets `/api/v3` appended.
 */
export function resolveEndpoints(host: string, baseUrl?: string): Result<Endpoints> {
  const h = normalizeHost(host);
  if (h === '' || /[\s/\\@?#]/.test(h)) return err(invalid('config.host', 'Invalid host name.'));
  if (baseUrl === undefined) {
    if (isDotCom(h)) return ok(fromApiHost('https://api.github.com', 'https://github.com'));
    const own = parseBase(`https://${h}`);
    if (!own.ok) return err(invalid('config.host', 'Invalid host name.'));
    if (isGheCloud(h)) {
      const api = parseBase(`https://api.${h}`);
      return api.ok
        ? ok(fromApiHost(api.value.origin, own.value.origin))
        : err(invalid('config.host', 'Invalid host name.'));
    }
    return ok(fromGhes(own.value.origin, own.value.origin));
  }
  const parsed = parseBase(baseUrl);
  if (!parsed.ok) return parsed;
  const url = parsed.value;
  const origin = url.origin;
  const path = stripSlashes(url.pathname);
  const lowerHost = url.hostname.toLowerCase();
  if (lowerHost === 'api.github.com') return ok(fromApiHost(origin, 'https://github.com'));
  if (lowerHost.startsWith('api.') && lowerHost.endsWith('.ghe.com'))
    return ok(fromApiHost(origin, `${url.protocol}//${lowerHost.slice(4)}`));
  if (path.endsWith('/api/v3')) return ok(fromGhes(origin + path.slice(0, -7), origin));
  if (path.endsWith('/api/graphql')) return ok(fromGhes(origin + path.slice(0, -12), origin));
  return ok(fromGhes(origin + path, origin));
}

function fromApiHost(api: string, web: string): Endpoints {
  return { rest: api, graphql: `${api}/graphql`, web, origin: new URL(api).origin };
}

/** `root` is the instance root (scheme, host and optional subpath); REST lives under `/api/v3`. */
function fromGhes(root: string, web: string): Endpoints {
  return {
    rest: `${root}/api/v3`,
    graphql: `${root}/api/graphql`,
    web,
    origin: new URL(root).origin,
  };
}

const segment = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const nameSegment = /^[A-Za-z0-9._-]+$/;

/** Validates a repository id and returns the `owner/name` URL path (each segment encoded). */
export function repoPath(id: HostedRepoId): Result<string> {
  if (!segment.test(id.owner) || id.owner.includes('..') || id.owner.endsWith('.'))
    return err(invalid('repo.owner', 'Invalid repository owner: {owner}', { owner: id.owner }));
  if (!nameSegment.test(id.name) || id.name === '.' || id.name === '..')
    return err(invalid('repo.name', 'Invalid repository name: {name}', { name: id.name }));
  return ok(`${encodeURIComponent(id.owner)}/${encodeURIComponent(id.name)}`);
}

const loginPattern = /^[A-Za-z0-9](?:[A-Za-z0-9-]|\[bot\])*$/;

/** Whether `login` is safe to embed in a search qualifier or URL path. */
export function validLogin(login: string): boolean {
  return login.length > 0 && login.length <= 100 && loginPattern.test(login);
}

/** Validates a login; the error names what it was used for. */
export function checkLogin(login: string, what: string): Result<string> {
  return validLogin(login)
    ? ok(login)
    : err(invalid('login', 'Invalid {what}: {login}', { what, login }));
}

/** Validates a positive integer pull request or issue number. */
export function checkNumber(n: number): Result<number> {
  return Number.isSafeInteger(n) && n > 0
    ? ok(n)
    : err(invalid('number', 'Invalid number: {n}', { n: String(n) }));
}

/** Validates a git ref name for use in a URL path or search qualifier (no control or space chars). */
export function checkRef(ref: string): Result<string> {
  // eslint-disable-next-line no-control-regex -- control characters are exactly what is refused
  if (ref.length === 0 || ref.length > 1024 || /[\u0000-\u001f\u007f\s~^:?*[\\]/.test(ref))
    return err(invalid('ref', 'Invalid ref name.'));
  if (ref.includes('..') || ref.startsWith('/') || ref.endsWith('/'))
    return err(invalid('ref', 'Invalid ref name.'));
  return ok(ref);
}

/** Encodes a ref (or file path) segment by segment, keeping `/`. */
export function encodePath(path: string): string {
  return path.split('/').map(encodeURIComponent).join('/');
}

/** `perPage` clamped to 1..100 (default 30). */
export function clampPerPage(perPage: number | undefined): number {
  if (perPage === undefined || !Number.isFinite(perPage)) return 30;
  return Math.min(100, Math.max(1, Math.trunc(perPage)));
}

/** Parses an opaque cursor (a page number) back; `undefined` input is page 1. */
export function parseCursor(cursor: string | undefined): Result<number> {
  if (cursor === undefined) return ok(1);
  if (!/^[1-9]\d{0,5}$/.test(cursor)) return err(invalid('cursor', 'Invalid page cursor.'));
  return ok(Number(cursor));
}
