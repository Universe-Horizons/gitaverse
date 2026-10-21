/**
 * HTTP status to `AppError` mapping following the conventions of the hosting port: 401/403 are
 * `AuthFailed`, 404/410 `NotFound`, 422 `InvalidArgument`, rate limits and 5xx retryable `Io`.
 * Messages carry the server's own text (length-bounded); `AppError.create` redacts secrets.
 */
import { AppError } from '@git-averse/kernel';

/** The parts of a response the mapper needs. */
export interface FailedResponse {
  readonly status: number;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array;
}

/** What a Gitea error body says. */
export interface ApiMessage {
  readonly message: string;
  /** `errors[]` entries flattened to short strings. */
  readonly errors: readonly string[];
}

const decoder = new TextDecoder('utf-8');
const maxMessage = 300;
const defaultRateLimitWaitMs = 60_000;

function clip(text: string): string {
  return text.length <= maxMessage ? text : `${text.slice(0, maxMessage)}...`;
}

export function isRecord(x: unknown): x is Record<string, unknown> {
  return typeof x === 'object' && x !== null && !Array.isArray(x);
}

/** Decodes bytes as UTF-8 text (invalid sequences become U+FFFD). */
export function textOf(body: Uint8Array): string {
  return decoder.decode(body);
}

/** Extracts the message and error list of an error body; tolerates HTML and empty bodies. */
export function apiMessage(body: Uint8Array): ApiMessage {
  const text = textOf(body.length > 65_536 ? body.subarray(0, 65_536) : body);
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return {
      message: clip(
        text
          .replace(/<[^>]*>/g, ' ')
          .replace(/\s+/g, ' ')
          .trim(),
      ),
      errors: [],
    };
  }
  if (!isRecord(parsed)) return { message: '', errors: [] };
  const message = typeof parsed['message'] === 'string' ? clip(parsed['message']) : '';
  const raw = parsed['errors'];
  const errors: string[] = [];
  if (Array.isArray(raw)) {
    for (const e of raw.slice(0, 10)) {
      if (typeof e === 'string') errors.push(clip(e));
      else if (isRecord(e) && typeof e['message'] === 'string') errors.push(clip(e['message']));
    }
  }
  return { message, errors };
}

/** Whether a response signals a rate limit. */
export function isRateLimited(res: FailedResponse, msg: ApiMessage): boolean {
  if (res.status === 429) return true;
  if (res.status !== 403 && res.status !== 503) return false;
  if (res.headers['x-ratelimit-remaining'] === '0') return true;
  if (res.headers['retry-after'] !== undefined && res.status === 403) return true;
  return res.status === 403 && /rate limit|too many requests/i.test(msg.message);
}

/**
 * Milliseconds to wait before retrying a rate-limited request: `Retry-After` (seconds or an HTTP
 * date), else `X-RateLimit-Reset` (epoch seconds), else one minute. Never negative, capped at one
 * hour.
 */
export function retryAfterMs(headers: Readonly<Record<string, string>>, nowMs: number): number {
  const cap = 3_600_000;
  const ra = headers['retry-after'];
  if (ra !== undefined) {
    const secs = Number(ra);
    if (ra.trim() !== '' && Number.isFinite(secs)) return clamp(secs * 1000, cap);
    const at = Date.parse(ra);
    if (!Number.isNaN(at)) return clamp(at - nowMs, cap);
  }
  const reset = headers['x-ratelimit-reset'];
  if (reset !== undefined && /^\d+$/.test(reset)) return clamp(Number(reset) * 1000 - nowMs, cap);
  return defaultRateLimitWaitMs;
}

function clamp(ms: number, max: number): number {
  return Math.min(max, Math.max(0, Math.ceil(ms)));
}

/** Context of a failed call, used for messages. */
export interface FailureContext {
  readonly what: string;
  readonly nowMs: number;
}

/** The default mapping of a non-2xx response. */
export function mapFailure(res: FailedResponse, ctx: FailureContext): AppError {
  const msg = apiMessage(res.body);
  const text = msg.message === '' ? `HTTP ${res.status}` : msg.message;
  const base = { status: res.status, what: ctx.what };
  if (isRateLimited(res, msg)) {
    const wait = retryAfterMs(res.headers, ctx.nowMs);
    return AppError.create({
      code: 'Io',
      message: {
        key: 'gitea.rateLimited',
        fallback: 'The Gitea server rate limit was reached while {what}; retry in {seconds} s.',
        params: { what: ctx.what, seconds: Math.ceil(wait / 1000) },
      },
      retryable: true,
      details: { ...base, reason: 'rateLimited', retryAfterMs: wait },
    });
  }
  switch (res.status) {
    case 401:
      return AppError.create({
        code: 'AuthFailed',
        message: {
          key: 'gitea.authFailed',
          fallback: 'The Gitea server refused the credentials while {what}: {text}',
          params: { what: ctx.what, text },
        },
        details: base,
      });
    case 403:
      return AppError.create({
        code: 'AuthFailed',
        message: {
          key: 'gitea.forbidden',
          fallback: 'The Gitea server denied access while {what}: {text}',
          params: { what: ctx.what, text },
        },
        details: {
          ...base,
          ...(/scope/i.test(msg.message) ? { reason: 'missingScope' } : {}),
        },
      });
    case 404:
    case 410:
      return AppError.create({
        code: 'NotFound',
        message: {
          key: 'gitea.notFound',
          fallback: 'Not found on the Gitea server while {what}: {text}',
          params: { what: ctx.what, text },
        },
        details: base,
      });
    case 422:
      return AppError.create({
        code: 'InvalidArgument',
        message: {
          key: 'gitea.invalid',
          fallback: 'The Gitea server rejected the input while {what}: {text}',
          params: { what: ctx.what, text: [text, ...msg.errors].join('; ') },
        },
        details: { ...base, errors: msg.errors },
      });
    default:
      if (res.status >= 500)
        return AppError.create({
          code: 'Io',
          message: {
            key: 'gitea.serverError',
            fallback: 'The Gitea server answered {status} while {what}.',
            params: { status: res.status, what: ctx.what },
          },
          retryable: true,
          details: base,
        });
      return AppError.create({
        code: 'Io',
        message: {
          key: 'gitea.unexpectedStatus',
          fallback: 'The Gitea server answered {status} while {what}: {text}',
          params: { status: res.status, what: ctx.what, text },
        },
        retryable: false,
        details: base,
      });
  }
}

/** A `PreconditionFailed` error with a machine-readable `reason`. */
export function precondition(
  reason: string,
  what: string,
  msg: ApiMessage,
  status: number,
): AppError {
  return AppError.create({
    code: 'PreconditionFailed',
    message: {
      key: `gitea.precondition.${reason}`,
      fallback: 'The Gitea server refused the change while {what}: {text}',
      params: { what, text: msg.message === '' ? reason : msg.message },
    },
    details: { reason, status, what },
  });
}

/** A malformed or unexpected payload. */
export function badPayload(what: string, detail: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'gitea.badPayload',
      fallback: 'Unexpected Gitea response while {what}: {detail}',
      params: { what, detail },
    },
    details: { what },
  });
}
