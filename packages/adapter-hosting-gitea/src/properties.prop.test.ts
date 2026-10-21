import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { makeRig } from './__fixtures__/harness.js';
import { code, val } from './__fixtures__/helpers.js';
import { nextPageOf } from './client.js';
import { checkRef, clampPerPage, parseCursor, repoPath, resolveEndpoints } from './config.js';
import { apiMessage, mapFailure, retryAfterMs } from './errors.js';
import {
  addWip,
  aggregateReviews,
  hasWipPrefix,
  mapCiStatus,
  mapIssue,
  mapPull,
  mapRepo,
  mapReview,
  mapSshKey,
  mapUser,
  toSeconds,
} from './mappers.js';

const ctx = { host: 'h', web: 'https://h', what: 'prop' };
const runs = { numRuns: 300 };

describe('input validation properties', () => {
  it('repoPath yields two safe, round-trippable segments or an error', () => {
    fc.assert(
      fc.property(fc.string(), fc.string(), (owner, name) => {
        const r = repoPath({ host: 'h', owner, name });
        if (!r.ok) return code(r) === 'InvalidArgument';
        const parts = r.value.split('/');
        return (
          parts.length === 2 &&
          decodeURIComponent(parts[0] ?? '') === owner &&
          decodeURIComponent(parts[1] ?? '') === name &&
          !/^\.+$/.test(owner) &&
          !/^\.+$/.test(name) &&
          /^[A-Za-z0-9_.%-]+\/[A-Za-z0-9_.%-]+$/.test(r.value)
        );
      }),
      runs,
    );
  });

  it('repoPath accepts every well-formed name', () => {
    const seg = fc.stringMatching(/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,30}$/);
    fc.assert(
      fc.property(seg, seg, (owner, name) => repoPath({ host: 'h', owner, name }).ok),
      runs,
    );
  });

  it('checkRef never accepts whitespace, control characters or ..', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), (ref) => {
        const r = checkRef(ref);
        // eslint-disable-next-line no-control-regex -- control characters are exactly what is checked
        return !r.ok || (!/[\u0000-\u001f\u007f\s]/.test(ref) && !ref.includes('..'));
      }),
      runs,
    );
  });

  it('parseCursor round-trips page numbers and rejects everything else', () => {
    fc.assert(
      fc.property(fc.integer({ min: 1, max: 999_999 }), (n) => val(parseCursor(String(n))) === n),
      runs,
    );
    fc.assert(
      fc.property(fc.string(), (s) => {
        const r = parseCursor(s);
        return !r.ok || (/^[1-9]\d{0,5}$/.test(s) && String(r.value) === s);
      }),
      runs,
    );
  });

  it('clampPerPage is always an integer in 1..100', () => {
    fc.assert(
      fc.property(
        fc.oneof(fc.double({ noNaN: false }), fc.integer(), fc.constant(undefined)),
        (n) => {
          const v = clampPerPage(n);
          return Number.isInteger(v) && v >= 1 && v <= 100;
        },
      ),
      runs,
    );
  });

  it('resolveEndpoints never throws and keeps the API under the origin', () => {
    fc.assert(
      fc.property(fc.string(), fc.option(fc.webUrl(), { nil: undefined }), (host, base) => {
        const r = resolveEndpoints(host, base);
        return (
          !r.ok || (r.value.api.startsWith(`${r.value.origin}/`) && r.value.api.endsWith('/api/v1'))
        );
      }),
      runs,
    );
  });
});

describe('HTTP helper properties', () => {
  it('retryAfterMs is always within 0..1 hour', () => {
    fc.assert(
      fc.property(
        fc.string(),
        fc.string(),
        fc.integer({ min: 0, max: 2 ** 41 }),
        (ra, reset, now) => {
          const v = retryAfterMs({ 'retry-after': ra, 'x-ratelimit-reset': reset }, now);
          return Number.isFinite(v) && v >= 0 && v <= 3_600_000;
        },
      ),
      runs,
    );
  });

  it('nextPageOf never throws and returns a plausible page or null', () => {
    fc.assert(
      fc.property(fc.string(), (link) => {
        const p = nextPageOf(link);
        return p === null || (Number.isInteger(p) && p >= 1 && p <= 999_999);
      }),
      runs,
    );
  });

  it('nextPageOf finds the page in well-formed headers', () => {
    fc.assert(
      fc.property(
        fc.integer({ min: 1, max: 999_999 }),
        (n) => nextPageOf(`<https://h/a?page=${n}&limit=5>; rel="next"`) === n,
      ),
      runs,
    );
  });

  it('apiMessage and mapFailure are total over arbitrary bodies and statuses', () => {
    fc.assert(
      fc.property(
        fc.uint8Array({ maxLength: 2000 }),
        fc.integer({ min: 100, max: 599 }),
        (body, status) => {
          const m = apiMessage(body);
          const e = mapFailure({ status, headers: {}, body }, { what: 'x', nowMs: 0 });
          return m.message.length <= 303 && typeof e.code === 'string';
        },
      ),
      runs,
    );
  });
});

describe('mapper totality', () => {
  it('every mapper returns a Result for arbitrary JSON and never throws', () => {
    fc.assert(
      fc.property(fc.jsonValue(), (j) => {
        const results = [
          mapUser(j),
          mapRepo(j, ctx),
          mapPull(j, ctx),
          mapIssue(j, ctx),
          mapCiStatus(j, ctx, 'w'),
          mapReview(j, ctx, 'comment'),
          mapSshKey(j, ctx),
        ];
        return results.length === 7;
      }),
      { numRuns: 1000 },
    );
  });

  it('mapPull on structurally plausible junk keeps its invariants', () => {
    const user = fc.record({ login: fc.string({ minLength: 1 }) });
    const side = fc.record({
      ref: fc.string(),
      sha: fc.string(),
      repo: fc.option(fc.record({ name: fc.string(), owner: user }), { nil: null }),
    });
    fc.assert(
      fc.property(
        fc.record({
          number: fc.integer({ min: 1, max: 1_000_000 }),
          user,
          title: fc.string(),
          state: fc.constantFrom('open', 'closed', 'weird'),
          merged: fc.boolean(),
          draft: fc.boolean(),
          mergeable: fc.oneof(fc.boolean(), fc.constant(null)),
          created_at: fc.oneof(fc.string(), fc.constant(null)),
          head: side,
          base: side,
        }),
        (raw) => {
          const r = mapPull(raw, ctx);
          if (!r.ok) return false;
          const p = r.value;
          return (
            p.number === raw.number &&
            (p.state === 'open') === (raw.state === 'open') &&
            (p.state !== 'merged' || raw.merged) &&
            (p.mergeable === null || p.state === 'open') &&
            p.createdAt >= 0 &&
            p.checkoutRef === `refs/pull/${raw.number}/head`
          );
        },
      ),
      runs,
    );
  });

  it('toSeconds is never negative-NaN for arbitrary text', () => {
    fc.assert(
      fc.property(fc.string(), (s) => Number.isFinite(toSeconds(s))),
      runs,
    );
  });
});

describe('WIP and review properties', () => {
  it('addWip marks a title as WIP and is idempotent', () => {
    fc.assert(
      fc.property(fc.string(), (t) => hasWipPrefix(addWip(t)) && addWip(addWip(t)) === addWip(t)),
      runs,
    );
  });

  it('aggregateReviews does not depend on the order of the list', () => {
    const review = fc.record({
      state: fc.constantFrom('APPROVED', 'REQUEST_CHANGES', 'COMMENT', 'PENDING'),
      dismissed: fc.boolean(),
      user: fc.record({ login: fc.constantFrom('a', 'b', 'c', 'D') }),
    });
    fc.assert(
      fc.property(fc.array(review, { maxLength: 12 }), fc.nat(5), (list, reviewers) => {
        const withIds = list.map((r, i) => ({ ...r, id: i + 1 }));
        const shuffled = [...withIds].reverse();
        return aggregateReviews(withIds, reviewers) === aggregateReviews(shuffled, reviewers);
      }),
      runs,
    );
  });

  it('a request for changes by anyone beats approvals (latest decisive reviews)', () => {
    expect(
      aggregateReviews(
        [
          { id: 1, state: 'APPROVED', user: { login: 'a' } },
          { id: 2, state: 'REQUEST_CHANGES', user: { login: 'b' } },
        ],
        0,
      ),
    ).toBe('changesRequested');
  });
});

describe('pagination model', () => {
  it('walking the cursors returns every pull request exactly once for any page size', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.integer({ min: 0, max: 40 }),
        fc.integer({ min: 1, max: 60 }),
        async (count, perPage) => {
          const { provider, world } = makeRig();
          const repo = world.addRepo('acme', 'app');
          for (let i = 1; i <= count; i++) world.addPull(repo, { number: i });
          const id = { host: 'git.example.test', owner: 'acme', name: 'app' };
          const seen: number[] = [];
          let cursor: string | undefined;
          for (let guard = 0; guard < 100; guard++) {
            const page = val(
              await provider.pullRequests.list(id, {
                state: 'all',
                perPage,
                ...(cursor === undefined ? {} : { cursor }),
              }),
            );
            seen.push(...page.items.map((p) => p.number));
            if (page.nextCursor === null) break;
            cursor = page.nextCursor;
          }
          return seen.length === count && new Set(seen).size === count;
        },
      ),
      { numRuns: 60 },
    );
  });
});

describe('secret hygiene properties', () => {
  it('a token the server echoes never appears in the returned error', async () => {
    await fc.assert(
      fc.asyncProperty(fc.stringMatching(/^[A-Za-z0-9]{16,40}$/), async (token) => {
        const rig = makeRig({ token });
        rig.world.users.push({ login: 'z', token: 'other', id: 9 });
        rig.world.failPaths.push({ match: /./, status: 401, message: `bad ${token}`, times: 1 });
        const r = await rig.provider.currentUser();
        return (
          !r.ok &&
          !JSON.stringify(r.error).includes(token) &&
          !JSON.stringify(rig.logger.records).includes(token)
        );
      }),
      { numRuns: 50 },
    );
  });
});
