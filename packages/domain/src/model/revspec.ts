import { invariant, ok, type Brand, type Result } from '@git-averse/kernel';

import { hasControlChar, invalidArgument } from './errors.js';

/** A revision expression (`HEAD~3`, `main..topic`, `v1.0^{commit}`) that is safe to pass as argv. */
export type Revspec = Brand<string, 'Revspec'>;

/**
 * Validates a revision expression. Semantics are left to git; this only rejects what could
 * never be a revision or could be misread as an option: empty, leading `-`, NUL and other
 * control characters (newlines included). Spaces are legal (`HEAD@{2 days ago}`).
 *
 * @returns Err with InvalidArgument when rejected.
 */
export function parseRevspec(s: string): Result<Revspec> {
  if (s.length === 0) return invalidArgument('error.revspec.empty', 'A revision is empty.', s);
  if (s.startsWith('-')) {
    return invalidArgument('error.revspec.dash', 'A revision must not start with "-".', s);
  }
  if (hasControlChar(s)) {
    return invalidArgument(
      'error.revspec.control',
      'A revision must not contain control characters.',
      s,
    );
  }
  // Non-empty, no leading '-', no control chars: the Revspec invariant.
  return ok(s as Revspec);
}

/** Test-only counterpart of {@link parseRevspec}; throws on invalid input. */
export function unsafeRevspec(s: string): Revspec {
  const r = parseRevspec(s);
  invariant(r.ok, `unsafeRevspec: invalid revspec ${JSON.stringify(s)}`);
  return r.value;
}
