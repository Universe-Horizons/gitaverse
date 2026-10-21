/**
 * Property tests (ADR-0003 layer P): chunk invariance and render/parse round trips of the
 * progress, push-porcelain, ls-remote and ref-snapshot parsers; validation never lets an
 * option-looking or control-character value through; snapshot diffs replay exactly.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { Oid } from '@git-averse/domain';
import { redact } from '@git-averse/kernel';
import { arb } from '@git-averse/testing';

import { diffSnapshots, parseRefSnapshot } from './fetch.js';
import { checkRefspec, checkRemoteName, checkUrl } from './internal/validate.js';
import { parseLsRemote } from './ls-remote.js';
import { ProgressParser, parseProgressLine } from './progress-parser.js';
import { parsePushPorcelain } from './push.js';
import type { ProgressEvent, ProgressUpdate } from './types.js';

const enc = new TextEncoder();

const titles = [
  ['Enumerating objects', 'enumerating'],
  ['Counting objects', 'counting'],
  ['Compressing objects', 'compressing'],
  ['Receiving objects', 'receiving'],
  ['Resolving deltas', 'resolving'],
  ['Unpacking objects', 'unpacking'],
  ['Writing objects', 'writing'],
  ['Updating files', 'checkingOut'],
  ['Filtering content', 'filtering'],
] as const;

const arbMeter: fc.Arbitrary<ProgressUpdate> = fc
  .record({
    t: fc.constantFrom(...titles),
    total: fc.integer({ min: 1, max: 1_000_000 }),
    frac: fc.double({ min: 0, max: 1, noNaN: true }),
    remote: fc.boolean(),
    done: fc.boolean(),
    bytes: fc.option(fc.integer({ min: 0, max: 1023 }), { nil: null }),
  })
  .map(({ t, total, frac, remote, done, bytes }) => {
    const current = Math.floor(total * frac);
    return {
      kind: 'progress',
      source: remote ? 'remote' : 'local',
      phase: t[1],
      title: t[0],
      current,
      total,
      percent: Math.floor((current * 100) / total),
      bytes,
      bytesPerSecond: bytes,
      done,
    } satisfies ProgressUpdate;
  });

/** git's rendering of a meter line (progress.c display()). */
function render(m: ProgressUpdate): string {
  const pct = String(m.percent ?? 0).padStart(3, ' ');
  const size =
    m.bytes === null ? '' : `, ${String(m.bytes)} bytes | ${String(m.bytesPerSecond ?? 0)} bytes/s`;
  const line = `${m.title}: ${pct}% (${String(m.current)}/${String(m.total ?? 0)})${size}${m.done ? ', done.' : ''}`;
  return m.source === 'remote' ? `remote: ${line}        ` : line;
}

const arbMessage = fc
  .string({ unit: 'grapheme', maxLength: 40 })
  // eslint-disable-next-line no-control-regex
  .map((s) => s.replace(/[\r\n\u001b]/g, ' ').trim())
  .filter((s) => s !== '' && parseProgressLine(s)?.kind === 'message');

const arbStderr = fc
  .array(
    fc.tuple(fc.oneof(arbMeter.map(render), arbMessage), fc.constantFrom('\r', '\n', '\r\n')),
    { maxLength: 30 },
  )
  .map((parts) => parts.map(([l, t]) => l + t).join(''));

function parseChunks(chunks: readonly Uint8Array[]): ProgressEvent[] {
  const p = new ProgressParser();
  const out: ProgressEvent[] = [];
  for (const c of chunks) out.push(...p.push(c));
  const end = p.end();
  if (end.ok) out.push(...end.value);
  return out;
}

describe('ProgressParser properties', () => {
  it('parse(render(meter)) == meter', () => {
    fc.assert(
      fc.property(arbMeter, (m) => {
        expect(parseProgressLine(render(m))).toEqual(m);
      }),
    );
  });

  it('parse(chunked(bytes)) == parse([bytes]) for any chunking', () => {
    fc.assert(
      fc.property(
        arbStderr.chain((text) => {
          const bytes = enc.encode(text);
          return fc.tuple(fc.constant(bytes), arb.chunking(bytes));
        }),
        ([bytes, chunks]) => {
          expect(parseChunks(chunks)).toEqual(parseChunks([bytes]));
        },
      ),
    );
  });

  it('never throws on arbitrary bytes; events are well-formed', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 512 }), (bytes) => {
        for (const e of parseChunks([bytes])) {
          if (e.kind === 'message') {
            expect(e.text).not.toMatch(/[\r\n]/);
            expect(e.text.trim()).not.toBe('');
          } else {
            expect(e.current).toBeGreaterThanOrEqual(0);
            if (e.percent !== null) expect(e.percent).toBeLessThanOrEqual(100);
          }
        }
      }),
    );
  });
});

const arbOid: fc.Arbitrary<Oid> = arb.oid('sha1');
const arbRef = fc
  .array(fc.stringMatching(/^[a-z0-9][a-z0-9_-]{0,8}$/), { minLength: 1, maxLength: 3 })
  .map((parts) => `refs/heads/${parts.join('/')}`);

describe('parser round trips', () => {
  it('push porcelain: parse(render(rows)) keeps flag, refs and summary', () => {
    const flags = [' ', '+', '-', '*', '!', '='] as const;
    fc.assert(
      fc.property(
        fc.array(
          fc.tuple(fc.constantFrom(...flags), arbRef, arbRef, fc.stringMatching(/^[a-z .]{0,12}$/)),
          {
            maxLength: 12,
          },
        ),
        (rows) => {
          const text = [
            'To x',
            ...rows.map(([f, s, d, sum]) => `${f}\t${f === '-' ? '' : s}:${d}\t${sum}`),
            'Done',
          ].join('\n');
          const parsed = parsePushPorcelain(enc.encode(text));
          expect(parsed.map((u) => [u.src, u.dst, u.summary])).toEqual(
            rows.map(([f, s, d, sum]) => [f === '-' ? null : s, d, sum]),
          );
        },
      ),
    );
  });

  it('ls-remote: parse(render(refs)) == refs', () => {
    fc.assert(
      fc.property(
        fc.uniqueArray(fc.tuple(arbRef, arbOid), { selector: ([r]) => r, maxLength: 20 }),
        (refs) => {
          const text = refs.map(([r, o]) => `${o}\t${r}\n`).join('');
          const r = parseLsRemote(enc.encode(text));
          expect(r.ok && r.value.refs).toEqual(refs.map(([name, oid]) => ({ name, oid })));
        },
      ),
    );
  });

  it('snapshots: applying diffSnapshots(before, after) to before yields after', () => {
    const arbSnap = fc
      .uniqueArray(fc.tuple(arbRef, arbOid), { selector: ([r]) => r, maxLength: 15 })
      .map((pairs) => parseRefSnapshot(enc.encode(pairs.map(([r, o]) => `${o} ${r}\n`).join(''))));
    fc.assert(
      fc.property(arbSnap, arbSnap, (before, after) => {
        const replay = new Map(before);
        for (const c of diffSnapshots(before, after)) {
          if (c.kind === 'deleted') {
            expect(c.from).toBe(before.get(c.ref));
            replay.delete(c.ref);
          } else if (c.to !== null) {
            replay.set(c.ref, c.to);
          }
        }
        expect(new Map([...replay].sort())).toEqual(new Map([...after].sort()));
      }),
    );
  });
});

describe('validation properties', () => {
  it('accepted names, URLs and refspecs never start with "-" nor contain control characters', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary', maxLength: 30 }), (s) => {
        for (const r of [checkRemoteName(s), checkUrl(s), checkRefspec(s)]) {
          if (!r.ok) continue;
          expect(r.value.startsWith('-')).toBe(false);
          // eslint-disable-next-line no-control-regex
          expect(/[\u0000-\u001f\u007f]/.test(r.value)).toBe(false);
        }
      }),
    );
  });

  it('accepted http(s) URLs never embed userinfo', () => {
    fc.assert(
      fc.property(
        fc.webUrl({ withQueryParameters: true }),
        fc.string({ maxLength: 8 }),
        (url, user) => {
          const name = user.replace(/[/?#@\s]/g, '') || 'u';
          const withUser = url.replace('://', () => `://${name}@`);
          expect(checkUrl(withUser).ok).toBe(false);
        },
      ),
    );
  });

  it('an accepted ssh:// login name is never redacted, a password always refused', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('ssh', 'git+ssh', 'ssh+git'),
        fc.stringMatching(/^[a-z][a-z0-9_-]{0,8}$/),
        fc.domain(),
        fc.option(fc.integer({ min: 1, max: 65535 }), { nil: undefined }),
        (scheme, user, host, port) => {
          const at = `${host}${port === undefined ? '' : `:${String(port)}`}/r.git`;
          const plain = checkUrl(`${scheme}://${user}@${at}`);
          expect(plain.ok).toBe(true);
          expect(redact(`${scheme}://${user}@${at}`)).toBe(`${scheme}://${user}@${at}`);
          expect(checkUrl(`${scheme}://${user}:pw@${at}`).ok).toBe(false);
        },
      ),
    );
  });
});
