import { describe, expect, it } from 'vitest';

import type { Result } from '@git-averse/kernel';

import { unsafeRepoRelativePath, type FileDiff, type HunkSelection } from '../index.js';

import { applyPatch, contentOf, textOf } from './__fixtures__/content.js';
import { fileDiffsFromGit } from './__fixtures__/from-git.js';
import { PatchAlgebra } from './patch-algebra.js';
import { patchModes } from './types.js';

/** The single file diff of a `git diff` text. */
function fd(text: string): FileDiff {
  const [file] = fileDiffsFromGit(text);
  if (file === undefined) throw new Error('no file in diff');
  return file;
}

function sel(
  file: FileDiff,
  hunks: readonly { index: number; lines?: readonly number[] }[],
): HunkSelection {
  return { path: file.path, hunks };
}

function okOf(r: Result<string>): string {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code} ${r.error.message.key}`);
  return r.value;
}

function errOf(r: Result<unknown>): { code: string; key: string } {
  if (r.ok) throw new Error('expected Err');
  return { code: r.error.code, key: r.error.message.key };
}

const lines = (...ls: string[]): string => ls.map((l) => `${l}\n`).join('');

const simple = fd(
  lines(
    'diff --git a/f.txt b/f.txt',
    'index 1111111..2222222 100644',
    '--- a/f.txt',
    '+++ b/f.txt',
    '@@ -1,4 +1,5 @@ section',
    ' one',
    '-two',
    '-three',
    '+TWO',
    '+THREE',
    '+extra',
    ' four',
  ),
);
const simpleOld = contentOf(lines('one', 'two', 'three', 'four'));
const simpleNew = contentOf(lines('one', 'TWO', 'THREE', 'extra', 'four'));

describe('build: partial selections and context recomputation', () => {
  it('stage: unselected deletions become context, unselected additions are dropped', () => {
    const patch = okOf(
      PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [1, 3] }]), 'stage'),
    );
    expect(patch).toBe(
      lines(
        'diff --git a/f.txt b/f.txt',
        '--- a/f.txt',
        '+++ b/f.txt',
        '@@ -1,4 +1,4 @@ section',
        ' one',
        '-two',
        ' three',
        '+TWO',
        ' four',
      ),
    );
    expect(textOf(applyPatch(simpleOld, patch))).toBe(lines('one', 'three', 'TWO', 'four'));
  });

  it.each(['unstage', 'discard', 'revert'] as const)(
    '%s: unselected additions become context, unselected deletions are dropped',
    (mode) => {
      const patch = okOf(
        PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [1, 3] }]), mode),
      );
      expect(patch).toBe(
        lines(
          'diff --git a/f.txt b/f.txt',
          '--- a/f.txt',
          '+++ b/f.txt',
          '@@ -1,5 +1,5 @@ section',
          ' one',
          '-two',
          '+TWO',
          ' THREE',
          ' extra',
          ' four',
        ),
      );
      expect(textOf(applyPatch(simpleNew, patch, { reverse: true }))).toBe(
        lines('one', 'two', 'THREE', 'extra', 'four'),
      );
    },
  );

  it('add-only selection (stage) keeps every deletion as context', () => {
    const patch = okOf(
      PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [4] }]), 'stage'),
    );
    expect(patch).toContain(
      lines('@@ -1,4 +1,5 @@ section', ' one', ' two', ' three', '+THREE', ' four'),
    );
  });

  it('del-only selection (stage) drops every addition', () => {
    const patch = okOf(
      PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [1, 2] }]), 'stage'),
    );
    expect(patch).toContain(lines('@@ -1,4 +1,2 @@ section', ' one', '-two', '-three', ' four'));
  });

  it('add-only selection (discard) drops every deletion', () => {
    const patch = okOf(
      PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [5] }]), 'discard'),
    );
    expect(patch).toContain(
      lines('@@ -1,4 +1,5 @@ section', ' one', ' TWO', ' THREE', '+extra', ' four'),
    );
  });

  it('del-only selection (discard) keeps every addition as context', () => {
    const patch = okOf(
      PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [2] }]), 'discard'),
    );
    expect(patch).toContain(
      lines('@@ -1,6 +1,5 @@ section', ' one', '-three', ' TWO', ' THREE', ' extra', ' four'),
    );
  });

  it('selected context positions are ignored', () => {
    const a = PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [0, 1, 6] }]), 'stage');
    const b = PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [1] }]), 'stage');
    expect(a).toEqual(b);
  });

  it('duplicate line positions are harmless', () => {
    const a = PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [3, 3, 1, 1] }]), 'stage');
    const b = PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [1, 3] }]), 'stage');
    expect(a).toEqual(b);
  });

  const twoHunks = fd(
    lines(
      'diff --git a/g.txt b/g.txt',
      '--- a/g.txt',
      '+++ b/g.txt',
      '@@ -1,3 +1,5 @@',
      ' a',
      '+new1',
      '+new2',
      ' b',
      ' c',
      '@@ -10,3 +12,2 @@ fn()',
      ' j',
      '-k',
      ' l',
    ),
  );

  it('later hunks are shifted by the net change of the selected earlier lines', () => {
    const stage1 = okOf(
      PatchAlgebra.build(
        twoHunks,
        sel(twoHunks, [{ index: 0, lines: [1] }, { index: 1 }]),
        'stage',
      ),
    );
    expect(stage1).toBe(
      lines(
        'diff --git a/g.txt b/g.txt',
        '--- a/g.txt',
        '+++ b/g.txt',
        '@@ -1,3 +1,4 @@',
        ' a',
        '+new1',
        ' b',
        ' c',
        '@@ -10,3 +11,2 @@ fn()',
        ' j',
        '-k',
        ' l',
      ),
    );
    const onlySecond = okOf(PatchAlgebra.build(twoHunks, sel(twoHunks, [{ index: 1 }]), 'stage'));
    expect(onlySecond).toContain('@@ -10,3 +10,2 @@ fn()\n');
    expect(onlySecond).not.toContain('new1');
  });

  it('reverse modes place hunks on the new side and shift the old side', () => {
    const discard2 = okOf(PatchAlgebra.build(twoHunks, sel(twoHunks, [{ index: 1 }]), 'discard'));
    expect(discard2).toContain('@@ -12,3 +12,2 @@ fn()\n');
    const discardBoth = okOf(
      PatchAlgebra.build(
        twoHunks,
        sel(twoHunks, [{ index: 0, lines: [2] }, { index: 1 }]),
        'discard',
      ),
    );
    expect(discardBoth).toContain(lines('@@ -1,4 +1,5 @@', ' a', ' new1', '+new2', ' b', ' c'));
    expect(discardBoth).toContain('@@ -11,3 +12,2 @@ fn()\n');
  });

  it('an empty selection, or one with only context lines, is InvalidArgument', () => {
    expect(errOf(PatchAlgebra.build(simple, sel(simple, []), 'stage'))).toEqual({
      code: 'InvalidArgument',
      key: 'patch.emptySelection',
    });
    expect(
      errOf(PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [0, 6] }]), 'discard')).key,
    ).toBe('patch.emptySelection');
    expect(
      errOf(PatchAlgebra.build(simple, sel(simple, [{ index: 0, lines: [] }]), 'stage')).key,
    ).toBe('patch.emptySelection');
  });
});

describe('build: selection validation', () => {
  it.each([
    [{ index: 1 }, 'patch.hunkOutOfRange'],
    [{ index: -1 }, 'patch.hunkOutOfRange'],
    [{ index: 0.5 }, 'patch.hunkOutOfRange'],
    [{ index: 0, lines: [7] }, 'patch.lineOutOfRange'],
    [{ index: 0, lines: [-1] }, 'patch.lineOutOfRange'],
    [{ index: 0, lines: [1.5] }, 'patch.lineOutOfRange'],
    [{ index: 0, lines: [Number.NaN] }, 'patch.lineOutOfRange'],
  ])('%j is rejected with %s', (entry, key) => {
    for (const mode of patchModes) {
      expect(errOf(PatchAlgebra.build(simple, sel(simple, [entry]), mode))).toEqual({
        code: 'InvalidArgument',
        key,
      });
    }
  });

  it('a hunk selected twice is rejected', () => {
    expect(
      errOf(
        PatchAlgebra.build(simple, sel(simple, [{ index: 0 }, { index: 0, lines: [1] }]), 'stage'),
      ).key,
    ).toBe('patch.duplicateHunk');
  });

  it('a selection of another path is rejected', () => {
    const other: HunkSelection = {
      path: unsafeRepoRelativePath('other.txt'),
      hunks: [{ index: 0 }],
    };
    const e = PatchAlgebra.build(simple, other, 'stage');
    expect(errOf(e)).toEqual({ code: 'InvalidArgument', key: 'patch.pathMismatch' });
    if (!e.ok) expect(e.error.details).toMatchObject({ path: 'f.txt', selected: 'other.txt' });
  });

  it('overlapping or unordered hunks are rejected', () => {
    const [h] = simple.hunks;
    if (h === undefined) throw new Error('unreachable');
    const bad: FileDiff = { ...simple, hunks: [h, h] };
    expect(errOf(PatchAlgebra.build(bad, sel(bad, [{ index: 0 }]), 'stage')).key).toBe(
      'patch.overlappingHunks',
    );
    expect(errOf(PatchAlgebra.build(bad, sel(bad, [{ index: 0 }]), 'discard')).key).toBe(
      'patch.overlappingHunks',
    );
  });

  it('a line text containing LF is rejected', () => {
    const [h] = simple.hunks;
    if (h === undefined) throw new Error('unreachable');
    const bad: FileDiff = {
      ...simple,
      hunks: [{ ...h, lines: [...h.lines, { kind: 'context', text: 'a\nb' }] }],
    };
    expect(errOf(PatchAlgebra.build(bad, sel(bad, [{ index: 0 }]), 'stage'))).toEqual({
      code: 'InvalidArgument',
      key: 'patch.lineBreakInLine',
    });
  });

  it.each([
    [{ binary: true }, 'patch.binary'],
    [{ truncated: true }, 'patch.truncated'],
    [{ status: 'T' as const }, 'patch.status'],
    [{ status: 'U' as const }, 'patch.status'],
    [{ status: 'X' as const }, 'patch.status'],
  ])('%j is Unsupported (%s)', (patch, key) => {
    const f: FileDiff = { ...simple, ...patch };
    for (const mode of patchModes) {
      expect(errOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), mode))).toEqual({
        code: 'Unsupported',
        key,
      });
    }
  });

  it('a submodule can only be selected whole', () => {
    const sub = fd(
      lines(
        'diff --git a/sub b/sub',
        'index 1111111..2222222 160000',
        '--- a/sub',
        '+++ b/sub',
        '@@ -1 +1 @@',
        '-Subproject commit 1111111111111111111111111111111111111111',
        '+Subproject commit 2222222222222222222222222222222222222222',
      ),
    );
    const f: FileDiff = { ...sub, submodule: true };
    expect(errOf(PatchAlgebra.build(f, sel(f, [{ index: 0, lines: [1] }]), 'stage'))).toEqual({
      code: 'Unsupported',
      key: 'patch.submodulePartial',
    });
    expect(okOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), 'stage'))).toBe(
      PatchAlgebra.renderFileDiff(f),
    );
  });
});

describe('build: \\ No newline at end of file', () => {
  const both = fd(
    lines(
      'diff --git a/n.txt b/n.txt',
      '--- a/n.txt',
      '+++ b/n.txt',
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '\\ No newline at end of file',
      '+c',
      '\\ No newline at end of file',
    ),
  );
  const bothOld = contentOf('a\nb');
  const bothNew = contentOf('a\nc');

  it('both sides: staging only the addition splits the old last line in two', () => {
    const patch = okOf(PatchAlgebra.build(both, sel(both, [{ index: 0, lines: [2] }]), 'stage'));
    expect(patch).toContain(
      lines(
        '@@ -1,2 +1,3 @@',
        ' a',
        '-b',
        '\\ No newline at end of file',
        '+b',
        '+c',
        '\\ No newline at end of file',
      ),
    );
    expect(textOf(applyPatch(bothOld, patch))).toBe('a\nb\nc');
  });

  it('both sides: staging only the deletion keeps the marker on the deletion', () => {
    const patch = okOf(PatchAlgebra.build(both, sel(both, [{ index: 0, lines: [1] }]), 'stage'));
    expect(patch).toContain(lines('@@ -1,2 +1 @@', ' a', '-b', '\\ No newline at end of file'));
    expect(textOf(applyPatch(bothOld, patch))).toBe('a\n');
  });

  it('both sides: discarding only the deletion splits the new last line in two', () => {
    const patch = okOf(PatchAlgebra.build(both, sel(both, [{ index: 0, lines: [1] }]), 'discard'));
    expect(patch).toContain(
      lines('@@ -1,3 +1,2 @@', ' a', '-b', ' c', '\\ No newline at end of file'),
    );
    expect(textOf(applyPatch(bothNew, patch, { reverse: true }))).toBe('a\nb\nc');
  });

  it('both sides: whole selection is the diff itself', () => {
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(both, sel(both, [{ index: 0 }]), mode))).toBe(
        PatchAlgebra.renderFileDiff(both),
      );
    }
  });

  const oldOnly = fd(
    lines(
      'diff --git a/n.txt b/n.txt',
      '--- a/n.txt',
      '+++ b/n.txt',
      '@@ -1,2 +1,3 @@',
      ' a',
      '-b',
      '\\ No newline at end of file',
      '+b',
      '+c',
    ),
  );

  it('old side only: discarding the trailing addition keeps the old line as context', () => {
    const patch = okOf(
      PatchAlgebra.build(oldOnly, sel(oldOnly, [{ index: 0, lines: [3] }]), 'discard'),
    );
    expect(patch).toContain(lines('@@ -1,2 +1,3 @@', ' a', ' b', '+c'));
    expect(textOf(applyPatch(contentOf('a\nb\nc\n'), patch, { reverse: true }))).toBe('a\nb\n');
  });

  it('old side only: staging only the newline fix', () => {
    const patch = okOf(
      PatchAlgebra.build(oldOnly, sel(oldOnly, [{ index: 0, lines: [1, 2] }]), 'stage'),
    );
    expect(patch).toContain(
      lines('@@ -1,2 +1,2 @@', ' a', '-b', '\\ No newline at end of file', '+b'),
    );
    expect(textOf(applyPatch(contentOf('a\nb'), patch))).toBe('a\nb\n');
  });

  it('old side only: staging only the extra line repairs the context marker', () => {
    const patch = okOf(
      PatchAlgebra.build(oldOnly, sel(oldOnly, [{ index: 0, lines: [3] }]), 'stage'),
    );
    expect(textOf(applyPatch(contentOf('a\nb'), patch))).toBe('a\nb\nc\n');
  });

  const newOnly = fd(
    lines(
      'diff --git a/n.txt b/n.txt',
      '--- a/n.txt',
      '+++ b/n.txt',
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '+b',
      '\\ No newline at end of file',
    ),
  );

  it('new side only: whole and reverse selections stay valid', () => {
    const stage = okOf(PatchAlgebra.build(newOnly, sel(newOnly, [{ index: 0 }]), 'stage'));
    expect(textOf(applyPatch(contentOf('a\nb\n'), stage))).toBe('a\nb');
    const discard = okOf(PatchAlgebra.build(newOnly, sel(newOnly, [{ index: 0 }]), 'discard'));
    expect(textOf(applyPatch(contentOf('a\nb'), discard, { reverse: true }))).toBe('a\nb\n');
  });

  it('new side only: discarding only the deletion keeps the addition as context', () => {
    const patch = okOf(
      PatchAlgebra.build(newOnly, sel(newOnly, [{ index: 0, lines: [1] }]), 'discard'),
    );
    expect(textOf(applyPatch(contentOf('a\nb'), patch, { reverse: true }))).toBe('a\nb\nb');
  });
});

describe('build: CRLF', () => {
  const crlf = fd(
    lines(
      'diff --git a/w.txt b/w.txt',
      '--- a/w.txt',
      '+++ b/w.txt',
      '@@ -1,3 +1,4 @@',
      ' one\r',
      '-two\r',
      '+TWO\r',
      '+lf only',
      ' three\r',
    ),
  );

  it('keeps every CR byte exact', () => {
    expect(crlf.eol).toBe('mixed');
    const stage = okOf(PatchAlgebra.build(crlf, sel(crlf, [{ index: 0, lines: [1, 3] }]), 'stage'));
    expect(stage).toContain(' one\r\n-two\r\n+lf only\n three\r\n');
    const discard = okOf(
      PatchAlgebra.build(crlf, sel(crlf, [{ index: 0, lines: [2] }]), 'discard'),
    );
    expect(discard).toContain(' one\r\n+TWO\r\n lf only\n three\r\n');
    expect(textOf(applyPatch(contentOf('one\r\ntwo\r\nthree\r\n'), stage))).toBe(
      'one\r\nlf only\nthree\r\n',
    );
  });

  it('a lone CR line and a CR without newline survive', () => {
    const f = fd(
      lines(
        'diff --git a/c b/c',
        '--- a/c',
        '+++ b/c',
        '@@ -1 +1,2 @@',
        ' \r',
        '+x\r',
        '\\ No newline at end of file',
      ),
    );
    const patch = okOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), 'stage'));
    expect(patch.endsWith(' \r\n+x\r\n\\ No newline at end of file\n')).toBe(true);
    expect(textOf(applyPatch(contentOf('\r\n'), patch))).toBe('\r\nx\r');
  });
});

describe('build: file-level changes', () => {
  const modeChange = fd(
    lines(
      'diff --git a/run.sh b/run.sh',
      'old mode 100644',
      'new mode 100755',
      'index 1111111..2222222',
      '--- a/run.sh',
      '+++ b/run.sh',
      '@@ -1,2 +1,4 @@',
      ' #!/bin/sh',
      '+set -e',
      '+echo hi',
      ' exit 0',
    ),
  );

  it('a whole selection carries the mode change; a partial one does not', () => {
    for (const mode of patchModes) {
      const whole = okOf(PatchAlgebra.build(modeChange, sel(modeChange, [{ index: 0 }]), mode));
      expect(whole).toContain('old mode 100644\nnew mode 100755\n');
      const partial = okOf(
        PatchAlgebra.build(modeChange, sel(modeChange, [{ index: 0, lines: [1] }]), mode),
      );
      expect(partial).not.toContain('mode');
      expect(partial.startsWith('diff --git a/run.sh b/run.sh\n--- a/run.sh\n')).toBe(true);
    }
  });

  it('a pure mode change is selected with hunks: []', () => {
    const f = fd(lines('diff --git a/x y/z b/x y/z', 'old mode 100644', 'new mode 100755'));
    expect(f.path).toBe('x y/z');
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(f, sel(f, []), mode))).toBe(
        lines('diff --git a/x y/z b/x y/z', 'old mode 100644', 'new mode 100755'),
      );
    }
  });

  const created = fd(
    lines(
      'diff --git a/n.txt b/n.txt',
      'new file mode 100644',
      'index 0000000..1111111',
      '--- /dev/null',
      '+++ b/n.txt',
      '@@ -0,0 +1,3 @@',
      '+x',
      '+y',
      '+z',
    ),
  );

  it('new file: whole selection creates it in every mode', () => {
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(created, sel(created, [{ index: 0 }]), mode))).toBe(
        lines(
          'diff --git a/n.txt b/n.txt',
          'new file mode 100644',
          '--- /dev/null',
          '+++ b/n.txt',
          '@@ -0,0 +1,3 @@',
          '+x',
          '+y',
          '+z',
        ),
      );
    }
  });

  it('new file: partial stage still creates it, with the selected lines only', () => {
    expect(
      okOf(PatchAlgebra.build(created, sel(created, [{ index: 0, lines: [0, 2] }]), 'stage')),
    ).toBe(
      lines(
        'diff --git a/n.txt b/n.txt',
        'new file mode 100644',
        '--- /dev/null',
        '+++ b/n.txt',
        '@@ -0,0 +1,2 @@',
        '+x',
        '+z',
      ),
    );
  });

  it('new file: partial discard/unstage is a modification of the existing file', () => {
    for (const mode of ['unstage', 'discard', 'revert'] as const) {
      expect(
        okOf(PatchAlgebra.build(created, sel(created, [{ index: 0, lines: [1] }]), mode)),
      ).toBe(
        lines(
          'diff --git a/n.txt b/n.txt',
          '--- a/n.txt',
          '+++ b/n.txt',
          '@@ -1,2 +1,3 @@',
          ' x',
          '+y',
          ' z',
        ),
      );
    }
  });

  it('new empty file: whole selection with hunks: []', () => {
    const empty = fd(lines('diff --git a/e b/e', 'new file mode 100644', 'index 0000000..e69de29'));
    expect(empty.status).toBe('A');
    expect(okOf(PatchAlgebra.build(empty, sel(empty, []), 'stage'))).toBe(
      lines('diff --git a/e b/e', 'new file mode 100644'),
    );
  });

  const deleted = fd(
    lines(
      'diff --git a/d.txt b/d.txt',
      'deleted file mode 100755',
      'index 1111111..0000000',
      '--- a/d.txt',
      '+++ /dev/null',
      '@@ -1,3 +0,0 @@',
      '-x',
      '-y',
      '-z',
    ),
  );

  it('deleted file: whole selection deletes it', () => {
    expect(okOf(PatchAlgebra.build(deleted, sel(deleted, [{ index: 0 }]), 'stage'))).toBe(
      lines(
        'diff --git a/d.txt b/d.txt',
        'deleted file mode 100755',
        '--- a/d.txt',
        '+++ /dev/null',
        '@@ -1,3 +0,0 @@',
        '-x',
        '-y',
        '-z',
      ),
    );
  });

  it('deleted file: partial stage is a modification', () => {
    expect(
      okOf(PatchAlgebra.build(deleted, sel(deleted, [{ index: 0, lines: [0] }]), 'stage')),
    ).toBe(
      lines(
        'diff --git a/d.txt b/d.txt',
        '--- a/d.txt',
        '+++ b/d.txt',
        '@@ -1,3 +1,2 @@',
        '-x',
        ' y',
        ' z',
      ),
    );
  });

  it('deleted file: partial unstage/discard keeps the deletion header', () => {
    for (const mode of ['unstage', 'discard', 'revert'] as const) {
      const patch = okOf(
        PatchAlgebra.build(deleted, sel(deleted, [{ index: 0, lines: [1] }]), mode),
      );
      expect(patch).toBe(
        lines(
          'diff --git a/d.txt b/d.txt',
          'deleted file mode 100755',
          '--- a/d.txt',
          '+++ /dev/null',
          '@@ -1 +0,0 @@',
          '-y',
        ),
      );
      expect(textOf(applyPatch(contentOf(''), patch, { reverse: true }))).toBe('y\n');
    }
  });

  const renamed = fd(
    lines(
      'diff --git a/old name.txt b/new name.txt',
      'similarity index 80%',
      'rename from old name.txt',
      'rename to new name.txt',
      'index 1111111..2222222 100644',
      '--- a/old name.txt\t',
      '+++ b/new name.txt\t',
      '@@ -1,3 +1,3 @@',
      ' a',
      '-b',
      '+B',
      ' c',
    ),
  );

  it('rename: whole selection keeps the rename headers and tab-terminated names', () => {
    expect(renamed.status).toBe('R');
    expect(renamed.origPath).toBe('old name.txt');
    const expected = lines(
      'diff --git a/old name.txt b/new name.txt',
      'similarity index 80%',
      'rename from old name.txt',
      'rename to new name.txt',
      '--- a/old name.txt\t',
      '+++ b/new name.txt\t',
      '@@ -1,3 +1,3 @@',
      ' a',
      '-b',
      '+B',
      ' c',
    );
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(renamed, sel(renamed, [{ index: 0 }]), mode))).toBe(expected);
    }
  });

  it('rename: partial stage still renames; partial discard modifies the new name', () => {
    const stage = okOf(
      PatchAlgebra.build(renamed, sel(renamed, [{ index: 0, lines: [2] }]), 'stage'),
    );
    expect(stage).toContain('rename from old name.txt\nrename to new name.txt\n');
    expect(stage).toContain(lines('@@ -1,3 +1,4 @@', ' a', ' b', '+B', ' c'));
    const discard = okOf(
      PatchAlgebra.build(renamed, sel(renamed, [{ index: 0, lines: [2] }]), 'discard'),
    );
    expect(discard).toBe(
      lines(
        'diff --git a/new name.txt b/new name.txt',
        '--- a/new name.txt\t',
        '+++ b/new name.txt\t',
        '@@ -1,2 +1,3 @@',
        ' a',
        '+B',
        ' c',
      ),
    );
  });

  it('pure rename: selected with hunks: []', () => {
    const pure = fd(
      lines('diff --git a/a b/b', 'similarity index 100%', 'rename from a', 'rename to b'),
    );
    expect(okOf(PatchAlgebra.build(pure, sel(pure, []), 'stage'))).toBe(
      lines('diff --git a/a b/b', 'similarity index 100%', 'rename from a', 'rename to b'),
    );
    expect(okOf(PatchAlgebra.build(pure, sel(pure, []), 'unstage'))).toBe(
      lines('diff --git a/a b/b', 'similarity index 100%', 'rename from a', 'rename to b'),
    );
  });

  const copied = fd(
    lines(
      'diff --git a/src.txt b/dst.txt',
      'similarity index 90%',
      'copy from src.txt',
      'copy to dst.txt',
      '--- a/src.txt',
      '+++ b/dst.txt',
      '@@ -1,2 +1,2 @@',
      ' a',
      '-b',
      '+c',
    ),
  );

  it('copy: whole stage is a copy; whole revert/unstage/discard is Unsupported', () => {
    expect(okOf(PatchAlgebra.build(copied, sel(copied, [{ index: 0 }]), 'stage'))).toContain(
      'copy from src.txt\ncopy to dst.txt\n',
    );
    for (const mode of ['unstage', 'discard', 'revert'] as const) {
      expect(errOf(PatchAlgebra.build(copied, sel(copied, [{ index: 0 }]), mode))).toEqual({
        code: 'Unsupported',
        key: 'patch.reverseCopy',
      });
    }
  });

  it('copy: partial revert modifies the copy', () => {
    const patch = okOf(
      PatchAlgebra.build(copied, sel(copied, [{ index: 0, lines: [1] }]), 'revert'),
    );
    expect(patch).toBe(
      lines(
        'diff --git a/dst.txt b/dst.txt',
        '--- a/dst.txt',
        '+++ b/dst.txt',
        '@@ -1,3 +1,2 @@',
        ' a',
        '-b',
        ' c',
      ),
    );
  });

  it('a file with a mode change but no other change, selected with no hunks, works in every mode', () => {
    const f: FileDiff = { ...modeChange, hunks: [] };
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(f, sel(f, []), mode))).toBe(
        lines('diff --git a/run.sh b/run.sh', 'old mode 100644', 'new mode 100755'),
      );
    }
  });

  it('a rename or copy record without origPath and without hunks has no change to apply', () => {
    // `git apply` rejects a bare `diff --git` header ("No valid patches in input").
    for (const status of ['R', 'C'] as const) {
      const f: FileDiff = { ...simple, status, hunks: [] };
      expect(errOf(PatchAlgebra.build(f, sel(f, []), 'stage'))).toEqual({
        code: 'InvalidArgument',
        key: 'patch.emptySelection',
      });
      const withModes: FileDiff = { ...f, modeOld: '100644', modeNew: '100755' };
      expect(okOf(PatchAlgebra.build(withModes, sel(withModes, []), 'stage'))).toBe(
        lines('diff --git a/f.txt b/f.txt', 'old mode 100644', 'new mode 100755'),
      );
    }
  });

  it('deleted empty file: whole selection with hunks: [] in every mode', () => {
    const empty = fd(
      lines('diff --git a/e b/e', 'deleted file mode 100644', 'index e69de29..0000000'),
    );
    expect(empty.status).toBe('D');
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(empty, sel(empty, []), mode))).toBe(
        lines('diff --git a/e b/e', 'deleted file mode 100644'),
      );
    }
  });

  it('a modification without hunks and without a mode change is an empty selection', () => {
    const noHunks: FileDiff = { ...simple, hunks: [] };
    expect(noHunks.modeOld).toBe(noHunks.modeNew);
    expect(errOf(PatchAlgebra.build(noHunks, sel(noHunks, []), 'stage')).key).toBe(
      'patch.emptySelection',
    );
    // A mode is a change only when both sides are known and differ.
    const oldOnly = fd(lines('diff --git a/m b/m', 'old mode 100644'));
    expect(oldOnly.modeNew).toBeUndefined();
    expect(errOf(PatchAlgebra.build(oldOnly, sel(oldOnly, []), 'discard')).key).toBe(
      'patch.emptySelection',
    );
    const newOnly = fd(lines('diff --git a/m b/m', 'new mode 100755'));
    expect(newOnly.modeOld).toBeUndefined();
    expect(errOf(PatchAlgebra.build(newOnly, sel(newOnly, []), 'stage')).key).toBe(
      'patch.emptySelection',
    );
  });

  it('copy: partial stage keeps the copy header and patches the source content', () => {
    expect(okOf(PatchAlgebra.build(copied, sel(copied, [{ index: 0, lines: [2] }]), 'stage'))).toBe(
      lines(
        'diff --git a/src.txt b/dst.txt',
        'similarity index 90%',
        'copy from src.txt',
        'copy to dst.txt',
        '--- a/src.txt',
        '+++ b/dst.txt',
        '@@ -1,2 +1,3 @@',
        ' a',
        ' b',
        '+c',
      ),
    );
    const pure = fd(
      lines('diff --git a/a b/b', 'similarity index 100%', 'copy from a', 'copy to b'),
    );
    expect(okOf(PatchAlgebra.build(pure, sel(pure, []), 'stage'))).toBe(
      lines('diff --git a/a b/b', 'similarity index 100%', 'copy from a', 'copy to b'),
    );
    expect(errOf(PatchAlgebra.build(pure, sel(pure, []), 'unstage')).key).toBe('patch.reverseCopy');
  });

  it('copy record without origPath: a whole selection renders as a modification', () => {
    const f: FileDiff = { ...simple, status: 'C' };
    for (const mode of patchModes) {
      expect(okOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), mode))).toBe(
        PatchAlgebra.renderFileDiff(f),
      );
    }
  });

  it('rename with a mode change: only a whole selection carries the modes', () => {
    const f = fd(
      lines(
        'diff --git a/old.sh b/new.sh',
        'old mode 100644',
        'new mode 100755',
        'similarity index 80%',
        'rename from old.sh',
        'rename to new.sh',
        '--- a/old.sh',
        '+++ b/new.sh',
        '@@ -1,2 +1,2 @@',
        ' a',
        '-b',
        '+B',
      ),
    );
    const whole = okOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), 'stage'));
    expect(whole).toContain('old mode 100644\nnew mode 100755\nsimilarity index 80%\n');
    const partialStage = okOf(PatchAlgebra.build(f, sel(f, [{ index: 0, lines: [2] }]), 'stage'));
    expect(partialStage).toBe(
      lines(
        'diff --git a/old.sh b/new.sh',
        'similarity index 80%',
        'rename from old.sh',
        'rename to new.sh',
        '--- a/old.sh',
        '+++ b/new.sh',
        '@@ -1,2 +1,3 @@',
        ' a',
        ' b',
        '+B',
      ),
    );
    const partialUnstage = okOf(
      PatchAlgebra.build(f, sel(f, [{ index: 0, lines: [1] }]), 'unstage'),
    );
    expect(partialUnstage).toBe(
      lines(
        'diff --git a/new.sh b/new.sh',
        '--- a/new.sh',
        '+++ b/new.sh',
        '@@ -1,3 +1,2 @@',
        ' a',
        '-b',
        ' B',
      ),
    );
  });

  it('listing every change line explicitly is the same as selecting the hunk whole', () => {
    for (const mode of patchModes) {
      const explicit = PatchAlgebra.build(
        modeChange,
        sel(modeChange, [{ index: 0, lines: [1, 2] }]),
        mode,
      );
      expect(explicit).toEqual(
        PatchAlgebra.build(modeChange, sel(modeChange, [{ index: 0 }]), mode),
      );
      expect(okOf(explicit)).toContain('old mode 100644\nnew mode 100755\n');
    }
  });

  it('Unsupported errors name the file in their details', () => {
    const binary = PatchAlgebra.build(
      { ...simple, binary: true },
      sel(simple, [{ index: 0 }]),
      'stage',
    );
    if (binary.ok) throw new Error('expected Err');
    expect(binary.error.details).toEqual({ path: 'f.txt' });
    const typeChange = PatchAlgebra.build(
      { ...simple, status: 'T' },
      sel(simple, [{ index: 0 }]),
      'stage',
    );
    if (typeChange.ok) throw new Error('expected Err');
    expect(typeChange.error.details).toEqual({ path: 'f.txt', status: 'T' });
  });
});

describe('build: huge input', () => {
  // One hunk replacing 150 000 lines by 150 000 others (git order: the deletions, then the
  // additions). Runs of 10^5+ lines are above the engine's limit for spread arguments, so any
  // `push(...lines)` in build, reverse or the patch parser would overflow the call stack.
  // Multi-megabyte values are compared as booleans: a failing deep diff would take minutes.
  const half = 150_000;
  const dels = Array.from({ length: half }, (_, i) => `-old ${String(i)}`);
  const adds = Array.from({ length: half }, (_, i) => `+new ${String(i)}`);
  const header = `@@ -1,${String(half)} +1,${String(half)} @@`;
  const text = ['diff --git a/big b/big', '--- a/big', '+++ b/big', header, ...dels, ...adds]
    .map((l) => `${l}\n`)
    .join('');
  const oldContent = contentOf(dels.map((l) => `${l.slice(1)}\n`).join(''));
  const same = (a: string, b: string): void => {
    expect(a.length).toBe(b.length);
    expect(a === b).toBe(true);
  };

  it('builds, applies and reverses a 300 000-line selection', () => {
    const f = fd(text);
    // Every other deletion (positions 0, 2, 4, ...); no addition.
    const picks = Array.from({ length: half / 2 }, (_, i) => i * 2);
    const patch = okOf(PatchAlgebra.build(f, sel(f, [{ index: 0, lines: picks }]), 'stage'));
    const patchLines = patch.split('\n');
    expect(patchLines[3]).toBe(`@@ -1,${String(half)} +1,${String(half / 2)} @@`);
    expect(patchLines.filter((l) => l.startsWith('-old')).length).toBe(half / 2);
    expect(patchLines.filter((l) => l.startsWith('+')).length).toBe(1); // the +++ line only
    const after = applyPatch(oldContent, patch);
    expect(after.lines.length).toBe(half / 2);
    expect(after.lines[0]).toBe('old 1');
    expect(after.lines[after.lines.length - 1]).toBe(`old ${String(half - 1)}`);
    const reversed = okOf(PatchAlgebra.reverse(patch));
    expect(reversed.split('\n')[3]).toBe(`@@ -1,${String(half / 2)} +1,${String(half)} @@`);
    same(textOf(applyPatch(after, reversed)), textOf(oldContent));
  });

  it('renders and reverses the whole 300 000-line diff', () => {
    const f = fd(text);
    const whole = okOf(PatchAlgebra.build(f, sel(f, [{ index: 0 }]), 'discard'));
    same(whole, PatchAlgebra.renderFileDiff(f));
    same(whole, text);
    const reversed = okOf(PatchAlgebra.reverse(whole));
    const reversedLines = reversed.split('\n');
    expect(reversedLines[3]).toBe(header);
    expect(reversedLines[4]).toBe('-new 0');
    expect(reversedLines[4 + half]).toBe('+old 0');
    same(okOf(PatchAlgebra.reverse(reversed)), whole);
    same(
      textOf(applyPatch(contentOf(adds.map((l) => `${l.slice(1)}\n`).join('')), reversed)),
      textOf(oldContent),
    );
  });
});
