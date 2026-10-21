import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  editScript,
  formatFileDiff,
  hunks,
  isBinary,
  quotePath,
  splitLines,
} from './unified-diff.js';

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
const diff = (a: string, b: string): readonly string[] => hunks(splitLines(a), splitLines(b));

/** Applies the hunks of a unified diff to `oldText` (the oracle for the property tests). */
function apply(oldText: string, hunkLines: readonly string[]): string {
  const old = splitLines(oldText);
  const out: string[] = [];
  let pos = 0;
  let i = 0;
  while (i < hunkLines.length) {
    const head = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@$/.exec(hunkLines[i] ?? '');
    if (head === null) throw new Error(`bad hunk header ${hunkLines[i]}`);
    const oldStart = Number(head[1]);
    const oldCount = head[2] === undefined ? 1 : Number(head[2]);
    const start = oldCount === 0 ? oldStart : oldStart - 1;
    while (pos < start) out.push(old[pos++] ?? '');
    i++;
    let lastMarker = '';
    while (i < hunkLines.length && !(hunkLines[i] ?? '').startsWith('@@')) {
      const line = hunkLines[i] ?? '';
      if (line.startsWith('\\')) {
        // "No newline at end of file" applies to the previous line.
        const prev = out[out.length - 1];
        if (lastMarker !== '-' && prev !== undefined) out[out.length - 1] = prev.replace(/\n$/, '');
      } else {
        lastMarker = line[0] ?? '';
        const text = `${line.slice(1)}\n`;
        if (lastMarker === ' ') {
          out.push(text);
          pos++;
        } else if (lastMarker === '-') pos++;
        else out.push(text);
      }
      i++;
    }
  }
  while (pos < old.length) out.push(old[pos++] ?? '');
  return out.join('');
}

describe('splitLines', () => {
  it('keeps terminators and a final unterminated line', () => {
    expect(splitLines('a\nb\n')).toEqual(['a\n', 'b\n']);
    expect(splitLines('a\nb')).toEqual(['a\n', 'b']);
    expect(splitLines('')).toEqual([]);
    expect(splitLines('\n')).toEqual(['\n']);
    expect(splitLines('a\r\nb\r\n')).toEqual(['a\r\n', 'b\r\n']);
  });
});

describe('hunks', () => {
  it('is empty for identical texts', () => {
    expect(diff('a\nb\n', 'a\nb\n')).toEqual([]);
    expect(diff('', '')).toEqual([]);
  });

  it('shows a one-line change with context', () => {
    expect(diff('1\n2\n3\n4\n5\n6\n7\n', '1\n2\n3\nX\n5\n6\n7\n')).toEqual([
      '@@ -1,7 +1,7 @@',
      ' 1',
      ' 2',
      ' 3',
      '-4',
      '+X',
      ' 5',
      ' 6',
      ' 7',
    ]);
  });

  it('limits context to 3 lines and numbers hunks correctly', () => {
    const a = Array.from({ length: 20 }, (_, i) => `l${i + 1}\n`).join('');
    const b = a.replace('l10\n', 'ten\n');
    expect(diff(a, b)).toEqual([
      '@@ -7,7 +7,7 @@',
      ' l7',
      ' l8',
      ' l9',
      '-l10',
      '+ten',
      ' l11',
      ' l12',
      ' l13',
    ]);
  });

  it('merges nearby changes and splits distant ones', () => {
    const a = Array.from({ length: 30 }, (_, i) => `l${i + 1}\n`).join('');
    const near = a.replace('l5\n', 'A\n').replace('l9\n', 'B\n');
    expect(diff(a, near).filter((l) => l.startsWith('@@'))).toHaveLength(1);
    const far = a.replace('l3\n', 'A\n').replace('l25\n', 'B\n');
    expect(diff(a, far).filter((l) => l.startsWith('@@'))).toHaveLength(2);
  });

  it('uses git range notation for single and empty ranges', () => {
    expect(diff('', 'x\n')).toEqual(['@@ -0,0 +1 @@', '+x']);
    expect(diff('x\n', '')).toEqual(['@@ -1 +0,0 @@', '-x']);
  });

  it('marks a missing final newline on either side', () => {
    expect(diff('a\nb', 'a\nb\n')).toEqual([
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '\\ No newline at end of file',
      '+b',
    ]);
    expect(diff('a\nb\n', 'a\nb')).toEqual([
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '+b',
      '\\ No newline at end of file',
    ]);
  });

  it('treats CRLF versus LF as a change', () => {
    expect(diff('a\r\nb\r\n', 'a\nb\n')).toEqual(['@@ -1,2 +1,2 @@', '-a\r', '-b\r', '+a', '+b']);
  });

  it('keeps unicode lines intact', () => {
    expect(diff('héllo\n日本語\n', 'héllo\n日本\n')).toEqual([
      '@@ -1,2 +1,2 @@',
      ' héllo',
      '-日本語',
      '+日本',
    ]);
  });

  it('falls back to one replacement beyond the edit budget but stays valid', () => {
    const a = Array.from({ length: 4000 }, (_, i) => `a${i}\n`).join('');
    const b = Array.from({ length: 4000 }, (_, i) => `b${i}\n`).join('');
    expect(apply(a, diff(a, b))).toBe(b);
  });

  it('handles very large near-identical inputs quickly', () => {
    const lines = Array.from({ length: 200_000 }, (_, i) => `row ${i}\n`);
    const a = lines.join('');
    const b = [...lines.slice(0, 100_000), 'changed\n', ...lines.slice(100_001)].join('');
    const out = diff(a, b);
    expect(out[0]).toBe('@@ -99998,7 +99998,7 @@');
  });

  it('reproduces the new text from the old one for random edits (property)', () => {
    const line = fc.constantFrom('a\n', 'b\n', 'c\n', 'd\n', '\n', 'e', 'a\r\n');
    fc.assert(
      fc.property(
        fc.array(line, { maxLength: 40 }),
        fc.array(line, { maxLength: 40 }),
        (xs, ys) => {
          const a = xs.join('');
          const b = ys.join('');
          expect(apply(a, diff(a, b))).toBe(b);
        },
      ),
      { numRuns: 300 },
    );
  });

  it('counts match the body of every hunk (property)', () => {
    fc.assert(
      fc.property(
        fc.array(fc.constantFrom('x\n', 'y\n', 'z\n'), { maxLength: 30 }),
        fc.array(fc.constantFrom('x\n', 'y\n', 'z\n'), { maxLength: 30 }),
        (xs, ys) => {
          const out = diff(xs.join(''), ys.join(''));
          let i = 0;
          while (i < out.length) {
            const m = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@$/.exec(out[i] ?? '');
            expect(m).not.toBeNull();
            const oldN = m?.[1] === undefined ? 1 : Number(m[1]);
            const newN = m?.[2] === undefined ? 1 : Number(m[2]);
            let o = 0;
            let n = 0;
            i++;
            while (i < out.length && !(out[i] ?? '').startsWith('@@')) {
              const c = (out[i] ?? '')[0];
              if (c === ' ') {
                o++;
                n++;
              } else if (c === '-') o++;
              else if (c === '+') n++;
              i++;
            }
            expect([o, n]).toEqual([oldN, newN]);
          }
        },
      ),
    );
  });
});

describe('editScript', () => {
  it('produces equal ops for identical sequences and a minimal script otherwise', () => {
    expect(editScript(Int32Array.of(1, 2, 3), Int32Array.of(1, 2, 3))).toEqual([0, 0, 0]);
    const ops = editScript(Int32Array.of(1, 2, 3, 4), Int32Array.of(1, 3, 4, 5));
    expect(ops.filter((o) => o !== 0)).toHaveLength(2);
  });
});

describe('formatFileDiff', () => {
  it('formats an edit', () => {
    expect(
      formatFileDiff({
        kind: 'edit',
        path: 'a.txt',
        oldContent: enc('1\n2\n'),
        newContent: enc('1\nX\n'),
      }),
    ).toBe('diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n 1\n-2\n+X\n');
  });

  it('formats additions and deletions with /dev/null', () => {
    expect(formatFileDiff({ kind: 'add', path: 'n.txt', newContent: enc('x\n') })).toBe(
      'diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+x\n',
    );
    expect(formatFileDiff({ kind: 'delete', path: 'g.txt', oldContent: enc('x\n') })).toBe(
      'diff --git a/g.txt b/g.txt\ndeleted file mode 100644\n--- a/g.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n',
    );
  });

  it('formats an empty new file without hunks', () => {
    expect(formatFileDiff({ kind: 'add', path: 'e', newContent: enc('') })).toBe(
      'diff --git a/e b/e\nnew file mode 100644\n',
    );
  });

  it('formats renames, with and without content changes', () => {
    expect(
      formatFileDiff({
        kind: 'rename',
        oldPath: 'a',
        path: 'b',
        oldContent: enc('x\n'),
        newContent: enc('x\n'),
      }),
    ).toBe('diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n');
    const changed = formatFileDiff({
      kind: 'rename',
      oldPath: 'a',
      path: 'b',
      oldContent: enc('x\n'),
      newContent: enc('y\n'),
    });
    expect(changed).toContain('rename from a\nrename to b\n--- a/a\n+++ b/b\n');
  });

  it('reports binary files without content', () => {
    expect(
      formatFileDiff({
        kind: 'edit',
        path: 'i.bin',
        oldContent: Uint8Array.of(0, 1),
        newContent: Uint8Array.of(0, 2),
      }),
    ).toBe('diff --git a/i.bin b/i.bin\nBinary files a/i.bin and b/i.bin differ\n');
    expect(formatFileDiff({ kind: 'add', path: 'i.bin', newContent: Uint8Array.of(0) })).toContain(
      'Binary files /dev/null and b/i.bin differ',
    );
    expect(
      formatFileDiff({
        kind: 'edit',
        path: 'i.bin',
        oldContent: Uint8Array.of(0),
        newContent: Uint8Array.of(0),
      }),
    ).toBe('diff --git a/i.bin b/i.bin\n');
  });

  it('terminates names with spaces by a tab and quotes unusual characters', () => {
    const out = formatFileDiff({
      kind: 'edit',
      path: 'my file.txt',
      oldContent: enc('a\n'),
      newContent: enc('b\n'),
    });
    expect(out).toContain('--- a/my file.txt\t\n+++ b/my file.txt\t\n');
    expect(quotePath('plain/ü.txt')).toBe('plain/ü.txt');
    expect(quotePath('we"ird\\n\tx\u0001')).toBe('"we\\"ird\\\\n\\tx\\001"');
  });

  it('decodes invalid UTF-8 without throwing', () => {
    expect(() =>
      formatFileDiff({
        kind: 'edit',
        path: 'x',
        oldContent: Uint8Array.of(0xff, 0x0a),
        newContent: Uint8Array.of(0xfe, 0x0a),
      }),
    ).not.toThrow();
  });
});

describe('isBinary', () => {
  it('looks for a NUL in the first 8000 bytes only', () => {
    expect(isBinary(undefined)).toBe(false);
    expect(isBinary(Uint8Array.of(65, 0))).toBe(true);
    const late = new Uint8Array(9000).fill(65);
    late[8500] = 0;
    expect(isBinary(late)).toBe(false);
  });
});
