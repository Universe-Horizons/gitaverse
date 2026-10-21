/** Maps Azure DevOps HTTP failures onto the shared `AppError` conventions of hosting providers. */
import { AppError, type ErrorCode } from '@git-averse/kernel';

import { asObject, parseJson, str } from './json.js';

/** What an Azure error body says (all optional; the service is inconsistent across endpoints). */
export interface AzureFailure {
  readonly status: number;
  readonly message: string;
  /** `typeKey` of the service exception (`GitPullRequestExistsException`), if any. */
  readonly typeKey: string | undefined;
  /** Seconds from `Retry-After` (or `X-RateLimit-Delay`), if present. */
  readonly retryAfterSeconds: number | undefined;
}

const maxMessage = 400;

function clip(text: string): string {
  const oneLine = text.replace(/\s+/g, ' ').trim();
  return oneLine.length <= maxMessage ? oneLine : `${oneLine.slice(0, maxMessage - 1)}…`;
}

function headerSeconds(headers: Readonly<Record<string, string>>): number | undefined {
  for (const name of ['retry-after', 'x-ratelimit-delay']) {
    const raw = headers[name];
    if (raw === undefined) continue;
    const n = Number(raw.trim());
    if (Number.isFinite(n) && n >= 0) return n;
  }
  return undefined;
}

function decodeHeader(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch (e: unknown) {
    if (e instanceof URIError) return value;
    throw e;
  }
}

/** Reads the failure description of a non-success response. */
export function readFailure(
  status: number,
  headers: Readonly<Record<string, string>>,
  bodyText: string,
): AzureFailure {
  const json = asObject(parseJson(bodyText));
  const serviceError = headers['x-tfs-serviceerror'];
  const looksHtml = /^\s*<(!doctype|html)/i.test(bodyText);
  const message =
    str(json, 'message') ??
    (serviceError === undefined ? undefined : decodeHeader(serviceError)) ??
    (bodyText.trim() !== '' && !looksHtml && json === undefined ? bodyText : undefined) ??
    `HTTP ${status}`;
  return {
    status,
    message: clip(message),
    typeKey: str(json, 'typeKey'),
    retryAfterSeconds: headerSeconds(headers),
  };
}

/** The `Io` error of a rate-limited call. */
export function rateLimitedError(retryAfterMs: number, f?: AzureFailure): AppError {
  return AppError.create({
    code: 'Io',
    retryable: true,
    message: {
      key: 'hosting.azure.rateLimited',
      fallback: 'Azure DevOps is rate limiting requests; retry in {seconds} s.',
      params: { seconds: Math.ceil(retryAfterMs / 1000) },
    },
    details: {
      reason: 'rateLimited',
      retryAfterMs,
      ...(f === undefined ? {} : { status: f.status }),
    },
  });
}

/** Whether a failure is the sign-in page Azure serves for a bad PAT instead of a 401. */
export function isSignInResponse(
  status: number,
  headers: Readonly<Record<string, string>>,
): boolean {
  if (status === 203) return true;
  if (status >= 300 && status < 400)
    return /_signin|\/_login|login\.microsoftonline/i.test(headers['location'] ?? '');
  return false;
}

/** The generic mapping; operations refine it through `onError` before this runs. */
export function errorFromFailure(f: AzureFailure, fallbackRetryMs: number): AppError {
  const base = { status: f.status, ...(f.typeKey === undefined ? {} : { typeKey: f.typeKey }) };
  const make = (
    code: ErrorCode,
    extra: Record<string, unknown> = {},
    retryable?: boolean,
  ): AppError =>
    AppError.create({
      code,
      ...(retryable === undefined ? {} : { retryable }),
      message: {
        key: `hosting.azure.${code}`,
        fallback: 'Azure DevOps: {message}',
        params: { message: f.message },
      },
      details: { ...base, ...extra },
    });

  if (f.status === 429 || (f.status === 403 && f.retryAfterSeconds !== undefined)) {
    return rateLimitedError(
      f.retryAfterSeconds === undefined ? fallbackRetryMs : Math.round(f.retryAfterSeconds * 1000),
      f,
    );
  }
  if (f.typeKey !== undefined && /NotFoundException$|DoesNotExist/i.test(f.typeKey)) {
    return make('NotFound');
  }
  switch (f.status) {
    case 401:
    case 403:
    case 203:
      return make('AuthFailed');
    case 404:
    case 410:
      return make('NotFound');
    case 400:
    case 422:
      return make('InvalidArgument');
    case 409:
      return make('PreconditionFailed', {
        reason:
          (f.typeKey !== undefined && /Exists/i.test(f.typeKey)) ||
          /already exists|TF401179/i.test(f.message)
            ? 'alreadyExists'
            : 'conflict',
      });
    case 412:
      return make('PreconditionFailed', { reason: 'stale' });
    default:
      if (f.status >= 500) return make('Io', {}, true);
      return make('Io', {}, false);
  }
}
