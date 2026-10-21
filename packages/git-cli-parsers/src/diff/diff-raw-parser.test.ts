import { describe, expect, it } from 'vitest';

import { bytes, expectParseError, nulTerminated, unwrap } from '../__fixtures__/bytes.js';

import { DiffRawParser } from './diff-raw-parser.js';

const parse = (input: Uint8Array) => new DiffRawParser().parseAll(input);
const raw = (mOld: string, mNew: string, status: string) =>
  `:${mOld} ${mNew} 1234567 89abcde ${status}`;

describe('DiffRawParser', () => {
  it('returns nothing for empty output', () => {
    expect(unwrap(parse(new Uint8Array(0)))).toEqual([]);
  });

  it('combines raw entries with numstat counts', () => {
    const input = nulTerminated(
      raw('100644', '100644', 'M'),
      'src/file name.txt',
      raw('000000', '100755', 'A'),
      'new.sh',
      raw('100644', '000000', 'D'),
      'gone.txt',
      '3\t1\tsrc/file name.txt',
      '10\t0\tnew.sh',
      '0\t4\tgone.txt',
    );
    expect(unwrap(parse(input))).toEqual([
      {
        path: 'src/file name.txt',
        status: 'M',
        additions: 3,
        deletions: 1,
        binary: false,
        modeOld: '100644',
        modeNew: '100644',
      },
      {
        path: 'new.sh',
        status: 'A',
        additions: 10,
        deletions: 0,
        binary: false,
        modeNew: '100755',
      },
      {
        path: 'gone.txt',
        status: 'D',
        additions: 0,
        deletions: 4,
        binary: false,
        modeOld: '100644',
      },
    ]);
  });

  it('parses renames and copies with similarity and numstat path pairs', () => {
    const input = nulTerminated(
      raw('100644', '100644', 'R087'),
      'old.txt',
      'new.txt',
      raw('100644', '100644', 'C100'),
      'src.txt',
      'copy.txt',
      '2\t1\t',
      'old.txt',
      'new.txt',
      '0\t0\t',
      'src.txt',
      'copy.txt',
    );
    expect(unwrap(parse(input))).toEqual([
      {
        path: 'new.txt',
        origPath: 'old.txt',
        status: 'R',
        similarity: 87,
        additions: 2,
        deletions: 1,
        binary: false,
        modeOld: '100644',
        modeNew: '100644',
      },
      {
        path: 'copy.txt',
        origPath: 'src.txt',
        status: 'C',
        similarity: 100,
        additions: 0,
        deletions: 0,
        binary: false,
        modeOld: '100644',
        modeNew: '100644',
      },
    ]);
  });

  it('marks binary files from "-" counts', () => {
    const [f] = unwrap(
      parse(nulTerminated(raw('100644', '100644', 'M'), 'img.png', '-\t-\timg.png')),
    );
    expect(f).toEqual({
      path: 'img.png',
      status: 'M',
      binary: true,
      modeOld: '100644',
      modeNew: '100644',
    });
  });

  it('flags submodules, type changes, unmerged entries and dissimilarity scores', () => {
    const r = unwrap(
      parse(
        nulTerminated(
          raw('160000', '160000', 'M'),
          'vendor/lib',
          raw('100644', '120000', 'T'),
          'link',
          raw('000000', '000000', 'U'),
          'conflict.txt',
          raw('100644', '100644', 'M070'),
          'rewritten.txt',
          '1\t1\tvendor/lib',
          '1\t1\tlink',
          '0\t0\tconflict.txt',
          '9\t7\trewritten.txt',
        ),
      ),
    );
    expect(r.map((f) => [f.path, f.status, f.submodule, f.similarity, f.modeOld])).toEqual([
      ['vendor/lib', 'M', true, undefined, '160000'],
      ['link', 'T', undefined, undefined, '100644'],
      ['conflict.txt', 'U', undefined, undefined, undefined],
      ['rewritten.txt', 'M', undefined, undefined, '100644'],
    ]);
  });

  it('keeps raw paths with LF, TAB and unicode (-z output is never quoted)', () => {
    const names = ['a\nb', 'tab\tname', '日本語 ファイル'];
    const input = nulTerminated(
      ...names.flatMap((n) => [raw('100644', '100644', 'M'), n]),
      ...names.map((n) => `1\t1\t${n}`),
    );
    expect(unwrap(parse(input)).map((f) => [f.path, f.additions])).toEqual(
      names.map((n) => [n, 1]),
    );
  });

  it('pairs numstat entries with raw entries by position, so a path may occur twice', () => {
    // `git diff --raw -z --numstat` in a worktree with a conflicted file (git 2.43).
    const input = nulTerminated(
      ':000000 100644 0000000 0000000 U',
      'conflict.txt',
      ':100644 100644 28cc148 0000000 M',
      'conflict.txt',
      '0\t0\tconflict.txt',
      '4\t0\tconflict.txt',
    );
    expect(unwrap(parse(input)).map((f) => [f.status, f.additions, f.deletions])).toEqual([
      ['U', 0, 0],
      ['M', 4, 0],
    ]);
  });

  it('accepts sha256 ids and output without numstat', () => {
    const r = unwrap(
      parse(nulTerminated(`:100644 100644 ${'a'.repeat(64)} ${'b'.repeat(64)} M`, 'x')),
    );
    expect(r).toEqual([
      { path: 'x', status: 'M', binary: false, modeOld: '100644', modeNew: '100644' },
    ]);
  });

  it.each<[string, Uint8Array, RegExp]>([
    [
      'combined diff headers',
      nulTerminated('::100644 100644 100644 1234567 1234567 89abcde MM', 'x'),
      /combined/,
    ],
    ['a malformed raw header', nulTerminated(':100644 100644 zz 89abcde M', 'x'), /malformed raw/],
    ['an unknown status letter', nulTerminated(raw('100644', '100644', 'Q'), 'x'), /malformed raw/],
    ['a raw entry without a path', nulTerminated(raw('100644', '100644', 'M')), /missing path/],
    [
      'a rename without its target',
      nulTerminated(raw('100644', '100644', 'R100'), 'old'),
      /missing path/,
    ],
    ['an invalid path', nulTerminated(raw('100644', '100644', 'M'), '../x'), /path/],
    ['an invalid rename target', nulTerminated(raw('100644', '100644', 'R100'), 'a', '/b'), /path/],
    [
      'a malformed numstat entry',
      nulTerminated(raw('100644', '100644', 'M'), 'x', 'one\ttwo\tx'),
      /numstat/,
    ],
    [
      'a numstat entry without tabs',
      nulTerminated(raw('100644', '100644', 'M'), 'x', 'garbage'),
      /numstat/,
    ],
    [
      'a numstat rename without paths',
      nulTerminated(raw('100644', '100644', 'M'), 'x', '1\t1\t'),
      /missing path/,
    ],
    [
      'a numstat path that differs from its raw entry',
      nulTerminated(raw('100644', '100644', 'M'), 'x', '1\t1\ty'),
      /does not match/,
    ],
    [
      'fewer numstat entries than raw entries',
      nulTerminated(
        raw('100644', '100644', 'M'),
        'x',
        raw('100644', '100644', 'M'),
        'y',
        '1\t1\tx',
      ),
      /numstat count 1 differs from raw count 2/,
    ],
    [
      'more numstat entries than raw entries',
      nulTerminated(raw('100644', '100644', 'M'), 'x', '1\t1\tx', '2\t2\tx'),
      /numstat count 2 differs from raw count 1/,
    ],
    [
      'an invalid numstat path',
      nulTerminated(raw('100644', '100644', 'M'), 'x', bytes('1\t1\t/abs')),
      /path/,
    ],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(parse(input), reason);
  });
});
