/**
 * The single error shape (`AppError`), its codes and the user-facing `Message`
 * (architecture.md §10).
 */
import { redact, redactText } from './secret.js';

/**
 * Every error code, as a runtime list (for schemas and exhaustiveness checks). Extended per
 * wave; adding a code is a public API change.
 */
export const errorCodes = [
  'NotARepository',
  'GitNotFound',
  'GitVersionUnsupported',
  'IndexLocked',
  'OperationInProgress',
  'Conflict',
  'NonFastForward',
  'AuthFailed',
  'HookRejected',
  'NothingToCommit',
  'WouldOverwrite',
  'UnrelatedHistories',
  'UnstagedChanges',
  'StaleInfo',
  'DetachedHead',
  'UnknownRevision',
  'InvalidArgument',
  'PreconditionFailed',
  'UndoConflict',
  'Stale',
  'NotFound',
  'Unsupported',
  'Cancelled',
  'Timeout',
  'ParseError',
  'Io',
  'GitFailed',
  'Internal',
] as const;

/** Machine-readable failure category. */
export type ErrorCode = (typeof errorCodes)[number];

const errorCodeSet: ReadonlySet<string> = new Set(errorCodes);

/**
 * A translatable, user-facing text: hosts translate `key`; `fallback` is English and may contain
 * `{name}` placeholders filled from `params`.
 */
export interface Message {
  readonly key: string;
  readonly fallback: string;
  readonly params?: Readonly<Record<string, string | number>>;
}

/** Structured diagnostics. Every field is redacted by `AppError.create`. */
export interface ErrorDetails {
  readonly exitCode?: number;
  /** Redacted stderr tail, at most {@link STDERR_TAIL_MAX} UTF-16 code units. */
  readonly stderrTail?: string;
  readonly gitVersion?: string;
  /** Redacted argv. */
  readonly command?: readonly string[];
  readonly path?: string;
  readonly [k: string]: unknown;
}

/** Input of `AppError.create`. */
export interface AppErrorInit {
  readonly code: ErrorCode;
  readonly message: Message;
  /** Defaults to `true` for `IndexLocked`, `Timeout` and `Stale`, `false` otherwise. */
  readonly retryable?: boolean;
  readonly details?: ErrorDetails;
  readonly cause?: unknown;
}

/** The one error shape used by every port, service and DTO. Immutable. */
export interface AppError {
  readonly code: ErrorCode;
  readonly message: Message;
  readonly retryable: boolean;
  readonly details: ErrorDetails;
  readonly cause?: unknown;
}

/** Maximum length kept of `details.stderrTail` (≈ 4 KB). */
export const STDERR_TAIL_MAX = 4096;

const retryableByDefault: ReadonlySet<ErrorCode> = new Set<ErrorCode>([
  'IndexLocked',
  'Timeout',
  'Stale',
]);

function tail(text: string, max: number): string {
  if (text.length <= max) return text;
  let start = text.length - max;
  // Do not start on the low half of a surrogate pair.
  const code = text.charCodeAt(start);
  if (code >= 0xdc00 && code <= 0xdfff) start++;
  return text.slice(start);
}

function redactMessage(message: Message): Message {
  const fallback = redactText(message.fallback);
  if (message.params === undefined) return Object.freeze({ key: message.key, fallback });
  const params: Record<string, string | number> = {};
  for (const [k, v] of Object.entries(message.params)) {
    params[k] = typeof v === 'string' ? redactText(v) : v;
  }
  return Object.freeze({ key: message.key, fallback, params: Object.freeze(params) });
}

function redactDetails(details: ErrorDetails | undefined): ErrorDetails {
  if (details === undefined) return Object.freeze({});
  // The spread makes a plain copy first, so a class instance passed as details is still redacted
  // field by field and the caller's object is never mutated or frozen; redact() of a plain object
  // returns a plain object with the same keys.
  const copy = redact({ ...details }) as Record<string, unknown>;
  const stderrTail = copy['stderrTail'];
  if (typeof stderrTail === 'string') copy['stderrTail'] = tail(stderrTail, STDERR_TAIL_MAX);
  return Object.freeze(copy);
}

function isRecord(x: unknown): x is Record<string, unknown> {
  return typeof x === 'object' && x !== null;
}

function isMessage(x: unknown): x is Message {
  return isRecord(x) && typeof x['key'] === 'string' && typeof x['fallback'] === 'string';
}

/** Constructors and guards for {@link AppError}. `create` is the only way to build one. */
export const AppError = {
  /**
   * Builds a frozen `AppError`, redacting the message fallback and string params, every field
   * of `details` (deeply) and `cause`, and trimming `details.stderrTail` to its last 4 KB.
   */
  create(init: AppErrorInit): AppError {
    const base = {
      code: init.code,
      message: redactMessage(init.message),
      retryable: init.retryable ?? retryableByDefault.has(init.code),
      details: redactDetails(init.details),
    };
    return Object.freeze(init.cause === undefined ? base : { ...base, cause: redact(init.cause) });
  },

  /** Structural guard: true for anything shaped like an `AppError` (also after a wire round-trip). */
  is(x: unknown): x is AppError {
    return (
      isRecord(x) &&
      typeof x['code'] === 'string' &&
      errorCodeSet.has(x['code']) &&
      isMessage(x['message']) &&
      typeof x['retryable'] === 'boolean' &&
      isRecord(x['details'])
    );
  },

  /** The canonical `Cancelled` error (the caller aborted). */
  cancelled(): AppError {
    return AppError.create({
      code: 'Cancelled',
      message: { key: 'error.cancelled', fallback: 'The operation was cancelled.' },
    });
  },

  /** The canonical `Timeout` error for a deadline of `ms` milliseconds. */
  timeout(ms: number): AppError {
    return AppError.create({
      code: 'Timeout',
      message: {
        key: 'error.timeout',
        fallback: 'The operation timed out after {ms} ms.',
        params: { ms },
      },
      details: { timeoutMs: ms },
    });
  },
} as const;

/**
 * Thrown by `throwIfAborted` inside loops; carries the `Cancelled` or `Timeout` error.
 *
 * It never crosses a public surface: `createResultStream`, `Result.fromThrowable` and
 * `Result.fromPromise` turn it back into its `error`.
 */
export class AbortedError extends Error {
  readonly error: AppError;

  constructor(error: AppError) {
    super(error.message.fallback);
    this.name = 'AbortedError';
    this.error = error;
  }
}
