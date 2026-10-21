/**
 * Small helpers shared by the command pipeline: error construction, a stable string hash, the
 * engine completion and defect conversion.
 */
import {
  AppError,
  err,
  type AsyncResult,
  type ErrorCode,
  type ErrorDetails,
  type Result,
} from '@git-averse/kernel';
import type { GitEngine, ReadEngine, WriteEngine } from '@git-averse/ports';

/** Builds an `AppError` with a `commands.*` message key. */
export function commandError(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
  cause?: unknown,
): AppError {
  return AppError.create({
    code,
    message: { key: `commands.${key}`, fallback },
    ...(details === undefined ? {} : { details }),
    ...(cause === undefined ? {} : { cause }),
  });
}

/** `Err(code)` shorthand. */
export function fail<T = never>(
  code: ErrorCode,
  key: string,
  fallback: string,
  details?: ErrorDetails,
): Result<T> {
  return err(commandError(code, key, fallback, details));
}

/** Prefix of the refs this application owns (`RefsPort` never lists them). */
export const internalRefPrefix = 'refs/git-averse/';

/** `Cancelled`/`Timeout` errors stop a pipeline even where other failures are tolerated. */
export function isAbort(e: AppError): boolean {
  return e.code === 'Cancelled' || e.code === 'Timeout';
}

/** Converts a defect (thrown value) into `Internal` without leaking its text beyond `cause`. */
export function internalError(cause: unknown): AppError {
  return commandError(
    'Internal',
    'internal',
    'An unexpected error occurred while running the command.',
    undefined,
    cause,
  );
}

/**
 * A 64-bit non-cryptographic hash (two 32-bit FNV-1a lanes over UTF-16 code units), as 16
 * lowercase hex digits. Used for document names derived from paths; collisions only merge two
 * journals, and the inputs are local paths, not adversarial.
 */
export function stableHash(text: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193 ^ 0x9e3779b9;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 0x01000193);
    h2 = Math.imul(h2 ^ c, 0x01000193 ^ 0x5bd1e995);
    h2 ^= h2 >>> 15;
  }
  const hex = (n: number): string => (n >>> 0).toString(16).padStart(8, '0');
  return `${hex(h1)}${hex(h2)}`;
}

const writeKeys = [
  'workingTree',
  'commit',
  'branch',
  'tag',
  'stash',
  'reset',
  'revert',
  'refUpdate',
  'worktree',
  'submodule',
  'hooks',
  'maintenance',
] as const satisfies readonly (keyof WriteEngine)[];

/** A port whose every method answers `Err(Unsupported)` (Null object). */
function unsupportedPort(name: string): object {
  const handler: ProxyHandler<object> = {
    get: (_target, prop) => {
      if (typeof prop !== 'string' || prop === 'then') return undefined;
      return (): AsyncResult<never> =>
        Promise.resolve(
          fail('Unsupported', 'portUnsupported', 'The repository engine cannot do this.', {
            port: name,
            method: prop,
          }),
        );
    },
  };
  // Every property read yields a function returning `Err(Unsupported)`, which satisfies any
  // port interface whose methods all return `AsyncResult` (every write port does).
  return new Proxy({}, handler);
}

/**
 * The session engine as `WriteEngine & ReadEngine`: write ports the engine lacks (a read-only
 * or partial engine) are replaced by ports answering `Err(Unsupported)`.
 */
export function commandEngine(engine: GitEngine): WriteEngine & ReadEngine {
  const out: Record<string, unknown> = {
    capabilities: engine.capabilities,
    discovery: engine.discovery,
    graph: engine.graph,
    log: engine.log,
    refs: engine.refs,
    status: engine.status,
    diff: engine.diff,
    blob: engine.blob,
    history: engine.history,
    config: engine.config,
  };
  for (const key of writeKeys) out[key] = engine[key] ?? unsupportedPort(key);
  // Every read port is copied and every write port is present (real or a Null object whose
  // methods all return `Err(Unsupported)`, matching every write port method's signature).
  return out as unknown as WriteEngine & ReadEngine;
}
