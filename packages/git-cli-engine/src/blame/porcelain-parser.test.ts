import { describe, expect, it } from 'vitest';

import { oneByteChunks, renderPorcelain, splitAt, utf8 } from './__fixtures__/render.js';
import { BlamePorcelainParser } from './porcelain-parser.js';
import type { BlameHunk } from './types.js';

const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const S = 'c'.repeat(64);

function meta(
  o: { name?: string; mail?: string; time?: number; tz?: string; summary?: string } = {},
): string {
  const name = o.name ?? 'Ann';
  const mail = o.mail ?? '<ann@example.com>';
  const time = o.time ?? 1700000000;
  const tz = o.tz ?? '+0000';
  return (
    `author ${name}\nauthor-mail ${mail}\nauthor-time ${time}\nauthor-tz ${tz}\n` +
    `committer ${name}\ncommitter-mail ${mail}\ncommitter-time ${time}\ncommitter-tz ${tz}\n` +
    `summary ${o.summary ?? 'subject'}\n`
  );
}

const one = `${A} 1 1 1\n${meta()}filename f.txt\n\tline\n`;

function parse(text: string): { hunks: BlameHunk[]; error?: string } {
  const r = new BlamePorcelainParser().parseAll(utf8(text));
  return r.ok ? { hunks: r.value } : { hunks: [], error: r.error.code };
}

function failure(text: string): string {
  const p = new BlamePorcelainParser();
  p.push(utf8(text));
  const r = p.end();
  if (r.ok) throw new Error('expected a parse error');
  expect(r.error.code).toBe('ParseError');
  return String(r.error.details['reason']);
}

describe('BlamePorcelainParser', () => {
  it('parses a single-line hunk', () => {
    const { hunks } = parse(one);
    expect(hunks).toEqual([
      {
        oid: A,
        finalStart: 1,
        lineCount: 1,
        origStart: 1,
        path: 'f.txt',
        author: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 0 },
        committer: { name: 'Ann', email: 'ann@example.com', time: 1700000000, offsetMinutes: 0 },
        summary: 'subject',
        boundary: false,
        lines: ['line'],
      },
    ]);
  });

  it('groups the lines of an entry and keeps commit headers of repeated commits', () => {
    const text =
      `${A} 1 1 2\n${meta()}filename f.txt\n\ta\n${A} 2 2\n\tb\n` +
      `${B} 7 3 1\n${meta({ name: 'Bob', summary: 'second' })}previous ${A} f.txt\nfilename f.txt\n\tc\n` +
      `${A} 3 4 1\n\td\n`;
    const { hunks } = parse(text);
    expect(hunks.map((h) => [h.oid, h.finalStart, h.lineCount, h.origStart, h.lines])).toEqual([
      [A, 1, 2, 1, ['a', 'b']],
      [B, 3, 1, 7, ['c']],
      [A, 4, 1, 3, ['d']],
    ]);
    expect(hunks[1]?.author.name).toBe('Bob');
    expect(hunks[1]?.previous).toEqual({ oid: A, path: 'f.txt' });
    expect(hunks[2]?.author.name).toBe('Ann');
    expect(hunks[2]?.summary).toBe('subject');
    expect(hunks[2]?.previous).toBeUndefined();
  });

  it('reads time zones and angle-bracketed e-mails', () => {
    const text = `${A} 1 1 1\n${meta({ tz: '-0530', mail: '<>', name: '' })}filename f\n\tx\n`;
    const h = parse(text).hunks[0];
    expect(h?.author).toEqual({ name: '', email: '', time: 1700000000, offsetMinutes: -330 });
    const plus = parse(`${A} 1 1 1\n${meta({ tz: '+1245' })}filename f\n\tx\n`).hunks[0];
    expect(plus?.author.offsetMinutes).toBe(765);
    const bare = parse(`${A} 1 1 1\n${meta({ mail: 'no-brackets' })}filename f\n\tx\n`).hunks[0];
    expect(bare?.author.email).toBe('no-brackets');
  });

  it('marks boundary commits', () => {
    const h = parse(`${A} 1 1 1\n${meta()}boundary\nfilename f\n\tx\n`).hunks[0];
    expect(h?.boundary).toBe(true);
  });

  it('keeps CR, tabs, BOM, empty lines and header-looking content verbatim', () => {
    const text =
      `${A} 1 1 4\n${meta()}filename f\n\t\ufeffbom\r\n${A} 2 2\n\t\n${A} 3 3\n\ta\tb  c\r\n` +
      `${A} 4 4\n\t${B} 9 9 9\n`;
    const h = parse(text).hunks[0];
    expect(h?.lines).toEqual(['\ufeffbom\r', '', 'a\tb  c\r', `${B} 9 9 9`]);
  });

  it('decodes unicode content, names and summaries', () => {
    const text = `${A} 1 1 1\n${meta({ name: 'Zoë 日本', summary: 'ünï ✓ 😀' })}filename f\n\t日本語 😀\n`;
    const h = parse(text).hunks[0];
    expect(h?.author.name).toBe('Zoë 日本');
    expect(h?.summary).toBe('ünï ✓ 😀');
    expect(h?.lines).toEqual(['日本語 😀']);
  });

  it('replaces invalid UTF-8 in content with U+FFFD instead of failing', () => {
    const head = utf8(`${A} 1 1 1\n${meta()}filename f\n\t`);
    const bytes = new Uint8Array([...head, 0xff, 0xfe, 0x41, 0x0a]);
    const r = new BlamePorcelainParser().parseAll(bytes);
    expect(r.ok && r.value[0]?.lines).toEqual(['��A']);
  });

  it('unquotes C-quoted file names (filename and previous)', () => {
    const text =
      `${A} 1 1 1\n${meta()}previous ${B} "d q/w\\"x\\\\\\303\\251.txt"\n` +
      `filename "d q/w\\"x\\\\\\303\\251.txt"\n\tx\n`;
    const h = parse(text).hunks[0];
    expect(h?.path).toBe('d q/w"x\\é.txt');
    expect(h?.previous?.path).toBe('d q/w"x\\é.txt');
  });

  it('keeps file names with spaces and shell-looking characters', () => {
    const h = parse(`${A} 1 1 1\n${meta()}filename -rf $(x) ;a b.txt\n\tx\n`).hunks[0];
    expect(h?.path).toBe('-rf $(x) ;a b.txt');
  });

  it('uses the filename repeated for a commit that touched several paths', () => {
    const text = `${A} 1 1 1\n${meta()}filename a.txt\n\tx\n` + `${A} 5 2 1\nfilename b.txt\n\ty\n`;
    const { hunks } = parse(text);
    expect(hunks.map((h) => h.path)).toEqual(['a.txt', 'b.txt']);
  });

  it('takes previous per path of a multi-path commit (git 2.43 -C output shape)', () => {
    // Recorded shape: commit B modified a.txt (has a parent version) and added c.txt (none);
    // git prints `previous` with `filename` for each path, and omits it for the added one.
    const text =
      `${B} 21 1 1\n${meta()}previous ${A} a.txt\nfilename a.txt\n\tx\n` +
      `${B} 1 2 1\nfilename c.txt\n\ty\n` +
      `${B} 22 3 1\nprevious ${A} a.txt\nfilename a.txt\n\tz\n`;
    const { hunks } = parse(text);
    expect(hunks.map((h) => [h.path, h.previous])).toEqual([
      ['a.txt', { oid: A, path: 'a.txt' }],
      ['c.txt', undefined],
      ['a.txt', { oid: A, path: 'a.txt' }],
    ]);
    expect('previous' in (hunks[1] ?? {})).toBe(false);
  });

  it('accepts sha256 object ids', () => {
    const h = parse(`${S} 1 1 1\n${meta()}filename f\n\tx\n`).hunks[0];
    expect(h?.oid).toBe(S);
  });

  it('ignores unknown headers (ignored, unblamable, future ones)', () => {
    const h = parse(
      `${A} 1 1 1\n${meta()}ignored\nunblamable\nfuture-key value\nfilename f\n\tx\n`,
    );
    expect(h.hunks).toHaveLength(1);
  });

  it('returns nothing for empty output', () => {
    expect(parse('')).toEqual({ hunks: [] });
    const p = new BlamePorcelainParser();
    expect(p.push(new Uint8Array(0))).toEqual([]);
    expect(p.end()).toEqual({ ok: true, value: [] });
  });

  it('emits a hunk as soon as its last line is read, not at the end', () => {
    const p = new BlamePorcelainParser();
    const text = utf8(`${A} 1 1 2\n${meta()}filename f\n\ta\n${A} 2 2\n\tb\n${B} 1 3 1\n`);
    const first = p.push(text);
    expect(first.map((h) => h.lines)).toEqual([['a', 'b']]);
  });

  it('does not depend on chunking (1-byte chunks, split inside multi-byte characters)', () => {
    const text = utf8(
      `${A} 1 1 2\n${meta({ name: 'Zoë', summary: '日本' })}filename "é.txt"\n\t😀\r\n${A} 2 2\n\t日本\n`,
    );
    const whole = new BlamePorcelainParser().parseAll(text);
    const p = new BlamePorcelainParser();
    const got: BlameHunk[] = [];
    for (const c of oneByteChunks(text)) got.push(...p.push(c));
    const tail = p.end();
    expect(tail.ok).toBe(true);
    expect(got).toEqual(whole.ok ? whole.value : null);
  });

  it('copies chunks it keeps (the caller may reuse its buffer)', () => {
    const text = utf8(one);
    const buf = new Uint8Array(text.length);
    buf.set(text);
    const p = new BlamePorcelainParser();
    const got: BlameHunk[] = [];
    got.push(...p.push(buf.subarray(0, 10)));
    buf.fill(0x78);
    got.push(...p.push(text.subarray(10)));
    expect(p.end().ok).toBe(true);
    expect(got[0]?.oid).toBe(A);
  });

  describe('errors', () => {
    it.each([
      ['garbage header', 'hello\n', 'malformed entry header'],
      ['short oid', `${'a'.repeat(39)} 1 1 1\n`, 'malformed entry header'],
      ['upper-case oid', `${'A'.repeat(40)} 1 1 1\n`, 'malformed entry header'],
      ['zero line number', `${A} 0 1 1\n`, 'invalid line number'],
      ['zero final line', `${A} 1 0 1\n`, 'invalid line number'],
      ['zero count', `${A} 1 1 0\n`, 'invalid line count'],
      ['unsafe count', `${A} 1 1 99999999999999999999\n`, 'invalid line count'],
      ['line header without entry', `${A} 1 1\n`, 'line header without an entry'],
      ['content without header', '\tx\n', 'malformed entry header'],
      ['bad time zone', `${A} 1 1 1\n${meta({ tz: '+12' })}filename f\n\tx\n`, 'invalid time zone'],
      ['bad time', `${A} 1 1 1\n${meta({ time: -5 })}filename f\n\tx\n`, 'invalid date'],
      ['missing headers', `${A} 1 1 1\n\tx\n`, 'entry without commit header'],
      ['missing file name', `${A} 1 1 1\n${meta()}\tx\n`, 'entry without file name'],
      ['escaping file name', `${A} 1 1 1\n${meta()}filename ../x\n\tx\n`, 'invalid file name'],
      ['absolute file name', `${A} 1 1 1\n${meta()}filename /x\n\tx\n`, 'invalid file name'],
      [
        'bad previous',
        `${A} 1 1 1\n${meta()}previous nothex f\nfilename f\n\tx\n`,
        'invalid previous',
      ],
      [
        'previous without path',
        `${A} 1 1 1\n${meta()}previous ${B} \nfilename f\n\tx\n`,
        'invalid previous',
      ],
      [
        'header after the first line',
        `${A} 1 1 2\n${meta()}filename f\n\ta\n${A} 2 2\nsummary x\n\tb\n`,
        'commit header after the first line of an entry',
      ],
      [
        'entry cut short by a new entry',
        `${A} 1 1 2\n${meta()}filename f\n\ta\n${B} 1 2 1\n`,
        'entry ended before its last line',
      ],
      [
        'non-consecutive final line',
        `${A} 1 1 2\n${meta()}filename f\n\ta\n${A} 2 5\n`,
        'line numbers are not consecutive',
      ],
      [
        'non-consecutive original line',
        `${A} 1 1 2\n${meta()}filename f\n\ta\n${A} 9 2\n`,
        'line numbers are not consecutive',
      ],
      [
        'continuation of another commit',
        `${A} 1 1 2\n${meta()}filename f\n\ta\n${B} 2 2\n`,
        'line header without an entry',
      ],
    ])('%s', (_name, text, reason) => {
      expect(failure(text)).toBe(reason);
    });

    it('fails when the output ends inside an entry', () => {
      expect(failure(`${A} 1 1 3\n${meta()}filename f\n\ta\n`)).toBe('output ends inside an entry');
      expect(failure(`${A} 1 1 1\n${meta()}`)).toBe('output ends inside an entry');
    });

    it('fails when the output ends inside a line', () => {
      expect(failure(one.slice(0, -1))).toBe('output ends inside a line');
      expect(failure(`${A} 1`)).toBe('output ends inside a line');
    });

    it('keeps hunks delivered before an error and then stops', () => {
      const p = new BlamePorcelainParser();
      const before = p.push(utf8(`${one}garbage\n`));
      expect(before).toHaveLength(1);
      expect(p.error?.code).toBe('ParseError');
      expect(p.push(utf8(one))).toEqual([]);
      const r = p.end();
      expect(r.ok).toBe(false);
      expect(r.ok ? undefined : r.error.code).toBe('ParseError');
    });

    it('latches the first error', () => {
      const p = new BlamePorcelainParser();
      p.push(utf8('bad\n'));
      const first = p.error;
      p.push(utf8('worse\n'));
      expect(p.error).toBe(first);
    });

    it('records the line number and a bounded excerpt', () => {
      const p = new BlamePorcelainParser();
      p.push(utf8(`${one}${'x'.repeat(500)}\n`));
      expect(p.error?.details).toMatchObject({ parser: 'blame porcelain', record: 13 });
      expect(String(p.error?.details['near']).length).toBeLessThan(100);
    });

    it('does not echo more than the excerpt of a long line', () => {
      expect(failure('x'.repeat(10_000) + '\n')).toBe('malformed entry header');
    });
  });

  describe('misuse', () => {
    it('rejects push after end, a second end and parseAll on a used parser', () => {
      const p = new BlamePorcelainParser();
      p.end();
      expect(() => p.push(utf8('x'))).toThrow();
      expect(() => p.end()).toThrow();
      const q = new BlamePorcelainParser();
      q.push(utf8(''));
      expect(() => q.parseAll(utf8(one))).toThrow();
    });
  });

  describe('large inputs', () => {
    it('parses a 200k-line file in many small hunks quickly', () => {
      const hunks: BlameHunk[] = [];
      const base = parse(one).hunks[0]!;
      for (let i = 0; i < 100_000; i++) {
        hunks.push({
          ...base,
          finalStart: 1 + 2 * i,
          origStart: 1 + 2 * i,
          lineCount: 2,
          lines: [`line ${2 * i}`, `line ${2 * i + 1}`],
        });
      }
      const text = utf8(renderPorcelain(hunks));
      const t0 = performance.now();
      const p = new BlamePorcelainParser();
      let n = 0;
      for (const c of splitAt(
        text,
        Array.from({ length: 2000 }, (_, i) => i * 997),
      )) {
        n += p.push(c).length;
      }
      expect(p.end().ok).toBe(true);
      expect(n).toBe(100_000);
      expect(performance.now() - t0).toBeLessThan(5000);
    });

    it('handles one enormous entry without quadratic work', () => {
      const lines = Array.from({ length: 50_000 }, (_, i) => `l${i}`);
      let text = `${A} 1 1 ${lines.length}\n${meta()}filename f\n\t${lines[0]}\n`;
      for (let i = 1; i < lines.length; i++) text += `${A} ${i + 1} ${i + 1}\n\t${lines[i]}\n`;
      const r = new BlamePorcelainParser().parseAll(utf8(text));
      expect(r.ok && r.value[0]?.lines.length).toBe(50_000);
    });

    it('handles a very long single line split across chunks', () => {
      const long = 'y'.repeat(2_000_000);
      const bytes = utf8(`${A} 1 1 1\n${meta()}filename f\n\t${long}\n`);
      const p = new BlamePorcelainParser();
      const got: BlameHunk[] = [];
      for (const c of splitAt(
        bytes,
        Array.from({ length: 50 }, (_, i) => i * 40_000 + 3),
      )) {
        got.push(...p.push(c));
      }
      expect(p.end().ok).toBe(true);
      expect(got[0]?.lines[0]).toHaveLength(2_000_000);
    });
  });
});
