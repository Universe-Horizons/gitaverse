/**
 * Properties of the pure helpers: trailer rendering is idempotent and lists every co-author
 * once; ignore edits keep the file as a prefix and are idempotent; repository-relative paths
 * survive the native-path round trip; `yearOf` agrees with the calendar.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { parseTrailers, unsafeRepoPath } from '@git-averse/domain';

import { appendIgnoreLine } from './handlers/ignore.js';
import { yearOf } from './init-service.js';
import { toRepoRelative } from './internal/paths.js';
import { coAuthorToken, previewTrailers } from './trailers.js';

const word = fc.stringMatching(/^[A-Za-z][A-Za-z0-9 ._-]{0,12}$/);
const email = fc
  .tuple(fc.stringMatching(/^[a-z0-9]{1,8}$/), fc.constantFrom('example.com', 'Example.ORG'))
  .map(([u, d]) => `${u}@${d}`);
const identity = fc.record({ name: word, email });
const messageArb = fc
  .tuple(word, fc.option(fc.array(word, { maxLength: 3 }), { nil: undefined }))
  .map(([s, body]) => (body === undefined ? s : `${s}\n\n${body.join('\n')}`));

describe('previewTrailers properties', () => {
  it('is idempotent and lists each co-author e-mail exactly once', () => {
    fc.assert(
      fc.property(messageArb, fc.array(identity, { maxLength: 6 }), (msg, people) => {
        const once = previewTrailers(msg, people);
        expect(previewTrailers(once, people)).toBe(once);
        const nl = once.indexOf('\n');
        const trailers = nl < 0 ? [] : parseTrailers(once.slice(nl + 1)).trailers;
        const emails = trailers
          .filter((t) => t.token === coAuthorToken)
          .map((t) => /<(.*)>$/.exec(t.value)?.[1]?.toLowerCase());
        expect(new Set(emails).size).toBe(emails.length);
        expect(new Set(emails)).toEqual(new Set(people.map((p) => p.email.toLowerCase())));
        expect(once.startsWith(msg.trimEnd())).toBe(true);
      }),
    );
  });
});

describe('appendIgnoreLine properties', () => {
  const content = fc.option(
    fc.array(fc.stringMatching(/^[a-z*./!#]{0,8}$/), { maxLength: 6 }).map((ls) => ls.join('\n')),
    { nil: null },
  );
  const line = fc.stringMatching(/^[a-z*./][a-z*./]{0,7}$/);

  it('keeps the old content as a prefix, ends with the line, and is idempotent', () => {
    fc.assert(
      fc.property(content, line, (old, l) => {
        const next = appendIgnoreLine(old, l);
        if (next === null) {
          expect((old ?? '').split(/\r?\n/).map((x) => x.trimEnd())).toContain(l);
          return;
        }
        expect(next.startsWith(old ?? '')).toBe(true);
        expect(next.endsWith(`${l}\n`)).toBe(true);
        expect(appendIgnoreLine(next, l)).toBeNull();
      }),
    );
  });
});

describe('toRepoRelative properties', () => {
  const segment = fc
    .stringMatching(/^[A-Za-z0-9 _ü-][A-Za-z0-9 ._ü-]{0,8}$/)
    .filter((s) => s !== '.' && s !== '..' && s.trim() === s && s !== '');
  const rel = fc.array(segment, { minLength: 1, maxLength: 4 }).map((xs) => xs.join('/'));

  it('relative and absolute forms map to the same path (POSIX and Windows)', () => {
    fc.assert(
      fc.property(rel, (p) => {
        expect(toRepoRelative({ worktree: unsafeRepoPath('/r') }, p)).toEqual({
          ok: true,
          value: p,
        });
        expect(toRepoRelative({ worktree: unsafeRepoPath('/r') }, `/r/${p}`)).toEqual({
          ok: true,
          value: p,
        });
        const win = { worktree: unsafeRepoPath('C:\\R') };
        expect(toRepoRelative(win, `c:\\r\\${p.replace(/\//g, '\\')}`)).toEqual({
          ok: true,
          value: p,
        });
      }),
    );
  });
});

describe('yearOf', () => {
  it('agrees with the UTC calendar', () => {
    fc.assert(
      fc.property(fc.integer({ min: -62_135_596_800_000, max: 253_402_300_799_999 }), (ms) => {
        expect(yearOf(ms)).toBe(new Date(ms).getUTCFullYear());
      }),
    );
  });
});
