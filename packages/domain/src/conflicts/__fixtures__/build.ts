/** Builders of conflicted text for unit and property tests (test code only). */
import type { AppError, Result } from '@git-averse/kernel';

import type { ConflictFile } from '../types.js';

export interface RegionSpec {
  readonly ours: readonly string[];
  /** Base lines; omitted for a merge-style region. */
  readonly base?: readonly string[];
  readonly theirs: readonly string[];
  readonly oursLabel?: string;
  readonly baseLabel?: string;
  readonly theirsLabel?: string;
  /** Line ending of every line (default LF). */
  readonly eol?: string;
  /** Marker size (default 7). */
  readonly size?: number;
}

/** Lines joined with `eol` after each line. */
export const text = (ls: readonly string[], eol = '\n'): string => ls.map((l) => l + eol).join('');

/** One conflict region exactly as git writes it. */
export function region(r: RegionSpec): string {
  const eol = r.eol ?? '\n';
  const size = r.size ?? 7;
  const marker = (ch: string, label: string | undefined): string =>
    ch.repeat(size) + (label === undefined ? '' : ` ${label}`) + eol;
  return (
    marker('<', r.oursLabel ?? 'HEAD') +
    text(r.ours, eol) +
    (r.base === undefined ? '' : marker('|', r.baseLabel ?? 'base') + text(r.base, eol)) +
    marker('=', undefined) +
    text(r.theirs, eol) +
    marker('>', r.theirsLabel ?? 'feature')
  );
}

/** Unwraps an Ok result or fails the test with the error. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** Unwraps an Err result or fails the test. */
export function unwrapErr<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error('expected an error');
  return r.error;
}

/** Deep-freezes a parsed file so that any mutation by an operation throws. */
export function frozen(f: ConflictFile): ConflictFile {
  const freeze = (o: object): void => {
    Object.freeze(o);
    for (const v of Object.values(o)) if (typeof v === 'object' && v !== null) freeze(v as object);
  };
  freeze(f);
  return f;
}
