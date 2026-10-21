import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  combineCi,
  mapCiStatus,
  mapIssue,
  mapPullRequest,
  mapRepo,
  mapUser,
  reviewStateOf,
  stripUserInfo,
} from './mappers.js';
import type { HostedCiState } from './provider-types.js';

const json = fc.letrec((tie) => ({
  value: fc.oneof(
    { depthSize: 'small' },
    fc.constant(null),
    fc.boolean(),
    fc.double({ noNaN: true }),
    fc.string(),
    fc.array(tie('value'), { maxLength: 4 }),
    fc.dictionary(
      fc.oneof(
        fc.constantFrom(
          'id',
          'title',
          'state',
          'source',
          'destination',
          'links',
          'user',
          'nickname',
          'participants',
          'reviewers',
          'full_name',
          'hash',
          'branch',
          'commit',
          'repository',
          'role',
          'approved',
          'clone',
          'href',
          'name',
          'key',
          'draft',
          'author',
          'created_on',
          'updated_on',
        ),
        fc.string({ maxLength: 4 }),
      ),
      tie('value'),
      { maxKeys: 6 },
    ),
  ),
})).value;

const asObj = json.filter(
  (v): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v),
);

describe('mappers never throw on hostile JSON', () => {
  it('every mapper returns a record or undefined', () => {
    fc.assert(
      fc.property(asObj, (o) => {
        mapUser(o);
        mapRepo('h', o);
        mapPullRequest('h', o);
        mapIssue('h', { host: 'h', owner: 'o', name: 'n' }, o);
        mapCiStatus('s', [o, o], 'u');
        reviewStateOf([o]);
        return true;
      }),
      { numRuns: 500 },
    );
  });

  it('maps pull requests with a positive id to a complete record', () => {
    fc.assert(
      fc.property(fc.integer({ min: 1, max: 1e9 }), asObj, (id, rest) => {
        const pr = mapPullRequest('h', { ...rest, id });
        expect(pr?.number).toBe(id);
        expect(['open', 'closed', 'merged']).toContain(pr?.state);
        expect(pr?.createdAt).toBeGreaterThanOrEqual(-8.64e12);
      }),
      { numRuns: 300 },
    );
  });
});

describe('properties', () => {
  const states = fc.constantFrom<HostedCiState>('success', 'failure', 'pending', 'error');

  it('combineCi follows the precedence and ignores order', () => {
    fc.assert(
      fc.property(fc.array(states, { minLength: 1, maxLength: 8 }), (list) => {
        const checks = list.map((state, i) => ({ name: `c${i}`, state, url: null }));
        const expected =
          (['failure', 'error', 'pending'] as const).find((s) => list.includes(s)) ?? 'success';
        expect(combineCi(checks)).toBe(expected);
        expect(combineCi([...checks].reverse())).toBe(expected);
      }),
    );
  });

  it('stripUserInfo output never has credentials and is idempotent', () => {
    fc.assert(
      fc.property(
        fc.stringMatching(/^[a-z]{1,8}$/),
        fc.stringMatching(/^[A-Za-z0-9]{1,8}$/),
        fc.stringMatching(/^[a-z]{1,8}$/),
        (u, p, path) => {
          const out = stripUserInfo(`https://${u}:${p}@bitbucket.org/${path}.git`);
          expect(out).toBe(`https://bitbucket.org/${path}.git`);
          expect(stripUserInfo(out)).toBe(out);
        },
      ),
    );
  });

  it('reviewStateOf is changesRequested whenever any participant requested changes', () => {
    fc.assert(
      fc.property(
        fc.array(
          fc.record({
            role: fc.constantFrom('REVIEWER', 'PARTICIPANT'),
            approved: fc.boolean(),
            state: fc.constantFrom('approved', 'changes_requested', null),
          }),
        ),
        (ps) => {
          const r = reviewStateOf(ps);
          expect(r === 'changesRequested').toBe(ps.some((p) => p.state === 'changes_requested'));
        },
      ),
    );
  });
});
