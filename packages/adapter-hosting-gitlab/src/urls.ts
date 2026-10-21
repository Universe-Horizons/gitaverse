/** Base URLs, project paths, query strings and cursors of the GitLab REST API (v4). */
import { err, ok, type Result } from '@git-averse/kernel';

import { gitlabError } from './errors.js';
import type { HostedPageQuery, HostedRepoId } from './provider-types.js';

/** The web root (`https://gitlab.com`, `https://host/gitlab`) and the API root below it. */
export interface Bases {
  readonly web: string;
  readonly api: string;
}

const hostPattern = /^(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[0-9a-f:.]+\])(?::\d{1,5})?$/i;

/**
 * Resolves the web and API roots. `baseUrl` may be the instance root, a root with a relative
 * URL path (`https://corp.example/gitlab`) or the API root itself (`.../api/v4`); credentials,
 * query and fragment in it are refused.
 */
export function resolveBases(host: string, baseUrl?: string): Result<Bases> {
  if (baseUrl === undefined) {
    if (!hostPattern.test(host)) {
      return err(gitlabError('InvalidArgument', 'badHost', 'The GitLab host name is invalid.'));
    }
    const web = `https://${host.toLowerCase()}`;
    return ok({ web, api: `${web}/api/v4` });
  }
  let url: URL;
  try {
    url = new URL(baseUrl);
  } catch {
    return err(gitlabError('InvalidArgument', 'badBaseUrl', 'The GitLab base URL is invalid.'));
  }
  if (
    (url.protocol !== 'https:' && url.protocol !== 'http:') ||
    url.username !== '' ||
    url.password !== '' ||
    url.search !== '' ||
    url.hash !== ''
  ) {
    return err(
      gitlabError(
        'InvalidArgument',
        'badBaseUrl',
        'The GitLab base URL must be an http(s) URL without credentials, query or fragment.',
      ),
    );
  }
  const path = url.pathname.replace(/\/+$/, '').replace(/\/api\/v4$/i, '');
  const web = `${url.origin}${path}`;
  return ok({ web, api: `${web}/api/v4` });
}

/** The web root of `host` for OAuth endpoints (no validation errors: `undefined` when invalid). */
export function webBase(host: string, baseUrl?: string): string | undefined {
  const r = resolveBases(host, baseUrl);
  return r.ok ? r.value.web : undefined;
}

function badSegment(s: string): boolean {
  // eslint-disable-next-line no-control-regex -- control characters are never part of a path
  return s === '' || s === '.' || s === '..' || /[\u0000-\u001f\u007f\\]/.test(s);
}

/** Validates a repository id (no empty or dot segments, no control characters). */
export function checkRepoId(id: HostedRepoId): Result<string> {
  const full = `${id.owner}/${id.name}`;
  if (id.name.includes('/') || full.split('/').some(badSegment)) {
    return err(
      gitlabError('InvalidArgument', 'badRepo', 'The repository path is invalid.', { path: full }),
    );
  }
  return ok(full);
}

/** `projects/<url-encoded full path>`; slashes of nested groups become `%2F`. */
export function projectPath(id: HostedRepoId): Result<string> {
  const full = checkRepoId(id);
  return full.ok ? ok(`projects/${encodeURIComponent(full.value)}`) : full;
}

/** `owner/name` split at the last slash; `undefined` without an owner. */
export function splitFullPath(host: string, full: string): HostedRepoId | undefined {
  const slash = full.lastIndexOf('/');
  if (slash <= 0 || slash === full.length - 1) return undefined;
  return { host, owner: full.slice(0, slash), name: full.slice(slash + 1) };
}

/** Appends a query string built from the defined, non-empty values. */
export function withQuery(
  path: string,
  query: Readonly<Record<string, string | number | boolean | undefined>>,
): string {
  const params = new URLSearchParams();
  for (const [k, v] of Object.entries(query)) {
    if (v === undefined || v === '') continue;
    params.set(k, String(v));
  }
  const text = params.toString();
  return text === '' ? path : `${path}?${text}`;
}

const MAX_PAGE = 999_999;

/** Cursors are `p<page>`; opaque to callers. */
export function encodeCursor(page: number): string {
  return `p${page}`;
}

/** Parses a cursor; `undefined` when it was not produced by {@link encodeCursor}. */
export function decodeCursor(cursor: string): number | undefined {
  const m = /^p([1-9]\d{0,5})$/.exec(cursor);
  if (m === null) return undefined;
  const page = Number(m[1]);
  return page <= MAX_PAGE ? page : undefined;
}

/** Default and maximum page size. */
export const DEFAULT_PER_PAGE = 30;
export const MAX_PER_PAGE = 100;

/** `page` and `per_page` for a page query; Err for a foreign cursor. */
export function pageParams(
  q: HostedPageQuery | undefined,
): Result<{ page: number; per_page: number }> {
  let page = 1;
  if (q?.cursor !== undefined) {
    const decoded = decodeCursor(q.cursor);
    if (decoded === undefined) {
      return err(gitlabError('InvalidArgument', 'badCursor', 'The page cursor is not valid.'));
    }
    page = decoded;
  }
  const raw = q?.perPage;
  const perPage =
    raw === undefined || !Number.isFinite(raw)
      ? DEFAULT_PER_PAGE
      : Math.min(MAX_PER_PAGE, Math.max(1, Math.trunc(raw)));
  return ok({ page, per_page: perPage });
}

/** The cursor of the page after the current one from `x-next-page`, or `null`. */
export function nextCursor(headers: Readonly<Record<string, string>>): string | null {
  const next = headers['x-next-page']?.trim();
  if (next === undefined || next === '') return null;
  const n = /^[1-9]\d{0,5}$/.test(next) ? Number(next) : 0;
  return n > 0 && n <= MAX_PAGE ? encodeCursor(n) : null;
}
