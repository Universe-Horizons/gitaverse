/** Arbitraries for ids, ref names and generation vectors. */
import * as fc from 'fast-check';

import {
  changeAreas,
  type Generations,
  type ObjectFormat,
  type Oid,
  type RefName,
} from '@git-averse/domain';

import { toHex } from '../internal/bytes.js';

/** Object ids of `format` (`'any'`: both formats); lower-case hex. */
export function arbOid(format: ObjectFormat | 'any' = 'sha1'): fc.Arbitrary<Oid> {
  const of = (len: number): fc.Arbitrary<Oid> =>
    fc
      .uint8Array({ minLength: len, maxLength: len })
      // Lower-case hex of 20 or 32 bytes is the Oid invariant.
      .map((b) => toHex(b) as Oid);
  if (format === 'any') return fc.oneof(of(20), of(32));
  return of(format === 'sha1' ? 20 : 32);
}

/**
 * Characters a ref component may contain, plus `.`, `@`, `{`, `}` whose placement rules the
 * filter enforces (git-check-ref-format(1)).
 */
const refChars = [
  ...Array.from('abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'),
  ...Array.from('-_+=,!#%&\'"$;<>|`.@{}'),
  'é',
  'ü',
  'ß',
  '日',
  '本',
  '😀',
];

function validComponent(c: string): boolean {
  return (
    c.length > 0 &&
    c !== '@' &&
    !c.startsWith('.') &&
    !c.endsWith('.') &&
    !c.endsWith('.lock') &&
    !c.includes('..') &&
    !c.includes('@{')
  );
}

/** One valid ref path component (no `/`); never starts with `-` (argv safety). */
export const arbRefFragment: fc.Arbitrary<string> = fc
  .array(fc.constantFrom(...refChars), { minLength: 1, maxLength: 12 })
  .map((cs) => cs.join(''))
  .filter((c) => validComponent(c) && !c.startsWith('-'));

const namespaces: readonly (readonly string[])[] = [
  ['refs', 'heads'],
  ['refs', 'tags'],
  ['refs', 'remotes', 'origin'],
  ['refs', 'remotes', 'upstream'],
  ['refs', 'notes'],
  ['refs', 'custom'],
];

/** Fully qualified, valid ref names (`refs/heads/...`, `refs/tags/...`, remotes, notes, other). */
export const arbRefName: fc.Arbitrary<RefName> = fc
  .tuple(fc.constantFrom(...namespaces), fc.array(arbRefFragment, { minLength: 1, maxLength: 3 }))
  // Every component satisfies check-ref-format and there are at least two: the RefName invariant.
  .map(([ns, rest]) => [...ns, ...rest].join('/') as RefName);

/** Branch names (`refs/heads/<x>`). */
export const arbBranchName: fc.Arbitrary<RefName> = fc
  .array(arbRefFragment, { minLength: 1, maxLength: 2 })
  // `refs/heads/` plus valid components is a valid ref name.
  .map((rest) => `refs/heads/${rest.join('/')}` as RefName);

/** Generation vectors with counters up to `max` (default 1000). */
export function arbGenerations(max = 1000): fc.Arbitrary<Generations> {
  const shape: Record<string, fc.Arbitrary<number>> = {};
  for (const area of changeAreas) shape[area] = fc.nat({ max });
  // The record has exactly one natural number per ChangeArea.
  return fc.record(shape) as unknown as fc.Arbitrary<Generations>;
}
