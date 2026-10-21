import { describe, expect, it } from 'vitest';

import { parsePatch, renderRawPatch } from './parse-patch.js';
import { PatchAlgebra } from './patch-algebra.js';

const lines = (...ls: string[]): string => ls.map((l) => `${l}\n`).join('');

function rev(p: string): string {
  const r = PatchAlgebra.reverse(p);
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
}

function errOf(p: string): { code: string; key: string } {
  const r = PatchAlgebra.reverse(p);
  if (r.ok) throw new Error('expected Err');
  return { code: r.error.code, key: r.error.message.key };
}

describe('reverse', () => {
  it('swaps sides of hunks, names and index', () => {
    const p = lines(
      'diff --git a/f b/f',
      'index 1111111..2222222 100644',
      '--- a/f',
      '+++ b/f',
      '@@ -1,3 +1,4 @@ sec',
      ' a',
      '-b',
      '+B',
      '+C',
      ' c',
    );
    expect(rev(p)).toBe(
      lines(
        'diff --git a/f b/f',
        'index 2222222..1111111 100644',
        '--- a/f',
        '+++ b/f',
        '@@ -1,4 +1,3 @@ sec',
        ' a',
        '-B',
        '-C',
        '+b',
        ' c',
      ),
    );
    expect(rev(rev(p))).toBe(p);
  });

  it('swaps modes and new/deleted file headers', () => {
    expect(rev(lines('diff --git a/f b/f', 'old mode 100644', 'new mode 100755'))).toBe(
      lines('diff --git a/f b/f', 'old mode 100755', 'new mode 100644'),
    );
    const created = lines(
      'diff --git a/n b/n',
      'new file mode 100644',
      'index 0000000..1111111',
      '--- /dev/null',
      '+++ b/n',
      '@@ -0,0 +1,2 @@',
      '+x',
      '+y',
    );
    const deleted = lines(
      'diff --git a/n b/n',
      'deleted file mode 100644',
      'index 1111111..0000000',
      '--- a/n',
      '+++ /dev/null',
      '@@ -1,2 +0,0 @@',
      '-x',
      '-y',
    );
    expect(rev(created)).toBe(deleted);
    expect(rev(deleted)).toBe(created);
  });

  it('swaps rename headers, including quoted and tab-terminated names', () => {
    const p = lines(
      'diff --git "a/o\\tld" b/new name',
      'similarity index 90%',
      'rename from "o\\tld"',
      'rename to new name',
      '--- "a/o\\tld"',
      '+++ b/new name\t',
      '@@ -1 +1 @@',
      '-a',
      '+b',
    );
    expect(rev(p)).toBe(
      lines(
        'diff --git a/new name "b/o\\tld"',
        'similarity index 90%',
        'rename from new name',
        'rename to "o\\tld"',
        '--- a/new name\t',
        '+++ "b/o\\tld"',
        '@@ -1 +1 @@',
        '-b',
        '+a',
      ),
    );
    expect(rev(rev(p))).toBe(p);
  });

  it('moves \\ No newline markers with their lines', () => {
    const p = lines(
      'diff --git a/f b/f',
      '--- a/f',
      '+++ b/f',
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '\\ No newline at end of file',
      '+c',
    );
    expect(rev(p)).toBe(
      lines(
        'diff --git a/f b/f',
        '--- a/f',
        '+++ b/f',
        '@@ -1,2 +1,2 @@',
        ' a',
        '-c',
        '+b',
        '\\ No newline at end of file',
      ),
    );
    const ctxMarker = lines(
      '--- a/f',
      '+++ b/f',
      '@@ -1,2 +1 @@',
      '-x',
      ' y',
      '\\ No newline at end of file',
    );
    expect(rev(ctxMarker)).toBe(
      lines('--- a/f', '+++ b/f', '@@ -1 +1,2 @@', '+x', ' y', '\\ No newline at end of file'),
    );
  });

  it('keeps CRLF content, preamble, trailer and a missing final newline', () => {
    const p =
      'From: x\r\n\nsubject\ndiff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\r\n+b\r\n-- \n2.43.0';
    expect(rev(p)).toBe(
      'From: x\r\n\nsubject\ndiff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-b\r\n+a\r\n-- \n2.43.0',
    );
  });

  it('reverses every file of a multi-file patch', () => {
    const p = lines(
      'diff --git a/x b/x',
      '--- a/x',
      '+++ b/x',
      '@@ -1 +1 @@',
      '-1',
      '+2',
      'diff --git a/y b/y',
      'old mode 100755',
      'new mode 100644',
    );
    expect(rev(p)).toBe(
      lines(
        'diff --git a/x b/x',
        '--- a/x',
        '+++ b/x',
        '@@ -1 +1 @@',
        '-2',
        '+1',
        'diff --git a/y b/y',
        'old mode 100644',
        'new mode 100755',
      ),
    );
  });

  it('reads body lines that look like headers by the hunk counts', () => {
    const p = lines(
      '--- a/f',
      '+++ b/f',
      '@@ -1,2 +1,2 @@',
      '--- a/f',
      '-diff --git a/x b/x',
      '+++ b/f',
      '+@@ -1 +1 @@',
    );
    expect(rev(rev(p))).toBe(p);
    expect(rev(p)).toContain(lines('-++ b/f', '-@@ -1 +1 @@', '+-- a/f', '+diff --git a/x b/x'));
  });

  it('returns the empty patch unchanged', () => {
    expect(rev('')).toBe('');
    expect(rev('just text\n')).toBe('just text\n');
  });

  it('refuses binary patches and copies', () => {
    expect(errOf(lines('diff --git a/b b/b', 'Binary files a/b and b/b differ'))).toEqual({
      code: 'Unsupported',
      key: 'patch.reverseBinary',
    });
    expect(
      errOf(lines('diff --git a/b b/b', 'index 1..2', 'GIT binary patch', 'literal 0')),
    ).toEqual({
      code: 'Unsupported',
      key: 'patch.reverseBinary',
    });
    expect(errOf(lines('diff --git a/a b/b', 'copy from a', 'copy to b'))).toEqual({
      code: 'Unsupported',
      key: 'patch.reverseCopy',
    });
  });

  it('reports malformed hunks as ParseError', () => {
    expect(errOf(lines('--- a/f', '+++ b/f', '@@ -1,2 +1,2 @@', ' a'))).toEqual({
      code: 'ParseError',
      key: 'patch.truncatedHunk',
    });
  });
});

describe('parsePatch', () => {
  function parseErr(p: string): string {
    const r = parsePatch(p);
    if (r.ok) throw new Error('expected Err');
    expect(r.error.code).toBe('ParseError');
    return r.error.message.key;
  }

  it.each([
    [lines('--- a/f', '+++ b/f', '@@ -1,2 +1 @@', '+a', ' b'), 'patch.hunkCounts'],
    [lines('--- a/f', '+++ b/f', '@@ -1 +1,2 @@', '-a', ' b'), 'patch.hunkCounts'],
    [lines('--- a/f', '+++ b/f', '@@ -1 +1,2 @@', '-a', '-b'), 'patch.hunkCounts'],
    [lines('--- a/f', '+++ b/f', '@@ -1,2 +1 @@', '+a', '+b'), 'patch.hunkCounts'],
    [lines('--- a/f', '+++ b/f', '@@ -1,2 +1,2 @@', ' a', '?b', ' c'), 'patch.hunkLine'],
    [
      lines('--- a/f', '+++ b/f', '@@ -1 +1 @@', '\\ No newline at end of file', ' a'),
      'patch.hunkLine',
    ],
    [lines('--- a/f', '+++ b/f', '@@ -1 +1 @@', '?a'), 'patch.hunkLine'],
    [lines('--- a/f', '+++ b/f', '@@ -1,3 +1,3 @@', ' a'), 'patch.truncatedHunk'],
  ])('rejects %j (%s)', (p, key) => {
    expect(parseErr(p)).toBe(key);
  });

  it('reports the line of the error', () => {
    const r = parsePatch(lines('--- a/f', '+++ b/f', '@@ -1 +1 @@', '?a'));
    if (r.ok) throw new Error('expected Err');
    expect(r.error.details).toMatchObject({ line: 4, hunkLine: 3 });
  });

  it('accepts an empty line as empty context (as git does)', () => {
    const r = parsePatch('--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n\n-a\n+b\n');
    expect(r.ok).toBe(true);
    if (r.ok) expect(r.value.files[0]?.hunks[0]?.body).toEqual(['', '-a', '+b']);
  });

  it('parses the empty patch as nothing at all', () => {
    expect(parsePatch('')).toEqual({
      ok: true,
      value: { preamble: [], files: [], finalNewline: false },
    });
  });

  it('round-trips through renderRawPatch', () => {
    for (const p of [
      '',
      'text only',
      lines('diff --git a/f b/f', 'old mode 1', 'new mode 2'),
      'diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b',
      lines('--- a/f', '+++ b/f', '@@ -0,0 +1 @@', '+x', 'trailing junk', '--- a/g', '+++ b/g'),
    ]) {
      const r = parsePatch(p);
      if (!r.ok) throw new Error(p);
      expect(renderRawPatch(r.value)).toBe(p);
    }
  });

  it('starts a traditional section only at a "---" line followed by a "+++" line', () => {
    const r = parsePatch(
      lines(
        'preamble',
        '--- lone minus line',
        'still preamble',
        '+++ lone plus line',
        '--- a/f',
        '+++ b/f',
        '@@ -1 +1 @@',
        '-a',
        '+b',
        '--- trailer',
      ),
    );
    if (!r.ok) throw new Error('expected Ok');
    expect(r.value.preamble).toEqual([
      'preamble',
      '--- lone minus line',
      'still preamble',
      '+++ lone plus line',
    ]);
    expect(r.value.files).toHaveLength(1);
    expect(r.value.files[0]?.header).toEqual(['--- a/f', '+++ b/f']);
    expect(r.value.files[0]?.hunks.map((h) => h.body)).toEqual([['-a', '+b']]);
    expect(r.value.files[0]?.trailer).toEqual(['--- trailer']);
  });

  it('splits sections and flags binary ones', () => {
    const r = parsePatch(
      lines(
        'preamble',
        'diff --git a/a b/a',
        'Binary files a/a and b/a differ',
        'diff --git a/b b/b',
        'new file mode 100644',
      ),
    );
    if (!r.ok) throw new Error('expected Ok');
    expect(r.value.preamble).toEqual(['preamble']);
    expect(r.value.files.map((f) => f.binary)).toEqual([true, false]);
    expect(r.value.files[1]?.header).toEqual(['diff --git a/b b/b', 'new file mode 100644']);
  });
});
