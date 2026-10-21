import { describe, expect, it } from 'vitest';

import type { FileDiff } from '@git-averse/domain';

import {
  bytes,
  expectParseError,
  feedChunks,
  oneByteChunks,
  unwrap,
  utf8,
} from '../__fixtures__/bytes.js';

import { UnifiedDiffParser } from './unified-diff-parser.js';

const parse = (text: string | Uint8Array, maxBytesPerFile?: number): FileDiff[] =>
  unwrap(
    new UnifiedDiffParser(maxBytesPerFile === undefined ? {} : { maxBytesPerFile }).parseAll(
      typeof text === 'string' ? utf8(text) : text,
    ),
  );
const fail = (text: string, reason: RegExp) =>
  expectParseError(new UnifiedDiffParser().parseAll(utf8(text)), reason);

const modified = [
  'diff --git a/file.txt b/file.txt',
  'index 1234567..89abcde 100644',
  '--- a/file.txt',
  '+++ b/file.txt',
  '@@ -1,3 +1,3 @@ function f() {',
  ' one',
  '-two',
  '+TWO',
  ' three',
  '',
].join('\n');

describe('UnifiedDiffParser', () => {
  it('returns nothing for empty output', () => {
    expect(parse('')).toEqual([]);
  });

  it('parses a modified file with line numbers and the section heading', () => {
    expect(parse(modified)).toEqual([
      {
        path: 'file.txt',
        status: 'M',
        additions: 1,
        deletions: 1,
        binary: false,
        modeOld: '100644',
        modeNew: '100644',
        hunks: [
          {
            header: {
              oldStart: 1,
              oldLines: 3,
              newStart: 1,
              newLines: 3,
              section: 'function f() {',
            },
            lines: [
              { kind: 'context', text: 'one', oldNo: 1, newNo: 1 },
              { kind: 'del', text: 'two', oldNo: 2 },
              { kind: 'add', text: 'TWO', newNo: 2 },
              { kind: 'context', text: 'three', oldNo: 3, newNo: 3 },
            ],
          },
        ],
        eol: 'lf',
        truncated: false,
        noNewlineAtEof: { old: false, new: false },
      },
    ]);
  });

  it('parses several hunks and omitted counts (single-line ranges)', () => {
    const [f] = parse(
      [
        'diff --git a/x b/x',
        '--- a/x',
        '+++ b/x',
        '@@ -1 +1 @@',
        '-a',
        '+b',
        '@@ -10,2 +10,3 @@',
        ' c',
        '+d',
        ' e',
        '',
      ].join('\n'),
    );
    expect(f?.hunks.map((h) => h.header)).toEqual([
      { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
      { oldStart: 10, oldLines: 2, newStart: 10, newLines: 3 },
    ]);
    expect(f?.hunks[1]?.lines.map((l) => [l.kind, l.oldNo, l.newNo])).toEqual([
      ['context', 10, 10],
      ['add', undefined, 11],
      ['context', 11, 12],
    ]);
  });

  it('parses new and deleted files', () => {
    const files = parse(
      [
        'diff --git a/new.txt b/new.txt',
        'new file mode 100755',
        'index 0000000..1111111',
        '--- /dev/null',
        '+++ b/new.txt',
        '@@ -0,0 +1,2 @@',
        '+a',
        '+b',
        'diff --git a/old.txt b/old.txt',
        'deleted file mode 100644',
        'index 1111111..0000000',
        '--- a/old.txt',
        '+++ /dev/null',
        '@@ -1 +0,0 @@',
        '-a',
        '',
      ].join('\n'),
    );
    expect(
      files.map((f) => [f.status, f.path, f.modeOld, f.modeNew, f.additions, f.deletions]),
    ).toEqual([
      ['A', 'new.txt', undefined, '100755', 2, 0],
      ['D', 'old.txt', '100644', undefined, 0, 1],
    ]);
  });

  it('parses empty new and deleted files (no hunks)', () => {
    const files = parse(
      [
        'diff --git a/empty b/empty',
        'new file mode 100644',
        'index 0000000..e69de29',
        'diff --git a/gone b/gone',
        'deleted file mode 100644',
        'index e69de29..0000000',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.status, f.path, f.hunks.length])).toEqual([
      ['A', 'empty', 0],
      ['D', 'gone', 0],
    ]);
  });

  it('parses a pure rename, a rename with changes and a copy', () => {
    const files = parse(
      [
        'diff --git a/old name.txt b/new name.txt',
        'similarity index 100%',
        'rename from old name.txt',
        'rename to new name.txt',
        'diff --git a/a.txt b/b.txt',
        'similarity index 87%',
        'rename from a.txt',
        'rename to b.txt',
        'index 1111111..2222222 100644',
        '--- a/a.txt',
        '+++ b/b.txt',
        '@@ -1 +1 @@',
        '-x',
        '+y',
        'diff --git a/src.txt b/copy.txt',
        'similarity index 95%',
        'copy from src.txt',
        'copy to copy.txt',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.status, f.origPath, f.path, f.similarity])).toEqual([
      ['R', 'old name.txt', 'new name.txt', 100],
      ['R', 'a.txt', 'b.txt', 87],
      ['C', 'src.txt', 'copy.txt', 95],
    ]);
  });

  it('ignores dissimilarity (break rewrites) but keeps the change', () => {
    const [f] = parse(
      [
        'diff --git a/x b/x',
        'dissimilarity index 80%',
        'index 1..2 100644',
        '--- a/x',
        '+++ b/x',
        '@@ -1 +1 @@',
        '-a',
        '+b',
        '',
      ].join('\n'),
    );
    expect(f?.status).toBe('M');
    expect(f?.similarity).toBeUndefined();
  });

  it('parses mode changes and file type changes', () => {
    const files = parse(
      [
        'diff --git a/run.sh b/run.sh',
        'old mode 100644',
        'new mode 100755',
        'diff --git a/link b/link',
        'old mode 100644',
        'new mode 120000',
        'index 1111111..2222222',
        '--- a/link',
        '+++ b/link',
        '@@ -1 +1 @@',
        '-file content',
        '+target',
        '\\ No newline at end of file',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.status, f.modeOld, f.modeNew])).toEqual([
      ['M', '100644', '100755'],
      ['T', '100644', '120000'],
    ]);
  });

  it('handles "\\ No newline at end of file" on the old, new and both sides', () => {
    const files = parse(
      [
        'diff --git a/old b/old',
        '--- a/old',
        '+++ b/old',
        '@@ -1 +1 @@',
        '-a',
        '\\ No newline at end of file',
        '+a',
        'diff --git a/new b/new',
        '--- a/new',
        '+++ b/new',
        '@@ -1 +1 @@',
        '-a',
        '+a',
        '\\ No newline at end of file',
        'diff --git a/both b/both',
        '--- a/both',
        '+++ b/both',
        '@@ -1,2 +1,2 @@',
        ' x',
        '-a',
        '\\ No newline at end of file',
        '+b',
        '\\ No newline at end of file',
        'diff --git a/ctx b/ctx',
        '--- a/ctx',
        '+++ b/ctx',
        '@@ -1,2 +1,2 @@',
        '-x',
        '+y',
        ' last',
        '\\ No newline at end of file',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.path, f.noNewlineAtEof])).toEqual([
      ['old', { old: true, new: false }],
      ['new', { old: false, new: true }],
      ['both', { old: true, new: true }],
      ['ctx', { old: true, new: true }],
    ]);
    expect(files[0]?.hunks[0]?.lines.map((l) => l.noNewline)).toEqual([true, undefined]);
    expect(files[2]?.hunks[0]?.lines.map((l) => l.noNewline)).toEqual([undefined, true, true]);
    expect(files[3]?.hunks[0]?.lines[2]).toEqual({
      kind: 'context',
      text: 'last',
      oldNo: 2,
      newNo: 2,
      noNewline: true,
    });
  });

  it('keeps CR of CRLF lines in text and summarises eol', () => {
    const files = parse(
      bytes(
        'diff --git a/w b/w\n--- a/w\n+++ b/w\n@@ -1,2 +1,2 @@\n one\r\n-two\r\n+TWO\r\n',
        'diff --git a/m b/m\n--- a/m\n+++ b/m\n@@ -1,2 +1,2 @@\n one\r\n-two\n+TWO\n',
        'diff --git a/u b/u\n--- a/u\n+++ b/u\n@@ -1 +1 @@\n-a\n+b\r\n\\ No newline at end of file\n',
      ),
    );
    expect(files.map((f) => f.eol)).toEqual(['crlf', 'mixed', 'lf']);
    expect(files[0]?.hunks[0]?.lines.map((l) => l.text)).toEqual(['one\r', 'two\r', 'TWO\r']);
    // A CR right before "\ No newline" is content, not a line ending.
    expect(files[2]?.hunks[0]?.lines[1]?.text).toBe('b\r');
  });

  it('parses binary files (both forms) without hunks', () => {
    const files = parse(
      [
        'diff --git a/img.png b/img.png',
        'index 1111111..2222222 100644',
        'Binary files a/img.png and b/img.png differ',
        'diff --git a/data.bin b/data.bin',
        'new file mode 100644',
        'index 0000000..3333333',
        'GIT binary patch',
        'literal 12',
        'zcmZ?wbhEHbjOBY$',
        '',
        'literal 0',
        'HcmV?d00001',
        '',
        'diff --git a/after.txt b/after.txt',
        '--- a/after.txt',
        '+++ b/after.txt',
        '@@ -1 +1 @@',
        '-a',
        '+b',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.path, f.status, f.binary, f.hunks.length, f.additions])).toEqual([
      ['img.png', 'M', true, 0, undefined],
      ['data.bin', 'A', true, 0, undefined],
      ['after.txt', 'M', false, 1, 1],
    ]);
  });

  it('reports "* Unmerged path" lines (diff --cached during a conflict) as U entries', () => {
    const files = parse(
      [
        'diff --git a/before.txt b/before.txt',
        '--- a/before.txt',
        '+++ b/before.txt',
        '@@ -1 +1 @@',
        '-a',
        '+b',
        '* Unmerged path conflict file.txt',
        '* Unmerged path 日本語/衝突.md',
        'diff --git a/after.txt b/after.txt',
        'old mode 100644',
        'new mode 100755',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.path, f.status, f.hunks.length])).toEqual([
      ['before.txt', 'M', 1],
      ['conflict file.txt', 'U', 0],
      ['日本語/衝突.md', 'U', 0],
      ['after.txt', 'M', 0],
    ]);
    expect(files[1]).toEqual({
      path: 'conflict file.txt',
      status: 'U',
      binary: false,
      hunks: [],
      eol: 'lf',
      truncated: false,
      noNewlineAtEof: { old: false, new: false },
    });
    // Alone, and as the whole output.
    expect(parse('* Unmerged path x\n').map((f) => f.status)).toEqual(['U']);
  });

  it('parses submodule entries', () => {
    const [f] = parse(
      [
        'diff --git a/vendor/lib b/vendor/lib',
        'index 1111111..2222222 160000',
        '--- a/vendor/lib',
        '+++ b/vendor/lib',
        '@@ -1 +1 @@',
        '-Subproject commit 1111111111111111111111111111111111111111',
        '+Subproject commit 2222222222222222222222222222222222222222',
        '',
      ].join('\n'),
    );
    expect(f).toMatchObject({
      path: 'vendor/lib',
      status: 'M',
      submodule: true,
      modeOld: '160000',
    });
  });

  it('decodes C-quoted names, names with spaces (trailing TAB) and unicode', () => {
    const files = parse(
      [
        'diff --git "a/tab\\there" "b/tab\\there"',
        'new file mode 100644',
        'index 0000000..1111111',
        '--- /dev/null',
        '+++ "b/tab\\there"',
        '@@ -0,0 +1 @@',
        '+x',
        'diff --git a/with space.txt b/with space.txt',
        '--- a/with space.txt\t',
        '+++ b/with space.txt\t',
        '@@ -1 +1 @@',
        '-x',
        '+y',
        'diff --git a/日本語.md b/日本語.md',
        'old mode 100644',
        'new mode 100755',
        'diff --git "a/caf\\303\\251" "b/new\\nline"',
        'similarity index 100%',
        'rename from "caf\\303\\251"',
        'rename to "new\\nline"',
        'diff --git a/plain "b/quo\\"te"',
        'similarity index 100%',
        'rename from plain',
        'rename to "quo\\"te"',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => [f.path, f.origPath])).toEqual([
      ['tab\there', undefined],
      ['with space.txt', undefined],
      ['日本語.md', undefined],
      ['new\nline', 'café'],
      ['quo"te', 'plain'],
    ]);
  });

  it('takes names from the diff --git line when no other header has them', () => {
    const files = parse(
      [
        'diff --git a/a b/a b/a b/a',
        'old mode 100644',
        'new mode 100755',
        'diff --git "a/x y" "b/x y"',
        'old mode 100644',
        'new mode 100755',
        'diff --git a/p "b/q\\tr"',
        'old mode 100644',
        'new mode 100755',
        'diff --git a/left b/right',
        'old mode 100644',
        'new mode 100755',
        '',
      ].join('\n'),
    );
    expect(files.map((f) => f.path)).toEqual(['a b/a', 'x y', 'q\tr', 'right']);
    // One usable side is enough.
    expect(parse('diff --git "a/x" y\nold mode 100644\nnew mode 100755\n')[0]?.path).toBe('x');
  });

  it('fails when no name can be determined', () => {
    fail('diff --git a/x b/y b/z\nold mode 100644\nnew mode 100755\n', /file name/);
    fail('diff --git x y\nold mode 100644\nnew mode 100755\n', /file name/);
    fail('diff --git "a/x\nold mode 100644\nnew mode 100755\n', /file name/);
    fail('diff --git a/x "c/y"\nold mode 100644\nnew mode 100755\n', /file name/);
  });

  it('accepts output without a final newline', () => {
    expect(parse(modified.slice(0, -1))[0]?.hunks[0]?.lines).toHaveLength(4);
  });

  it('treats an empty line inside a hunk as an empty context line', () => {
    const [f] = parse('diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n\n-a\n+b\n');
    expect(f?.hunks[0]?.lines[0]).toEqual({ kind: 'context', text: '', oldNo: 1, newNo: 1 });
  });

  it('keeps lines that look like headers inside hunks', () => {
    const [f] = parse(
      'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-diff --git a/y b/y\n+--- a/z\n @@ -1 +1 @@\n',
    );
    expect(f?.hunks[0]?.lines.map((l) => l.text)).toEqual([
      'diff --git a/y b/y',
      '--- a/z',
      '@@ -1 +1 @@',
    ]);
  });

  it('truncates a file beyond maxBytesPerFile but keeps counting', () => {
    const text = [
      'diff --git a/big b/big',
      '--- a/big',
      '+++ b/big',
      '@@ -1,2 +1,2 @@',
      '-aaaa',
      '+bbbb',
      ' cccc',
      '@@ -10,1 +10,2 @@',
      ' dddd',
      '+eeee',
      '\\ No newline at end of file',
      'diff --git a/small b/small',
      '--- a/small',
      '+++ b/small',
      '@@ -1 +1 @@',
      '-x',
      '+y',
      '',
    ].join('\n');
    const [big, small] = parse(text, 20);
    expect(big?.truncated).toBe(true);
    expect(big?.hunks.map((h) => h.lines.length)).toEqual([3]);
    expect([big?.additions, big?.deletions]).toEqual([2, 1]);
    expect(big?.noNewlineAtEof).toEqual({ old: false, new: false });
    expect(small?.truncated).toBe(false);
    expect(small?.hunks).toHaveLength(1);
    const [none] = parse(text, 0);
    expect(none?.hunks).toEqual([]);
    expect(none?.truncated).toBe(true);
  });

  it('is chunk-invariant, including splits inside UTF-8 and CRLF', () => {
    const input = bytes(
      modified,
      'diff --git a/ü b/ü\n--- a/ü\n+++ b/ü\n@@ -1 +1 @@\n-é\r\n+😀\r\n',
    );
    expect(unwrap(feedChunks(new UnifiedDiffParser(), oneByteChunks(input)))).toEqual(parse(input));
  });

  it('emits each file when the next one starts', () => {
    const p = new UnifiedDiffParser();
    expect(p.push(utf8(modified))).toEqual([]);
    expect(p.push(utf8('diff --git a/y b/y\n')).map((f) => f.path)).toEqual(['file.txt']);
    expect(unwrap(p.end()).map((f) => f.path)).toEqual(['y']);
  });

  describe('failures', () => {
    it.each<[string, string, RegExp]>([
      ['text before the first file', 'hello\n', /before the first/],
      ['combined diffs', 'diff --cc file\n', /combined/],
      ['combined diffs (long form)', 'diff --combined file\n', /combined/],
      [
        'an unknown extended header',
        'diff --git a/x b/x\nweird header\n',
        /unknown extended header weird/,
      ],
      [
        'an unknown one-word header',
        'diff --git a/x b/x\nweird\n',
        /unknown extended header weird/,
      ],
      [
        'a malformed hunk header',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -a +b @@\n',
        /hunk header/,
      ],
      ['a malformed similarity line', 'diff --git a/x b/y\nsimilarity index lots\n', /similarity/],
      ['a malformed index line', 'diff --git a/x b/x\nindex xyz\n', /index line/],
      ['an invalid mode', 'diff --git a/x b/x\nold mode 1234\n', /mode/],
      [
        'a short hunk',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\nzz\n',
        /shorter/,
      ],
      [
        'a hunk cut at end',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n',
        /ends inside a hunk/,
      ],
      [
        'too many deletions',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n-a\n-b\n',
        /exceeds/,
      ],
      [
        'too many additions',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n+a\n+b\n',
        /exceeds/,
      ],
      [
        'a line between hunks',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\nstray\n',
        /between hunks/,
      ],
      [
        'a lone no-newline marker',
        'diff --git a/x b/x\n\\ No newline at end of file\n',
        /without a preceding line/,
      ],
      [
        'a duplicate no-newline marker',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n\\ No newline at end of file\n+b\n',
        /duplicate/,
      ],
      ['an invalid path', 'diff --git a/../x b/../x\n--- a/../x\n+++ b/../x\n', /path/],
      ['an invalid unmerged path', '* Unmerged path /abs\n', /path/],
      [
        'an unmerged line inside a hunk',
        'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n* Unmerged path y\n',
        /ends inside a hunk/,
      ],
      ['an invalid rename source', 'diff --git a/x b/y\nrename from /abs\nrename to y\n', /path/],
    ])('rejects %s', (_what, text, reason) => {
      fail(text, reason);
    });

    it('rejects a malformed last line without a newline', () => {
      fail('diff --git a/x b/x\nbogus', /unknown extended header/);
    });

    it('reports the line number of the failure', () => {
      const d = expectParseError(
        new UnifiedDiffParser().parseAll(utf8('diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ bad\n')),
      );
      expect(d['record']).toBe(3);
    });
  });

  it('rejects a negative byte cap (programmer error)', () => {
    expect(() => new UnifiedDiffParser({ maxBytesPerFile: -1 })).toThrow(/maxBytesPerFile/);
  });
});
