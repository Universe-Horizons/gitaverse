import { describe, expect, it } from 'vitest';

import { region, text, unwrap, unwrapErr } from './__fixtures__/build.js';

import { parseConflicts, renderConflicts, type ConflictChunk, type ConflictFile } from './index.js';

const parse = (
  t: string,
  ...rest: Parameters<typeof parseConflicts> extends [string, ...infer R] ? R : never
): ConflictFile => unwrap(parseConflicts(t, ...rest));

function only(f: ConflictFile): ConflictChunk {
  expect(f.chunks).toHaveLength(1);
  const c = f.chunks[0];
  if (c === undefined) throw new Error('no chunk');
  return c;
}

describe('parseConflicts: marker styles', () => {
  it('parses a merge-style region as git writes it', () => {
    const t = 'a\nX\n<<<<<<< HEAD\nZ\n=======\nY\n>>>>>>> feat\nd\ne';
    const f = parse(t);
    expect(f.style).toBe('merge');
    expect(f.markerSize).toBe(7);
    expect(f.eol).toBe('lf');
    const c = only(f);
    expect(c).toEqual({
      kind: 'conflict',
      index: 0,
      startLine: 2,
      endLine: 7,
      ours: 'Z\n',
      theirs: 'Y\n',
      labels: { ours: 'HEAD', theirs: 'feat' },
      markers: {
        open: '<<<<<<< HEAD\n',
        separator: '=======\n',
        close: '>>>>>>> feat\n',
      },
    });
    expect(f.segments).toEqual([
      { kind: 'context', startLine: 0, text: 'a\nX\n' },
      c,
      { kind: 'context', startLine: 7, text: 'd\ne' },
    ]);
    expect(renderConflicts(f)).toBe(t);
  });

  it('parses a diff3-style region with its base and base label', () => {
    const t = 'a\n<<<<<<< HEAD\nX\nZ\n||||||| 44ba70e\nb\nc\n=======\nX\nY\n>>>>>>> feat\nd\n';
    const f = parse(t);
    expect(f.style).toBe('diff3');
    const c = only(f);
    expect(c.base).toBe('b\nc\n');
    expect(c.ours).toBe('X\nZ\n');
    expect(c.theirs).toBe('X\nY\n');
    expect(c.labels).toEqual({ ours: 'HEAD', base: '44ba70e', theirs: 'feat' });
    expect(c.markers.base).toBe('||||||| 44ba70e\n');
    expect(c.startLine).toBe(1);
    expect(c.endLine).toBe(11);
  });

  it('accepts zdiff3 text with the diff3 grammar and reports the style it was given', () => {
    const t = 'a\nX\n<<<<<<< HEAD\nZ\n||||||| 44ba70e\nb\nc\n=======\nY\n>>>>>>> feat\nd\n';
    expect(parse(t, 'zdiff3').style).toBe('zdiff3');
    expect(parse(t, 'diff3').style).toBe('diff3');
    expect(parse(t).style).toBe('diff3');
  });

  it('accepts regions with and without base in auto mode', () => {
    const t =
      region({ ours: ['o1'], theirs: ['t1'] }) +
      'mid\n' +
      region({ ours: ['o2'], base: ['b2'], theirs: ['t2'] });
    const f = parse(t);
    expect(f.style).toBe('diff3');
    expect(f.chunks.map((c) => c.base)).toEqual([undefined, 'b2\n']);
    expect('base' in (f.chunks[0] ?? {})).toBe(false);
    expect(f.chunks[0]?.markers.base).toBeUndefined();
  });

  it('requires a base section for diff3 and zdiff3', () => {
    const t = 'x\n' + region({ ours: ['o'], theirs: ['t'] });
    for (const style of ['diff3', 'zdiff3'] as const) {
      const e = unwrapErr(parseConflicts(t, style));
      expect(e.code).toBe('ParseError');
      expect(e.message.key).toBe('conflicts.parse.missingBase');
      expect(e.message.params).toEqual({ start: 2, style });
    }
    expect(parse(t, 'merge').chunks).toHaveLength(1);
  });

  it('reads ||||||| lines as content in merge style', () => {
    const t = '<<<<<<< HEAD\nours\n||||||| not a base\n=======\ntheirs\n|||||||\n>>>>>>> x\n';
    const c = only(parse(t, 'merge'));
    expect(c.ours).toBe('ours\n||||||| not a base\n');
    expect(c.base).toBeUndefined();
    expect(c.theirs).toBe('theirs\n|||||||\n');
    expect(renderConflicts(parse(t, 'merge'))).toBe(t);
  });

  it('parses adjacent regions without context between them', () => {
    const t = region({ ours: ['a'], theirs: ['b'] }) + region({ ours: ['c'], theirs: ['d'] });
    const f = parse(t);
    expect(f.segments.map((s) => s.kind)).toEqual(['conflict', 'conflict']);
    expect(f.chunks.map((c) => [c.index, c.startLine, c.endLine])).toEqual([
      [0, 0, 5],
      [1, 5, 10],
    ]);
  });

  it('parses empty sides (deletion against modification)', () => {
    const c = only(parse(region({ ours: [], base: ['old'], theirs: ['new'] })));
    expect(c.ours).toBe('');
    expect(c.base).toBe('old\n');
    expect(c.theirs).toBe('new\n');
    const empty = only(parse(region({ ours: [], base: [], theirs: [] })));
    expect([empty.ours, empty.base, empty.theirs]).toEqual(['', '', '']);
  });

  it('returns a file without chunks for text without conflicts', () => {
    expect(parse('')).toEqual({
      style: 'merge',
      markerSize: 7,
      eol: 'none',
      segments: [],
      chunks: [],
    });
    const f = parse('just\ntext\n');
    expect(f.chunks).toEqual([]);
    expect(f.segments).toEqual([{ kind: 'context', startLine: 0, text: 'just\ntext\n' }]);
  });
});

describe('parseConflicts: marker recognition', () => {
  it('accepts bare markers without labels', () => {
    const c = only(parse('<<<<<<<\na\n|||||||\nb\n=======\nc\n>>>>>>>\n'));
    expect(c.labels).toEqual({});
    expect(c.base).toBe('b\n');
  });

  it('accepts a tab before the label of base and separator markers only', () => {
    const c = only(parse('<<<<<<< o\na\n|||||||\tbase label\nb\n=======\tx\nc\n>>>>>>> t\n'));
    expect(c.labels.base).toBe('base label');
    expect(c.base).toBe('b\n');
    // `<<<<<<<\t` and `>>>>>>>\t` are content, so this region never closes.
    expect(unwrapErr(parseConflicts('<<<<<<< o\na\n=======\nc\n>>>>>>>\tt\n')).message.key).toBe(
      'conflicts.parse.unterminated',
    );
    expect(parse('<<<<<<<\tnot a marker\n').chunks).toEqual([]);
  });

  it('keeps labels verbatim, including spaces, colons, parentheses and unicode', () => {
    const c = only(
      parse(
        region({
          ours: ['x'],
          base: ['y'],
          theirs: ['z'],
          oursLabel: 'HEAD:dir/a file.txt',
          baseLabel: 'parent of 181d28f (fix: thing)',
          theirsLabel: '181d28f (fix: thing):b ünï 日本.txt',
        }),
      ),
    );
    expect(c.labels).toEqual({
      ours: 'HEAD:dir/a file.txt',
      base: 'parent of 181d28f (fix: thing)',
      theirs: '181d28f (fix: thing):b ünï 日本.txt',
    });
  });

  it('keeps an empty label (marker followed by one space)', () => {
    const c = only(parse('<<<<<<< \na\n=======\nb\n>>>>>>> \n'));
    expect(c.labels).toEqual({ ours: '', theirs: '' });
  });

  it('treats runs of other lengths and other trailing characters as content', () => {
    const lookalikes = [
      '<<<<<<<<< nine',
      '<<<<<< six',
      '<<<<<<<x',
      '>>>>>>>x',
      '>>>>>>>>',
      '======== eight',
      '|||||||| eight',
      '======',
      ' <<<<<<< indented',
    ];
    const f = parse(text(lookalikes));
    expect(f.chunks).toEqual([]);
    const inside = only(parse(region({ ours: lookalikes, theirs: lookalikes })));
    expect(inside.ours).toBe(text(lookalikes));
    expect(inside.theirs).toBe(text(lookalikes));
  });

  it('treats stray separator, base and close markers outside regions as content (rerere)', () => {
    const t =
      'Title\n=======\n\n|||||||\n>>>>>>> quoted\n' + region({ ours: ['a'], theirs: ['b'] });
    const f = parse(t);
    expect(f.chunks).toHaveLength(1);
    expect(f.segments[0]).toEqual({
      kind: 'context',
      startLine: 0,
      text: 'Title\n=======\n\n|||||||\n>>>>>>> quoted\n',
    });
    expect(renderConflicts(f)).toBe(t);
  });

  it('reads nested virtual-base markers (size 9) in a diff3 base as content', () => {
    const t = [
      '1',
      '<<<<<<< HEAD',
      'BA',
      '||||||| merged common ancestors',
      '<<<<<<<<< Temporary merge branch 1',
      'A',
      '||||||||| ea2070f',
      '2',
      '=========',
      'B',
      '>>>>>>>>> Temporary merge branch 2',
      '=======',
      'AB',
      '>>>>>>> A1',
      '3',
      '',
    ].join('\n');
    const c = only(parse(t, 'diff3'));
    expect(c.base).toBe(
      '<<<<<<<<< Temporary merge branch 1\nA\n||||||||| ea2070f\n2\n=========\nB\n>>>>>>>>> Temporary merge branch 2\n',
    );
    expect(c.labels.base).toBe('merged common ancestors');
    expect(c.theirs).toBe('AB\n');
  });

  it('honours a custom marker size and ignores default-size runs then', () => {
    const t = region({ ours: ['<<<<<<< x', '======='], theirs: ['>>>>>>> y'], size: 11 });
    const c = only(parse(t, undefined, { markerSize: 11 }));
    expect(c.ours).toBe('<<<<<<< x\n=======\n');
    expect(c.theirs).toBe('>>>>>>> y\n');
    expect(parse(t, undefined, { markerSize: 11 }).markerSize).toBe(11);
    // With the default size the 11-character markers are content but the inner ones are not.
    const wrong = only(parse(t));
    expect(wrong.labels).toEqual({ ours: 'x', theirs: 'y' });
    expect(wrong.theirs).toBe('===========\n');
    expect(
      only(parse(region({ ours: ['a'], theirs: ['b'], size: 1 }), 'merge', { markerSize: 1 })).ours,
    ).toBe('a\n');
  });

  it('rejects invalid marker sizes', () => {
    for (const markerSize of [0, -1, 1.5, 65, Number.NaN, Number.POSITIVE_INFINITY]) {
      const e = unwrapErr(parseConflicts('x', undefined, { markerSize }));
      expect(e.code).toBe('InvalidArgument');
      expect(e.message.key).toBe('conflicts.parse.markerSize');
    }
    expect(parse('x', undefined, { markerSize: 64 }).markerSize).toBe(64);
  });
});

describe('parseConflicts: line endings and edge bytes', () => {
  it('keeps CRLF in sides and markers but not in labels', () => {
    const t =
      'a\r\n' +
      region({
        ours: ['B'],
        base: ['b'],
        theirs: ['C'],
        eol: '\r\n',
        oursLabel: 'mine',
        baseLabel: 'orig',
        theirsLabel: 'yours',
      });
    const f = parse(t);
    expect(f.eol).toBe('crlf');
    const c = only(f);
    expect(c.labels).toEqual({ ours: 'mine', base: 'orig', theirs: 'yours' });
    expect(c.ours).toBe('B\r\n');
    expect(c.markers.separator).toBe('=======\r\n');
    expect(c.markers.close).toBe('>>>>>>> yours\r\n');
    expect(renderConflicts(f)).toBe(t);
  });

  it('recognises bare CRLF markers', () => {
    const c = only(parse('<<<<<<<\r\na\r\n=======\r\nb\r\n>>>>>>>\r\n'));
    expect(c.labels).toEqual({});
    expect(c.ours).toBe('a\r\n');
  });

  it('handles mixed line endings and reports them', () => {
    const t = 'lf\n' + region({ ours: ['o'], theirs: ['t'], eol: '\r\n' });
    const f = parse(t);
    expect(f.eol).toBe('mixed');
    expect(renderConflicts(f)).toBe(t);
  });

  it('keeps a lone CR inside a line as content', () => {
    const t = '<<<<<<< a\rb\nx\r\n=======\ny\n>>>>>>> t\n';
    const c = only(parse(t));
    expect(c.labels.ours).toBe('a\rb');
    expect(c.ours).toBe('x\r\n');
  });

  it('accepts a close marker on the last line without a line ending', () => {
    const t = 'a\n<<<<<<< HEAD\nB\n=======\nC\n>>>>>>> theirs';
    const c = only(parse(t));
    expect(c.markers.close).toBe('>>>>>>> theirs');
    expect(c.labels.theirs).toBe('theirs');
    expect(c.endLine).toBe(6);
    expect(renderConflicts(parse(t))).toBe(t);
  });

  it('keeps context without a final newline after the last region', () => {
    const t = region({ ours: ['o'], theirs: ['t'] }) + 'tail';
    const f = parse(t);
    expect(f.segments.at(-1)).toEqual({ kind: 'context', startLine: 5, text: 'tail' });
  });

  it('keeps unicode, BOM and NUL content intact', () => {
    const t = '﻿前\n' + region({ ours: ['🙂 ours', '\u0000nul'], theirs: ['é theirs'] }) + 'ñ\n';
    const f = parse(t);
    expect(only(f).ours).toBe('🙂 ours\n\u0000nul\n');
    expect(renderConflicts(f)).toBe(t);
  });

  it('keeps a BOM before an open marker as content (the marker is then not recognised)', () => {
    expect(parse('﻿<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n').chunks).toEqual([]);
  });
});

describe('parseConflicts: malformed regions', () => {
  const cases: readonly (readonly [
    string,
    string,
    string,
    Readonly<Record<string, number | string>>,
  ])[] = [
    ['EOF in ours', 'x\n<<<<<<< HEAD\na\n', 'conflicts.parse.unterminated', { start: 2 }],
    ['EOF in base', '<<<<<<< HEAD\na\n|||||||\nb\n', 'conflicts.parse.unterminated', { start: 1 }],
    ['EOF in theirs', '<<<<<<< HEAD\na\n=======\nb', 'conflicts.parse.unterminated', { start: 1 }],
    [
      'nested open in ours',
      '<<<<<<< a\n<<<<<<< b\n',
      'conflicts.parse.unexpectedMarker',
      { marker: 'open', line: 2, start: 1 },
    ],
    [
      'nested open in base',
      '<<<<<<< a\n|||||||\n<<<<<<< b\n',
      'conflicts.parse.unexpectedMarker',
      { marker: 'open', line: 3, start: 1 },
    ],
    [
      'nested open in theirs',
      '<<<<<<< a\n=======\n<<<<<<< b\n',
      'conflicts.parse.unexpectedMarker',
      { marker: 'open', line: 3, start: 1 },
    ],
    [
      'close in ours',
      'c\nc\n<<<<<<< a\nx\n>>>>>>> b\n',
      'conflicts.parse.unexpectedMarker',
      { marker: 'close', line: 5, start: 3 },
    ],
    [
      'close in base',
      '<<<<<<< a\n|||||||\n>>>>>>> b\n',
      'conflicts.parse.unexpectedMarker',
      { marker: 'close', line: 3, start: 1 },
    ],
  ];
  it.each(cases)('%s', (_name, t, key, params) => {
    const e = unwrapErr(parseConflicts(t));
    expect(e.code).toBe('ParseError');
    expect(e.message.key).toBe(key);
    expect(e.message.params).toEqual(params);
    expect(e.details).toEqual(params);
  });

  it('reads a second base marker inside the base, and base/separator lines in theirs, as content', () => {
    const c = only(
      parse('<<<<<<< a\no\n|||||||\nb\n||||||| again\n=======\nt\n=======\n||||||| x\n>>>>>>> z\n'),
    );
    expect(c.base).toBe('b\n||||||| again\n');
    expect(c.theirs).toBe('t\n=======\n||||||| x\n');
  });

  it('takes the first separator in ours (an ours line equal to the separator is ambiguous)', () => {
    const c = only(parse('<<<<<<< a\n=======\nreal ours?\n=======\nt\n>>>>>>> z\n'));
    expect(c.ours).toBe('');
    expect(c.theirs).toBe('real ours?\n=======\nt\n');
  });

  it('never puts file content into error messages or details', () => {
    const secretLine = 'token=ghp_FAKEFAKEFAKEFAKE';
    const e = unwrapErr(parseConflicts(`<<<<<<< ${secretLine}\n${secretLine}\n`));
    expect(JSON.stringify(e)).not.toContain('ghp_');
  });
});

describe('parseConflicts: size', () => {
  it('parses a large file with many regions in linear time', () => {
    const parts: string[] = [];
    for (let i = 0; i < 20_000; i++) {
      parts.push(
        `context ${String(i)}\n`,
        region({ ours: [`o${String(i)}`, 'x'], base: ['b'], theirs: [`t${String(i)}`] }),
      );
    }
    const t = parts.join('');
    const started = performance.now();
    const f = parse(t, 'diff3');
    expect(performance.now() - started).toBeLessThan(5_000);
    expect(f.chunks).toHaveLength(20_000);
    expect(f.chunks[19_999]?.startLine).toBe(19_999 * 9 + 1);
    expect(renderConflicts(f)).toBe(t);
  });

  it('parses a single very long line', () => {
    const long = 'x'.repeat(2_000_000);
    const c = only(parse(region({ ours: [long], theirs: ['y'] })));
    expect(c.ours.length).toBe(2_000_001);
  });
});
