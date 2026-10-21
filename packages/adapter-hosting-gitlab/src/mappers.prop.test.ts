import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  combineCi,
  mapCiStatus,
  mapIssue,
  mapMergeRequest,
  mapRepo,
  mapped,
  seconds,
} from './mappers.js';

const base = { host: 'h', owner: 'o/g', name: 'r' };
const ctx = { base, baseCloneUrl: 'https://h/o/g/r.git' };

const anyJson = fc.jsonValue({ maxDepth: 4 });

const states = ['success', 'failure', 'pending', 'error', 'none'] as const;

describe('mappers (property)', () => {
  it('arbitrary JSON never makes a mapper throw: Ok or ParseError', () => {
    fc.assert(
      fc.property(anyJson, (x) => {
        for (const r of [
          mapped('mr', () => mapMergeRequest(x, ctx)),
          mapped('issue', () => mapIssue(x)),
          mapped('repo', () => mapRepo(x, 'h')),
          mapped('ci', () => mapCiStatus('s', Array.isArray(x) ? x : [x], undefined)),
        ]) {
          expect(r.ok || r.error.code === 'ParseError').toBe(true);
        }
      }),
      { numRuns: 300 },
    );
  });

  it('structurally valid merge requests always map, whatever the optional fields hold', () => {
    const optional = fc.oneof(
      fc.constant(undefined),
      fc.constant(null),
      fc.string(),
      fc.integer(),
      fc.array(fc.string()),
    );
    fc.assert(
      fc.property(
        fc.record({
          iid: fc.integer({ min: 1, max: 1e9 }),
          title: fc.string(),
          state: fc.oneof(fc.constantFrom('opened', 'closed', 'merged', 'locked'), fc.string()),
          source_branch: fc.string({ minLength: 1 }),
          target_branch: fc.string({ minLength: 1 }),
          web_url: fc.webUrl(),
          description: optional,
          labels: optional,
          author: optional,
          assignees: optional,
          reviewers: optional,
          created_at: optional,
          merged_at: optional,
          sha: optional,
          diff_refs: optional,
          draft: optional,
        }),
        (o) => {
          const pr = mapMergeRequest(o, ctx);
          expect(pr.number).toBe(o.iid);
          expect(['open', 'closed', 'merged']).toContain(pr.state);
          expect(pr.createdAt).toBeGreaterThanOrEqual(0);
          expect(typeof pr.head.sha).toBe('string');
          expect(pr.labels.every((l) => typeof l === 'string')).toBe(true);
        },
      ),
    );
  });

  it('combineCi picks the worst state and ignores order', () => {
    fc.assert(
      fc.property(fc.array(fc.constantFrom(...states), { maxLength: 12 }), (list) => {
        const out = combineCi(list);
        const shuffled = [...list].reverse();
        expect(combineCi(shuffled)).toBe(out);
        if (list.includes('failure')) expect(out).toBe('failure');
        else if (list.includes('error')) expect(out).toBe('error');
        else if (list.includes('pending')) expect(out).toBe('pending');
        else if (list.includes('success')) expect(out).toBe('success');
        else expect(out).toBe('none');
      }),
    );
  });

  it('seconds is the floor of epoch milliseconds / 1000 for valid dates', () => {
    fc.assert(
      fc.property(
        fc.date({ min: new Date(0), max: new Date('2200-01-01'), noInvalidDate: true }),
        (d) => {
          expect(seconds(d.toISOString(), null)).toBe(Math.floor(d.getTime() / 1000));
        },
      ),
    );
  });
});
