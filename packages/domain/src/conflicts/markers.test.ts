import { describe, expect, it } from 'vitest';

import { region } from './__fixtures__/build.js';
import { lineSpans, matchMarker } from './markers.js';

import { hasMarkers } from './index.js';

describe('hasMarkers', () => {
  it('finds open and close markers git leaves behind', () => {
    expect(hasMarkers(region({ ours: ['a'], theirs: ['b'] }))).toBe(true);
    expect(hasMarkers('x\n<<<<<<< HEAD\n')).toBe(true);
    expect(hasMarkers('x\n>>>>>>> feature')).toBe(true);
    expect(hasMarkers('<<<<<<<\r\n')).toBe(true);
    expect(hasMarkers('>>>>>>>')).toBe(true);
  });

  it('ignores separators, base markers, other lengths and look-alikes', () => {
    for (const t of [
      '',
      'plain\n',
      'Title\n=======\n',
      '|||||||\n',
      '<<<<<<<< eight\n',
      '<<<<<< six\n',
      '<<<<<<<x\n',
      ' <<<<<<< indented\n',
      '<<<<<<<\tHEAD\n',
      'a <<<<<<< b\n',
    ]) {
      expect(hasMarkers(t), JSON.stringify(t)).toBe(false);
    }
  });

  it('uses the given marker size', () => {
    expect(hasMarkers('<<<<<<<<< nested\n', 9)).toBe(true);
    expect(hasMarkers('<<<<<<< HEAD\n', 9)).toBe(false);
    expect(hasMarkers('<< x\n', 2)).toBe(true);
  });

  it('falls back to the default size for an invalid size', () => {
    for (const size of [0, -3, 2.5, Number.NaN, 65]) {
      expect(hasMarkers('<<<<<<< HEAD\n', size)).toBe(true);
      expect(hasMarkers('<< x\n', size)).toBe(false);
    }
  });
});

describe('lineSpans', () => {
  it('splits on LF, keeps CR in the line ending, and yields a last line without LF', () => {
    const t = 'a\r\nb\n\nc\rd';
    expect(
      [...lineSpans(t)].map((s) => [t.slice(s.start, s.contentEnd), t.slice(s.start, s.end)]),
    ).toEqual([
      ['a', 'a\r\n'],
      ['b', 'b\n'],
      ['', '\n'],
      ['c\rd', 'c\rd'],
    ]);
    expect([...lineSpans('')]).toEqual([]);
    expect([...lineSpans('\r\n')]).toEqual([{ start: 0, contentEnd: 0, end: 2 }]);
  });
});

describe('matchMarker', () => {
  const m = (line: string, size = 7) => matchMarker(line, 0, line.length, size);
  it('classifies the four markers with and without labels', () => {
    expect(m('<<<<<<< HEAD')).toEqual({ kind: 'open', label: 'HEAD' });
    expect(m('|||||||')).toEqual({ kind: 'base' });
    expect(m('=======')).toEqual({ kind: 'separator' });
    expect(m('>>>>>>> a b')).toEqual({ kind: 'close', label: 'a b' });
    expect(m('|||||||\tx')).toEqual({ kind: 'base', label: 'x' });
  });
  it('rejects other characters, short lines and broken runs', () => {
    expect(m('+++++++')).toBeUndefined();
    expect(m('<<<')).toBeUndefined();
    expect(m('<<<=<<< x')).toBeUndefined();
    expect(m('>>>>>>>\tx')).toBeUndefined();
  });
});
