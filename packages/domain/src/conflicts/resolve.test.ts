import { describe, expect, it } from 'vitest';

import { frozen, region, text, unwrap, unwrapErr } from './__fixtures__/build.js';

import {
  Resolve,
  assembleResult,
  parseConflicts,
  renderConflicts,
  type ConflictFile,
} from './index.js';

/** Two diff3 regions separated by context. */
const T =
  'head\n' +
  region({ ours: ['o1', 'o1b'], base: ['b1'], theirs: ['t1'] }) +
  'middle\n' +
  region({ ours: ['o2'], base: ['b2'], theirs: ['t2', 't2b'] }) +
  'tail\n';

const file = (t = T): ConflictFile => frozen(unwrap(parseConflicts(t)));
const out = (r: ReturnType<typeof Resolve.takeOurs>): string => unwrap(assembleResult(unwrap(r)));

describe('Resolve.takeOurs / takeTheirs / takeBase', () => {
  it('resolving every chunk to ours gives the ours file', () => {
    expect(out(Resolve.takeOurs(file()))).toBe('head\no1\no1b\nmiddle\no2\ntail\n');
  });

  it('resolving every chunk to theirs gives the theirs file', () => {
    expect(out(Resolve.takeTheirs(file()))).toBe('head\nt1\nmiddle\nt2\nt2b\ntail\n');
  });

  it('takes the base side', () => {
    expect(out(Resolve.takeBase(file()))).toBe('head\nb1\nmiddle\nb2\ntail\n');
  });

  it('resolves one chunk by index and leaves the others unresolved', () => {
    const f = unwrap(Resolve.takeTheirs(file(), 1));
    expect(f.chunks[0]?.resolution).toBeUndefined();
    expect(f.chunks[1]?.resolution).toEqual({ kind: 'theirs' });
    expect(f.chunks[1]?.result).toBe('t2\nt2b\n');
    expect(f.segments[3]).toBe(f.chunks[1]);
    expect(renderConflicts(f)).toBe(
      'head\n' +
        region({ ours: ['o1', 'o1b'], base: ['b1'], theirs: ['t1'] }) +
        'middle\nt2\nt2b\ntail\n',
    );
    const e = unwrapErr(assembleResult(f));
    expect(e.code).toBe('Conflict');
    expect(e.message.params).toEqual({ unresolved: 1, line: 2 });
  });

  it('resolves a list of chunks; duplicates are harmless', () => {
    const f = unwrap(Resolve.takeOurs(file(), [1, 0, 1]));
    expect(f.chunks.map((c) => c.resolution?.kind)).toEqual(['ours', 'ours']);
    expect(
      unwrap(Resolve.takeOurs(file(), [])).chunks.every((c) => c.resolution === undefined),
    ).toBe(true);
  });

  it('re-resolving replaces the earlier resolution', () => {
    const f = unwrap(Resolve.takeTheirs(unwrap(Resolve.takeOurs(file())), 0));
    expect(f.chunks.map((c) => c.resolution?.kind)).toEqual(['theirs', 'ours']);
    expect(out(Resolve.takeOurs(f))).toBe(out(Resolve.takeOurs(file())));
  });

  it('refuses takeBase on a merge-style chunk and applies nothing', () => {
    const t =
      region({ ours: ['o'], base: ['b'], theirs: ['t'] }) + region({ ours: ['o'], theirs: ['t'] });
    const e = unwrapErr(Resolve.takeBase(file(t)));
    expect(e.code).toBe('InvalidArgument');
    expect(e.message.key).toBe('conflicts.resolve.noBase');
    expect(e.message.params).toEqual({ chunk: 1, line: 8 });
    expect(unwrap(Resolve.takeBase(file(t), 0)).chunks[0]?.result).toBe('b\n');
  });

  it.each([-1, 2, 1.5, Number.NaN, Number.POSITIVE_INFINITY])('rejects chunk index %s', (i) => {
    const e = unwrapErr(Resolve.takeOurs(file(), i));
    expect(e.code).toBe('InvalidArgument');
    expect(e.message.key).toBe('conflicts.resolve.chunkIndex');
    expect(e.message.params?.['count']).toBe(2);
  });

  it('rejects a list with one bad index without applying the good ones', () => {
    expect(unwrapErr(Resolve.takeTheirs(file(), [0, 7])).message.params).toEqual({
      index: 7,
      count: 2,
    });
  });

  it('rejects any index on a file without chunks, and resolving all of them is a no-op', () => {
    const f = file('plain\n');
    expect(unwrapErr(Resolve.takeOurs(f, 0)).code).toBe('InvalidArgument');
    expect(unwrap(Resolve.takeOurs(f))).toEqual(f);
    expect(unwrap(assembleResult(f))).toBe('plain\n');
  });

  it('never mutates the input file', () => {
    const f = file();
    const before = JSON.stringify(f);
    unwrap(Resolve.takeOurs(f));
    unwrap(Resolve.custom(f, 0, 'x'));
    unwrap(Resolve.reset(unwrap(Resolve.takeOurs(f))));
    expect(JSON.stringify(f)).toBe(before);
  });
});

describe('Resolve.takeBoth', () => {
  it('keeps both sides in the given order', () => {
    expect(out(Resolve.takeBoth(file(), 'ours-first'))).toBe(
      'head\no1\no1b\nt1\nmiddle\no2\nt2\nt2b\ntail\n',
    );
    expect(out(Resolve.takeBoth(file(), 'theirs-first'))).toBe(
      'head\nt1\no1\no1b\nmiddle\nt2\nt2b\no2\ntail\n',
    );
  });

  it('records the order and resolves only the selected chunk', () => {
    const f = unwrap(Resolve.takeBoth(file(), 'theirs-first', 0));
    expect(f.chunks[0]?.resolution).toEqual({ kind: 'both', order: 'theirs-first' });
    expect(f.chunks[1]?.resolution).toBeUndefined();
  });

  it('keeps CRLF line endings of both sides', () => {
    const t = region({ ours: ['a'], theirs: ['b'], eol: '\r\n' });
    expect(out(Resolve.takeBoth(file(t), 'ours-first'))).toBe('a\r\nb\r\n');
  });
});

describe('Resolve.custom', () => {
  it('uses the text as the chunk result', () => {
    const f = unwrap(Resolve.custom(file(), 1, 'merged\nby hand\n'));
    expect(f.chunks[1]?.resolution).toEqual({ kind: 'custom' });
    expect(out(Resolve.takeOurs(f, 0))).toBe('head\no1\no1b\nmiddle\nmerged\nby hand\ntail\n');
  });

  it('adds the close marker line ending to text without a final LF', () => {
    expect(unwrap(Resolve.custom(file(), 0, 'x')).chunks[0]?.result).toBe('x\n');
    const crlf = file(region({ ours: ['a'], theirs: ['b'], eol: '\r\n' }) + 'z\r\n');
    expect(unwrap(Resolve.custom(crlf, 0, 'x\r\ny')).chunks[0]?.result).toBe('x\r\ny\r\n');
  });

  it('completes a CRLF cut before its LF instead of doubling the CR', () => {
    const crlf = file(region({ ours: ['a'], theirs: ['b'], eol: '\r\n' }) + 'z\r\n');
    expect(unwrap(Resolve.custom(crlf, 0, 'x\r')).chunks[0]?.result).toBe('x\r\n');
    expect(unwrap(Resolve.custom(file(), 0, 'x\r')).chunks[0]?.result).toBe('x\r\n');
  });

  it('adds nothing when the text is empty, already ends with LF, or the region ends the file without EOL', () => {
    expect(unwrap(Resolve.custom(file(), 0, '')).chunks[0]?.result).toBe('');
    expect(unwrap(Resolve.custom(file(), 0, 'x\r\n')).chunks[0]?.result).toBe('x\r\n');
    const atEof = file('<<<<<<< a\no\n=======\nt\n>>>>>>> b');
    expect(unwrap(Resolve.custom(atEof, 0, 'x')).chunks[0]?.result).toBe('x');
    expect(unwrap(assembleResult(unwrap(Resolve.custom(atEof, 0, 'x'))))).toBe('x');
  });

  it('rejects an invalid chunk', () => {
    expect(unwrapErr(Resolve.custom(file(), 5, 'x')).code).toBe('InvalidArgument');
  });

  it('lets assembleResult refuse text that still holds markers', () => {
    const f = unwrap(Resolve.custom(unwrap(Resolve.takeOurs(file())), 1, '<<<<<<< HEAD\nx\n'));
    const e = unwrapErr(assembleResult(f));
    expect(e.code).toBe('Conflict');
    expect(e.message.key).toBe('conflicts.assemble.markersLeft');
    expect(e.message.params).toEqual({ chunk: 1, line: 11 });
    const both = unwrap(Resolve.custom(f, 0, '>>>>>>>\n'));
    expect(unwrapErr(assembleResult(both)).message.params).toEqual({ chunk: 0, line: 2 });
    const close = unwrap(
      Resolve.custom(unwrap(Resolve.takeOurs(file())), 0, 'x\n>>>>>>> feature\n'),
    );
    expect(unwrapErr(assembleResult(close)).message.params).toEqual({ chunk: 0, line: 2 });
  });

  it('accepts marker look-alikes and lone separators in custom text', () => {
    const f = unwrap(
      Resolve.custom(unwrap(Resolve.takeOurs(file())), 0, 'Title\n=======\n<<<<<<<< 8\n'),
    );
    expect(unwrap(assembleResult(f))).toContain('Title\n=======\n<<<<<<<< 8\n');
  });
});

describe('Resolve.pick', () => {
  it('builds the result from chosen lines in the given order', () => {
    const f = unwrap(
      Resolve.pick(file(), 0, [
        { side: 'theirs', line: 0 },
        { side: 'ours', line: 1 },
        { side: 'base', line: 0 },
        { side: 'ours', line: 1 },
      ]),
    );
    expect(f.chunks[0]?.resolution).toEqual({ kind: 'pick' });
    expect(f.chunks[0]?.result).toBe('t1\no1b\nb1\no1b\n');
  });

  it('resolves to nothing with an empty pick list', () => {
    expect(unwrap(Resolve.pick(file(), 1, [])).chunks[1]?.result).toBe('');
  });

  it('keeps each picked line ending (CRLF)', () => {
    const t = region({ ours: ['a', 'b'], theirs: ['c'], eol: '\r\n' });
    expect(
      unwrap(
        Resolve.pick(file(t), 0, [
          { side: 'ours', line: 1 },
          { side: 'theirs', line: 0 },
        ]),
      ).chunks[0]?.result,
    ).toBe('b\r\nc\r\n');
  });

  it.each([
    [{ side: 'ours', line: 2 }],
    [{ side: 'theirs', line: -1 }],
    [{ side: 'base', line: 0.5 }],
    [{ side: 'ours', line: Number.NaN }],
  ] as const)('rejects a pick of a line that does not exist (%o)', (p) => {
    const e = unwrapErr(Resolve.pick(file(), 0, [p]));
    expect(e.code).toBe('InvalidArgument');
    expect(e.message.key).toBe('conflicts.resolve.pickLine');
    expect(e.message.params?.['side']).toBe(p.side);
  });

  it('rejects picking base lines of a merge-style chunk', () => {
    const t = region({ ours: ['o'], theirs: ['t'] });
    expect(unwrapErr(Resolve.pick(file(t), 0, [{ side: 'base', line: 0 }])).message.key).toBe(
      'conflicts.resolve.noBase',
    );
  });

  it('rejects any line of an empty side', () => {
    const t = region({ ours: [], base: ['b'], theirs: ['t'] });
    expect(unwrapErr(Resolve.pick(file(t), 0, [{ side: 'ours', line: 0 }])).code).toBe(
      'InvalidArgument',
    );
  });
});

describe('Resolve.reset', () => {
  it('makes resolved chunks unresolved again and restores the conflicted text', () => {
    const resolved = unwrap(Resolve.takeTheirs(file()));
    const back = unwrap(Resolve.reset(resolved));
    expect(back).toEqual(file());
    expect(renderConflicts(back)).toBe(T);
  });

  it('resets only the selected chunk', () => {
    const f = unwrap(Resolve.reset(unwrap(Resolve.takeTheirs(file())), 0));
    expect(f.chunks.map((c) => c.resolution?.kind)).toEqual([undefined, 'theirs']);
    expect('result' in (f.chunks[0] ?? {})).toBe(false);
  });

  it('keeps merge-style chunks without a base key', () => {
    const t = region({ ours: ['o'], theirs: ['t'] });
    const f = unwrap(Resolve.reset(unwrap(Resolve.takeOurs(file(t)))));
    expect('base' in (f.chunks[0] ?? {})).toBe(false);
    expect(renderConflicts(f)).toBe(t);
  });
});

describe('assembleResult', () => {
  it('reports every unresolved chunk count and the first line', () => {
    const e = unwrapErr(assembleResult(file()));
    expect(e).toMatchObject({
      code: 'Conflict',
      message: { key: 'conflicts.assemble.unresolved', params: { unresolved: 2, line: 2 } },
      details: { unresolved: 2, line: 2 },
    });
  });

  it('accepts a base with nested virtual-base markers (other size) as content', () => {
    const t = region({
      ours: ['BA'],
      base: [
        '<<<<<<<<< Temporary merge branch 1',
        'A',
        '=========',
        'B',
        '>>>>>>>>> Temporary merge branch 2',
      ],
      theirs: ['AB'],
    });
    expect(out(Resolve.takeBase(file(t)))).toContain('<<<<<<<<< Temporary');
  });

  it('keeps context verbatim, including CRLF and a missing final newline', () => {
    const t = 'a\r\n' + region({ ours: ['o'], theirs: ['t'], eol: '\r\n' }) + 'z';
    expect(out(Resolve.takeTheirs(file(t)))).toBe('a\r\nt\r\nz');
  });

  it('keeps the text of a fully resolved large file', () => {
    const lines = Array.from({ length: 5000 }, (_, i) => `l${String(i)}`);
    const t = lines.map((l) => region({ ours: [l], theirs: ['x'] })).join('');
    expect(out(Resolve.takeOurs(file(t)))).toBe(text(lines));
  });
});
