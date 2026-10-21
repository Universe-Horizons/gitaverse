/**
 * Opaque paging cursors: `<tag>.<part>.<part>...`, every part `[A-Za-z0-9_-]` (object ids, hex
 * generation keys and decimal offsets). Cursors are produced and consumed only by the service
 * that issued them; anything malformed is `InvalidArgument`.
 */
import { ok, type Result } from '@git-averse/kernel';

import { invalidArgument } from './call.js';

const partPattern = /^[A-Za-z0-9_-]+$/;

/** Joins `parts` under `tag`. Every part must match `[A-Za-z0-9_-]+` (a defect otherwise). */
export function encodeCursor(tag: string, parts: readonly (string | number)[]): string {
  return [tag, ...parts.map(String)].join('.');
}

/**
 * Splits a cursor issued by {@link encodeCursor} with the same `tag` and `arity` parts.
 *
 * @returns Err with `InvalidArgument` for a foreign, truncated or malformed cursor.
 */
export function decodeCursor(cursor: string, tag: string, arity: number): Result<string[]> {
  const parts = cursor.split('.');
  if (
    parts.length !== arity + 1 ||
    parts[0] !== tag ||
    !parts.every((p) => partPattern.test(p)) ||
    cursor.length > 4096
  ) {
    return invalidCursor();
  }
  return ok(parts.slice(1));
}

/** The `InvalidArgument` failure of a malformed cursor. */
export function invalidCursor(): Result<never> {
  return invalidArgument('error.query.cursor', 'The page cursor is not valid.');
}

/** A non-negative safe integer written in decimal, or `undefined`. */
export function parseCount(text: string): number | undefined {
  if (!/^(0|[1-9][0-9]{0,14})$/.test(text)) return undefined;
  const n = Number(text);
  return Number.isSafeInteger(n) ? n : undefined;
}

/** Validates a page size: an integer in `1..max`, `fallback` when absent. */
export function pageSize(limit: number | undefined, fallback: number, max: number): Result<number> {
  if (limit === undefined) return ok(fallback);
  if (!Number.isInteger(limit) || limit < 1 || limit > max) {
    return invalidArgument('error.query.pageSize', 'The page size must be between 1 and {max}.', {
      max,
    });
  }
  return ok(limit);
}
