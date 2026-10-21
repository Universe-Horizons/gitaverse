/** HTTP response to `AppError` mapping, following the conventions of the hosting port. */
import { AppError } from '@git-averse/kernel';
import type { HttpResponse } from '@git-averse/ports';

import { isObj, obj, parseJson, str } from './json.js';

const MAX_MESSAGE = 300;
const MAX_RETRY_AFTER_MS = 3_600_000;
const DEFAULT_RATE_LIMIT_MS = 60_000;

/** Milliseconds a `Retry-After` header asks to wait (seconds or HTTP date); `undefined` if none. */
export function retryAfterMs(
  headers: Readonly<Record<string, string>>,
  nowMs: number,
): number | undefined {
  const raw = headers['retry-after']?.trim();
  if (raw === undefined || raw === '') return undefined;
  if (/^\d+$/.test(raw)) return Math.min(Number(raw) * 1000, MAX_RETRY_AFTER_MS);
  if (!/[A-Za-z]/.test(raw)) return undefined;
  const at = Date.parse(raw);
  if (!Number.isFinite(at)) return undefined;
  return Math.min(Math.max(0, at - nowMs), MAX_RETRY_AFTER_MS);
}

/** The server's message (`error.message` plus field errors), shortened; `undefined` if none. */
export function serverMessage(body: Uint8Array): string | undefined {
  const json = parseJson(body);
  if (!isObj(json)) return undefined;
  const e = obj(json, 'error');
  const parts: string[] = [];
  const message = str(e, 'message') ?? str(json, 'message');
  if (message !== undefined) parts.push(message);
  const detail = str(e, 'detail');
  if (detail !== undefined) parts.push(detail);
  const fields = obj(e, 'fields');
  if (fields !== undefined) {
    for (const [k, v] of Object.entries(fields)) {
      const text = Array.isArray(v) ? v.filter((x) => typeof x === 'string').join('; ') : '';
      if (text !== '') parts.push(`${k}: ${text}`);
    }
  }
  if (parts.length === 0) return undefined;
  const joined = parts.join(' ');
  return joined.length > MAX_MESSAGE ? `${joined.slice(0, MAX_MESSAGE)}...` : joined;
}

function rateLimited(res: HttpResponse, nowMs: number, what: string): AppError {
  const wait = retryAfterMs(res.headers, nowMs) ?? DEFAULT_RATE_LIMIT_MS;
  return AppError.create({
    code: 'Io',
    retryable: true,
    message: {
      key: 'hosting.bitbucketCloud.rateLimited',
      fallback: 'Bitbucket Cloud rate limit reached; retry in {seconds} s.',
      params: { seconds: Math.ceil(wait / 1000) },
    },
    details: { reason: 'rateLimited', retryAfterMs: wait, status: res.status, request: what },
  });
}

/** Whether the response is a rate-limit answer (429, or 403 carrying `Retry-After`). */
export function isRateLimited(res: HttpResponse): boolean {
  return res.status === 429 || (res.status === 403 && res.headers['retry-after'] !== undefined);
}

/** Maps a non-2xx response; `what` names the request for diagnostics (no query, no secrets). */
export function errorFromResponse(res: HttpResponse, nowMs: number, what: string): AppError {
  const text = serverMessage(res.body);
  const details = { status: res.status, request: what };
  const fallback = (base: string): string => (text === undefined ? base : `${base} ${text}`);
  if (isRateLimited(res)) return rateLimited(res, nowMs, what);
  switch (res.status) {
    case 401:
      return AppError.create({
        code: 'AuthFailed',
        message: {
          key: 'hosting.bitbucketCloud.authFailed',
          fallback: fallback('Bitbucket Cloud rejected the credentials.'),
        },
        details,
      });
    case 403:
      return AppError.create({
        code: 'AuthFailed',
        message: {
          key: 'hosting.bitbucketCloud.forbidden',
          fallback: fallback('Bitbucket Cloud refused access (missing permission or token scope).'),
        },
        details,
      });
    case 404:
      if (text !== undefined && /no issue tracker|issue tracker (is )?(not|disabled)/i.test(text)) {
        return AppError.create({
          code: 'Unsupported',
          message: {
            key: 'hosting.bitbucketCloud.noIssueTracker',
            fallback: 'The repository has no issue tracker enabled.',
          },
          details: { ...details, feature: 'issues' },
        });
      }
      return AppError.create({
        code: 'NotFound',
        message: { key: 'hosting.bitbucketCloud.notFound', fallback: fallback('Not found.') },
        details,
      });
    case 400:
      if (text !== undefined && /already|exists|in use|duplicate/i.test(text)) {
        return AppError.create({
          code: 'PreconditionFailed',
          message: { key: 'hosting.bitbucketCloud.exists', fallback: text },
          details: { ...details, reason: 'alreadyExists' },
        });
      }
      return AppError.create({
        code: 'InvalidArgument',
        message: { key: 'hosting.bitbucketCloud.badRequest', fallback: fallback('Bad request.') },
        details,
      });
    case 409:
      return AppError.create({
        code: 'PreconditionFailed',
        message: { key: 'hosting.bitbucketCloud.conflict', fallback: fallback('Conflict.') },
        details: { ...details, reason: 'conflict' },
      });
    case 422:
      return AppError.create({
        code: 'InvalidArgument',
        message: { key: 'hosting.bitbucketCloud.invalid', fallback: fallback('Invalid input.') },
        details,
      });
    default: {
      const retryable = res.status >= 500 || res.status === 408;
      return AppError.create({
        code: 'Io',
        retryable,
        message: {
          key: 'hosting.bitbucketCloud.http',
          fallback: fallback('Bitbucket Cloud answered HTTP {status}.'),
          params: { status: res.status },
        },
        details,
      });
    }
  }
}
