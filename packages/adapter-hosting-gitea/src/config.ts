/**
 * Endpoint resolution and input validation: which REST URL serves a host, and which user-supplied
 * names may be placed into a URL path or a query string.
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import type { HostedRepoId } from './hosting-port.js';

/** Resolved endpoints of one Gitea or Forgejo installation. */
export interface Endpoints {
  /** REST base without trailing `/` (`https://codeberg.org/api/v1`). */
  readonly api: string;
  /** Web root without trailing `/` (`https://codeberg.org`, `https://git.example.com/gitea`). */
  readonly web: string;
  /** The `origin` of `api`; requests (and redirects) never leave it. */
  readonly origin: string;
}

export const invalid = (key: string, fallback: string, params?: Record<string, string>): AppError =>
  AppError.create({
    code: 'InvalidArgument',
    message: { key: `gitea.${key}`, fallback, ...(params === undefined ? {} : { params }) },
  });

/** Lower-cases a host and drops a trailing dot. */
export function normalizeHost(host: string): string {
  return host
    .trim()
    .toLowerCase()
    .replace(/\.(?=:\d+$)|\.$/, '');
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
    return err(invalid('config.baseUrl', 'The Gitea base URL is not a valid URL.'));
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:')
    return err(invalid('config.baseUrl', 'The Gitea base URL must be http or https.'));
  if (url.username !== '' || url.password !== '')
    return err(invalid('config.baseUrl', 'The Gitea base URL must not contain credentials.'));
  return ok(url);
}

/**
 * The endpoints for `host`, optionally overridden by `baseUrl` (web or API URL).
 *
 * - No `baseUrl`: `https://<host>/api/v1`.
 * - A `baseUrl` is the web root of the installation (a sub-path install such as
 *   `https://example.com/gitea` is supported); a trailing `/api/v1` or `/api/swagger` is removed.
 */
export function resolveEndpoints(host: string, baseUrl?: string): Result<Endpoints> {
  const h = normalizeHost(host);
  if (h === '' || /[\s/\\@?#]/.test(h)) return err(invalid('config.host', 'Invalid host name.'));
  let root: string;
  if (baseUrl === undefined) {
    let parsedHost: URL;
    try {
      parsedHost = new URL(`https://${h}`);
    } catch {
      return err(invalid('config.host', 'Invalid host name.'));
    }
    root = parsedHost.origin;
  } else {
    const parsed = parseBase(baseUrl);
    if (!parsed.ok) return parsed;
    const url = parsed.value;
    let path = stripSlashes(url.pathname);
    for (const suffix of ['/api/v1', '/api/swagger']) {
      if (path.toLowerCase().endsWith(suffix)) path = path.slice(0, -suffix.length);
    }
    root = url.origin + path;
  }
  return ok({ api: `${root}/api/v1`, web: root, origin: new URL(root).origin });
}

const ownerPattern = /^[A-Za-z0-9_.-]+$/;
const namePattern = /^[A-Za-z0-9_.-]+$/;
const dots = /^\.+$/;

/** Validates a repository id and returns the `owner/name` URL path (each segment encoded). */
export function repoPath(id: HostedRepoId): Result<string> {
  if (!ownerPattern.test(id.owner) || dots.test(id.owner) || id.owner.length > 255)
    return err(invalid('repo.owner', 'Invalid repository owner: {owner}', { owner: id.owner }));
  if (!namePattern.test(id.name) || dots.test(id.name) || id.name.length > 255)
    return err(invalid('repo.name', 'Invalid repository name: {name}', { name: id.name }));
  return ok(`${encodeURIComponent(id.owner)}/${encodeURIComponent(id.name)}`);
}

/** Validates an owner (user or organisation) name. */
export function checkOwner(owner: string): Result<string> {
  return ownerPattern.test(owner) && !dots.test(owner) && owner.length <= 255
    ? ok(owner)
    : err(invalid('repo.owner', 'Invalid repository owner: {owner}', { owner }));
}

const loginPattern = /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/;

/** Whether `login` is safe to embed in a URL path or query value. */
export function validLogin(login: string): boolean {
  return login.length > 0 && login.length <= 255 && loginPattern.test(login);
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

/** Validates a git ref name for use in a URL path or query value (no control or space chars). */
export function checkRef(ref: string): Result<string> {
  // eslint-disable-next-line no-control-regex -- control characters are exactly what is refused
  if (ref.length === 0 || ref.length > 1024 || /[\u0000-\u001f\u007f\s~^:?*[\\]/.test(ref))
    return err(invalid('ref', 'Invalid ref name.'));
  if (ref.includes('..') || ref.startsWith('/') || ref.endsWith('/'))
    return err(invalid('ref', 'Invalid ref name.'));
  return ok(ref);
}

/** Validates a head branch for a pull request (`:` is not allowed; the adapter adds `owner:`). */
export function checkBranch(branch: string): Result<string> {
  return checkRef(branch);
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
