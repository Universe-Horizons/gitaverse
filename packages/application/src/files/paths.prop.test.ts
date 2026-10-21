/** Whatever the input, a resolved path stays inside the worktree and avoids `.git`. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { unsafeRepoPath } from '@git-averse/domain';

import { resolveWorktreePath } from './paths.js';

const root = unsafeRepoPath('/work/repo');

const segment = fc.oneof(
  fc.constantFrom('a', 'b', '..', '.', '', '.git', '.GIT', 'git~1', 'ü', 'x y', '...'),
  fc.string({ maxLength: 6 }),
);

describe('resolveWorktreePath properties', () => {
  it('never yields a path with dot-dot segments, a .git segment or a leading slash', () => {
    fc.assert(
      fc.property(fc.array(segment, { maxLength: 6 }), fc.boolean(), (parts, absolute) => {
        const input = (absolute ? '/work/repo/' : '') + parts.join('/');
        const r = resolveWorktreePath(root, input);
        if (!r.ok) return true;
        const segs = r.value.rel.split('/');
        return (
          !r.value.rel.startsWith('/') &&
          segs.every((s) => s !== '..' && s !== '' && s.toLowerCase() !== '.git') &&
          r.value.abs.startsWith('/work/repo/')
        );
      }),
      { numRuns: 1000 },
    );
  });

  it('is idempotent on its own output', () => {
    fc.assert(
      fc.property(fc.array(segment, { minLength: 1, maxLength: 5 }), (parts) => {
        const first = resolveWorktreePath(root, parts.join('/'));
        if (!first.ok) return true;
        const second = resolveWorktreePath(root, first.value.rel);
        return second.ok && second.value.rel === first.value.rel;
      }),
    );
  });

  it('rejects every input containing a literal dot-dot segment', () => {
    fc.assert(
      fc.property(
        fc.array(segment, { maxLength: 4 }),
        fc.array(segment, { maxLength: 4 }),
        (a, b) => {
          const r = resolveWorktreePath(root, [...a, '..', ...b].join('/'));
          expect(r.ok).toBe(false);
        },
      ),
    );
  });
});
