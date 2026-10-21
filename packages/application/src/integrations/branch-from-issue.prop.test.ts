import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { parseRefName } from '@git-averse/domain';

import { renderBranchName } from './branch-from-issue.js';

const tokens = [
  '{number}',
  '{key}',
  '{title}',
  '{type}',
  '{login}',
  '{owner}',
  '{repo}',
  '{provider}',
];

const template = fc
  .array(
    fc.oneof(
      fc.constantFrom(...tokens),
      fc.constantFrom('/', '-', '_', '.', '..', ' ', '@', '~', 'x', 'feat/', '.lock'),
    ),
    { minLength: 1, maxLength: 8 },
  )
  .map((parts) => parts.join(''));

describe('renderBranchName properties', () => {
  it('always yields a valid, bounded branch name for arbitrary titles, keys, logins and templates', () => {
    fc.assert(
      fc.property(
        template,
        fc.string({ unit: 'binary', maxLength: 120 }),
        fc.string({ maxLength: 20 }),
        fc.string({ unit: 'grapheme', maxLength: 15 }),
        fc.array(fc.string({ maxLength: 12 }), { maxLength: 3 }),
        fc.integer({ min: 1, max: 10_000_000 }),
        fc.integer({ min: 0, max: 200 }),
        fc.constantFrom('-', '_', '.'),
        fc.boolean(),
        (tpl, title, key, login, labels, number, maxLength, separator, lowercase) => {
          const r = renderBranchName(
            { number, key, title, labels },
            { login, repo: { host: 'h', owner: login, name: key }, providerId: 'fake' },
            { template: tpl, maxLength, separator, lowercase },
          );
          expect(r.ok).toBe(true);
          if (!r.ok) return;
          const name = r.value;
          expect(name.length).toBeGreaterThan(0);
          expect(name.length).toBeLessThanOrEqual(
            Math.max(8, maxLength, `issue-${String(number)}`.length),
          );
          expect(parseRefName(`refs/heads/${name}`).ok).toBe(true);
          expect(name.startsWith('-')).toBe(false);
          expect(name).not.toBe('HEAD');
        },
      ),
      { numRuns: 500 },
    );
  });

  it('is deterministic', () => {
    fc.assert(
      fc.property(template, fc.string({ maxLength: 60 }), (tpl, title) => {
        const a = renderBranchName(
          { number: 7, key: '#7', title, labels: [] },
          {},
          { template: tpl },
        );
        const b = renderBranchName(
          { number: 7, key: '#7', title, labels: [] },
          {},
          { template: tpl },
        );
        expect(a).toEqual(b);
      }),
    );
  });
});
