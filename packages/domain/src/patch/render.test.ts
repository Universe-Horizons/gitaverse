import { describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, type FileDiff } from '../index.js';

import { needsQuoting, quoteName, lineName } from './quote.js';
import { renderFileDiff, renderHunkHeader } from './render.js';

const lines = (...ls: string[]): string => ls.map((l) => `${l}\n`).join('');

function file(over: Partial<FileDiff>): FileDiff {
  return {
    path: unsafeRepoRelativePath('f.txt'),
    status: 'M',
    binary: false,
    truncated: false,
    hunks: [],
    eol: 'lf',
    noNewlineAtEof: { old: false, new: false },
    ...over,
  };
}

const oneHunk: FileDiff['hunks'] = [
  {
    header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
    lines: [
      { kind: 'del', text: 'a', oldNo: 1 },
      { kind: 'add', text: 'b', newNo: 1 },
    ],
  },
];

describe('renderHunkHeader', () => {
  it('omits a count of 1 and writes the section after a space', () => {
    expect(renderHunkHeader({ oldStart: 3, oldLines: 1, newStart: 3, newLines: 2 })).toBe(
      '@@ -3 +3,2 @@',
    );
    expect(
      renderHunkHeader({ oldStart: 0, oldLines: 0, newStart: 1, newLines: 1, section: 'f()' }),
    ).toBe('@@ -0,0 +1 @@ f()');
    expect(
      renderHunkHeader({ oldStart: 2, oldLines: 3, newStart: 1, newLines: 0, section: '' }),
    ).toBe('@@ -2,3 +1,0 @@');
  });
});

describe('renderFileDiff', () => {
  it('renders a modification', () => {
    expect(renderFileDiff(file({ hunks: oneHunk }))).toBe(
      lines('diff --git a/f.txt b/f.txt', '--- a/f.txt', '+++ b/f.txt', '@@ -1 +1 @@', '-a', '+b'),
    );
  });

  it('renders a mode change with and without hunks; equal modes are not a change', () => {
    expect(renderFileDiff(file({ modeOld: '100644', modeNew: '100755' }))).toBe(
      lines('diff --git a/f.txt b/f.txt', 'old mode 100644', 'new mode 100755'),
    );
    expect(
      renderFileDiff(file({ modeOld: '100644', modeNew: '100644', hunks: oneHunk })),
    ).not.toContain('mode');
    expect(renderFileDiff(file({ modeOld: '100644', hunks: oneHunk }))).not.toContain('mode');
  });

  it('renders new and deleted files, with a default mode', () => {
    expect(
      renderFileDiff(file({ status: 'A', modeNew: '100755', hunks: oneHunk.slice(0, 0) })),
    ).toBe(lines('diff --git a/f.txt b/f.txt', 'new file mode 100755'));
    expect(renderFileDiff(file({ status: 'A' }))).toBe(
      lines('diff --git a/f.txt b/f.txt', 'new file mode 100644'),
    );
    expect(renderFileDiff(file({ status: 'D', hunks: oneHunk }))).toBe(
      lines(
        'diff --git a/f.txt b/f.txt',
        'deleted file mode 100644',
        '--- a/f.txt',
        '+++ /dev/null',
        '@@ -1 +1 @@',
        '-a',
        '+b',
      ),
    );
  });

  it('renders renames and copies with similarity and modes', () => {
    expect(
      renderFileDiff(
        file({
          status: 'R',
          origPath: unsafeRepoRelativePath('o.txt'),
          similarity: 75,
          modeOld: '100644',
          modeNew: '100755',
          hunks: oneHunk,
        }),
      ),
    ).toBe(
      lines(
        'diff --git a/o.txt b/f.txt',
        'old mode 100644',
        'new mode 100755',
        'similarity index 75%',
        'rename from o.txt',
        'rename to f.txt',
        '--- a/o.txt',
        '+++ b/f.txt',
        '@@ -1 +1 @@',
        '-a',
        '+b',
      ),
    );
    expect(renderFileDiff(file({ status: 'C', origPath: unsafeRepoRelativePath('o.txt') }))).toBe(
      lines('diff --git a/o.txt b/f.txt', 'copy from o.txt', 'copy to f.txt'),
    );
  });

  it('renders a rename without origPath as a modification', () => {
    expect(renderFileDiff(file({ status: 'R', hunks: oneHunk }))).toBe(
      renderFileDiff(file({ hunks: oneHunk })),
    );
  });

  it('renders T, U and X as modifications', () => {
    for (const status of ['T', 'U', 'X'] as const) {
      expect(renderFileDiff(file({ status, hunks: oneHunk }))).toBe(
        renderFileDiff(file({ hunks: oneHunk })),
      );
    }
  });

  it('renders binary files as the "Binary files differ" notice', () => {
    expect(renderFileDiff(file({ binary: true }))).toBe(
      lines('diff --git a/f.txt b/f.txt', 'Binary files a/f.txt and b/f.txt differ'),
    );
    expect(renderFileDiff(file({ binary: true, status: 'A' }))).toBe(
      lines(
        'diff --git a/f.txt b/f.txt',
        'new file mode 100644',
        'Binary files /dev/null and b/f.txt differ',
      ),
    );
    expect(
      renderFileDiff(file({ binary: true, status: 'D', path: unsafeRepoRelativePath('t\tb') })),
    ).toBe(
      lines(
        'diff --git "a/t\\tb" "b/t\\tb"',
        'deleted file mode 100644',
        'Binary files "a/t\\tb" and /dev/null differ',
      ),
    );
  });

  it('writes \\ No newline markers and CR bytes exactly', () => {
    const f = file({
      hunks: [
        {
          header: { oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 },
          lines: [
            { kind: 'del', text: 'a\r', oldNo: 1, noNewline: true },
            { kind: 'add', text: 'a\r', newNo: 1 },
          ],
        },
      ],
    });
    expect(renderFileDiff(f)).toBe(
      'diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\r\n\\ No newline at end of file\n+a\r\n',
    );
  });

  it('quotes special names and tab-terminates names with spaces', () => {
    expect(
      renderFileDiff(
        file({ path: unsafeRepoRelativePath('dir with space/f.txt'), hunks: oneHunk }),
      ),
    ).toBe(
      lines(
        'diff --git a/dir with space/f.txt b/dir with space/f.txt',
        '--- a/dir with space/f.txt\t',
        '+++ b/dir with space/f.txt\t',
        '@@ -1 +1 @@',
        '-a',
        '+b',
      ),
    );
    expect(
      renderFileDiff(file({ path: unsafeRepoRelativePath('q"uote'), hunks: oneHunk })),
    ).toContain('diff --git "a/q\\"uote" "b/q\\"uote"\n--- "a/q\\"uote"\n+++ "b/q\\"uote"\n');
    expect(
      renderFileDiff(file({ path: unsafeRepoRelativePath('ünï 日本.txt'), hunks: oneHunk })),
    ).toContain('diff --git a/ünï 日本.txt b/ünï 日本.txt\n--- a/ünï 日本.txt\t\n');
    expect(
      renderFileDiff(
        file({
          status: 'R',
          path: unsafeRepoRelativePath('n\nl'),
          origPath: unsafeRepoRelativePath('b\\s'),
        }),
      ),
    ).toBe(lines('diff --git "a/b\\\\s" "b/n\\nl"', 'rename from "b\\\\s"', 'rename to "n\\nl"'));
  });
});

describe('quote', () => {
  it('detects names that git quotes', () => {
    expect(needsQuoting('plain name.txt')).toBe(false);
    expect(needsQuoting('ünïcödé')).toBe(false);
    for (const s of ['a"b', 'a\\b', 'a\tb', 'a\nb', '\x01', '\x7f', '\x1f']) {
      expect(needsQuoting(s)).toBe(true);
    }
  });

  it('C-quotes with named and octal escapes, keeping UTF-8 raw', () => {
    expect(quoteName('plain')).toBe('plain');
    expect(quoteName('\x07\b\t\n\v\f\r"\\')).toBe('"\\a\\b\\t\\n\\v\\f\\r\\"\\\\"');
    expect(quoteName('x\x01y\x7fz\x1b')).toBe('"x\\001y\\177z\\033"');
    expect(quoteName('日\t本')).toBe('"日\\t本"');
    expect(quoteName('😀\n')).toBe('"😀\\n"');
  });

  it('lineName adds a TAB after names with spaces', () => {
    expect(lineName('a/x y')).toBe('a/x y\t');
    expect(lineName('a/x"y z')).toBe('"a/x\\"y z"\t');
    expect(lineName('a/xy')).toBe('a/xy');
  });
});
