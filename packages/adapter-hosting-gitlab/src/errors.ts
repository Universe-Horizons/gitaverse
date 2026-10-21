/** Error mapping of GitLab REST responses to `AppError` (conventions of `HostingProviderPort`). */
import { AppError, type ErrorCode, type ErrorDetails } from '@git-averse/kernel';

/** What the error mapper needs of a response. */
export interface RawResponse {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly text: string;
}

const MAX_MESSAGE = 300;
const DEFAULT_RETRY_AFTER_MS = 60_000;
const MAX_RETRY_AFTER_MS = 3_600_000;

/** Builds an `AppError` with a `hosting.gitlab.*` key. */
export function gitlabError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details: ErrorDetails = {},
  retryable?: boolean,
): AppError {
  return AppError.create({
    code,
    message: { key: `hosting.gitlab.${key}`, fallback },
    details: { provider: 'gitlab', ...details },
    ...(retryable === undefined ? {} : { retryable }),
  });
}

function flatten(value: unknown, depth: number): string[] {
  if (typeof value === 'string') return [value];
  if (depth > 3 || value === null || value === undefined) return [];
  if (Array.isArray(value)) return value.flatMap((v) => flatten(v, depth + 1));
  if (typeof value === 'object') {
    return Object.entries(value as Record<string, unknown>) // object narrowed above
      .flatMap(([k, v]) => {
        const parts = flatten(v, depth + 1);
        return parts.map((p) => `${k} ${p}`);
      });
  }
  return [];
}

/**
 * The server's explanation (`message`, `error`, `error_description`), whitespace-collapsed and
 * capped; empty when the body is not JSON (HTML error pages are noise).
 */
export function serverMessage(text: string): string {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return '';
  }
  if (typeof parsed !== 'object' || parsed === null) return '';
  const rec = parsed as Record<string, unknown>; // non-null object checked above
  const parts = [rec['message'], rec['error'], rec['error_description']].flatMap((v) =>
    flatten(v, 0),
  );
  const joined = parts.join('; ').replace(/\s+/g, ' ').trim();
  return joined.length > MAX_MESSAGE ? `${joined.slice(0, MAX_MESSAGE)}...` : joined;
}

/** Milliseconds a `Retry-After` header asks for (delta seconds or HTTP date), or `undefined`. */
export function parseRetryAfter(value: string | undefined, nowMs: number): number | undefined {
  if (value === undefined) return undefined;
  const trimmed = value.trim();
  if (/^\d{1,9}$/.test(trimmed)) return clampWait(Number(trimmed) * 1000);
  // Only HTTP dates (`Wed, 21 Oct 2026 07:28:00 GMT`); Date.parse also accepts things like "-5".
  const date = /[a-z]{3}/i.test(trimmed) ? Date.parse(trimmed) : Number.NaN;
  return Number.isNaN(date) ? undefined : clampWait(date - nowMs);
}

function clampWait(ms: number): number {
  return Math.min(Math.max(ms, 0), MAX_RETRY_AFTER_MS);
}

/** How long a rate-limited response asks to wait (`Retry-After`, then `RateLimit-Reset`). */
export function retryAfterMs(headers: Readonly<Record<string, string>>, nowMs: number): number {
  const direct = parseRetryAfter(headers['retry-after'], nowMs);
  if (direct !== undefined) return direct;
  const reset = headers['ratelimit-reset'];
  if (reset !== undefined && /^\d{1,12}$/.test(reset.trim())) {
    return clampWait(Number(reset.trim()) * 1000 - nowMs);
  }
  return DEFAULT_RETRY_AFTER_MS;
}

/** Whether the response signals a rate limit. */
export function isRateLimited(res: RawResponse): boolean {
  return res.status === 429 || (res.status === 403 && res.headers['retry-after'] !== undefined);
}

const taken = /already (?:been )?(?:taken|exists?)|has already|duplicate/i;

/**
 * Maps a non-2xx response. Convention (ports.ts): 401 and 403 are `AuthFailed`, 404 `NotFound`,
 * 400/422 `InvalidArgument` (a duplicate is `PreconditionFailed/alreadyExists`), 405/406/409
 * `PreconditionFailed`, 429 and 5xx retryable `Io` (rate limits carry `retryAfterMs`).
 */
export function mapHttpError(res: RawResponse, nowMs: number): AppError {
  const detail = serverMessage(res.text);
  const suffix = detail === '' ? '' : `: ${detail}`;
  const base: ErrorDetails = { status: res.status, ...(detail === '' ? {} : { server: detail }) };
  if (isRateLimited(res)) {
    const wait = retryAfterMs(res.headers, nowMs);
    return gitlabError(
      'Io',
      'rateLimited',
      `GitLab rate limit reached; retry in ${Math.ceil(wait / 1000)} s.`,
      { ...base, reason: 'rateLimited', retryAfterMs: wait },
      true,
    );
  }
  switch (res.status) {
    case 401:
    case 403:
      return gitlabError(
        'AuthFailed',
        'authFailed',
        `GitLab refused the credentials (HTTP ${res.status})${suffix}`,
        base,
      );
    case 404:
      return gitlabError('NotFound', 'notFound', `Not found on GitLab${suffix}`, base);
    case 400:
    case 422:
      if (taken.test(detail)) {
        return gitlabError(
          'PreconditionFailed',
          'alreadyExists',
          `Already exists on GitLab${suffix}`,
          { ...base, reason: 'alreadyExists' },
        );
      }
      return gitlabError(
        'InvalidArgument',
        'invalid',
        `GitLab rejected the request${suffix}`,
        base,
      );
    case 405:
    case 406:
      return gitlabError(
        'PreconditionFailed',
        'notAllowed',
        `GitLab does not allow this change${suffix}`,
        { ...base, reason: /draft|work in progress/i.test(detail) ? 'draft' : 'notMergeable' },
      );
    case 409:
      return gitlabError('PreconditionFailed', 'conflict', `GitLab conflict${suffix}`, {
        ...base,
        reason: taken.test(detail) ? 'alreadyExists' : 'conflict',
      });
    default:
      if (res.status >= 500) {
        return gitlabError(
          'Io',
          'serverError',
          `GitLab server error (HTTP ${res.status})`,
          base,
          true,
        );
      }
      if (res.status >= 300 && res.status < 400) {
        return gitlabError(
          'Io',
          'redirect',
          `GitLab answered with a redirect (HTTP ${res.status}); check the base URL (https?).`,
          base,
          false,
        );
      }
      return gitlabError(
        'Io',
        'unexpected',
        `Unexpected GitLab answer (HTTP ${res.status})${suffix}`,
        base,
        false,
      );
  }
}
