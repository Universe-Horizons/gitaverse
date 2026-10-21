/** Arbitrary unified diffs (with their `FileDiff`) and hunk-line selections. */
import * as fc from 'fast-check';

import type { FileDiff, HunkSelection, RepoRelativePath } from '@git-averse/domain';

import { buildHunks, diffTexts, renderHunks } from '../internal/line-diff.js';

import { arbSimplePath } from './paths.js';

/** A generated file change. */
export interface UnifiedDiffCase {
  readonly path: RepoRelativePath;
  readonly oldText: string;
  readonly newText: string;
  /** `git diff` text of the change (`diff --git` header, `---`/`+++`, hunks), applicable with `git apply`. */
  readonly text: string;
  readonly file: FileDiff;
}

/** Options of {@link arbUnifiedDiff}. */
export interface UnifiedDiffOptions {
  readonly maxLines?: number;
  /** Context lines (default 3, as git). */
  readonly context?: number;
}

const lineAlphabet = [
  'a',
  'b',
  'c',
  'foo',
  'bar',
  '',
  '  indented',
  'tab\there',
  'ünï',
  'x = 1;',
  // A CRLF line: the CR is part of the line text, as git prints it.
  'crlf\r',
];

function eolOf(text: string): FileDiff['eol'] {
  const crlf = (text.match(/\r\n/g) ?? []).length;
  const lf = (text.match(/\n/g) ?? []).length - crlf;
  if (crlf > 0 && lf > 0) return 'mixed';
  return crlf > 0 ? 'crlf' : 'lf';
}

type Op = 'keep' | 'drop' | 'change' | 'insert';

/**
 * Single-file changes: modifications (including whole-file rewrites and edits at the start or
 * end), new files and deleted files, optionally without a final newline on either side. Lines
 * come from a small alphabet so context lines repeat (the hard case for patch tools).
 */
export function arbUnifiedDiff(o: UnifiedDiffOptions = {}): fc.Arbitrary<UnifiedDiffCase> {
  const maxLines = o.maxLines ?? 30;
  const context = o.context ?? 3;
  const line = fc.constantFrom(...lineAlphabet);
  return fc
    .record({
      path: arbSimplePath,
      kind: fc.constantFrom('modify', 'modify', 'modify', 'add', 'delete'),
      old: fc.array(line, { minLength: 1, maxLength: maxLines }),
      ops: fc.array(
        fc.tuple(fc.constantFrom<Op>('keep', 'keep', 'drop', 'change', 'insert'), line),
        {
          maxLength: maxLines,
        },
      ),
      oldNoEol: fc.boolean(),
      newNoEol: fc.boolean(),
    })
    .map((g) => {
      const oldLines = g.kind === 'add' ? [] : g.old;
      let newLines: string[] = [];
      if (g.kind === 'modify') {
        oldLines.forEach((l, i) => {
          const [op, text] = g.ops[i] ?? ['keep', l];
          if (op === 'keep') newLines.push(l);
          else if (op === 'change') newLines.push(`${text}*`);
          else if (op === 'insert') newLines.push(text, l);
        });
        for (const [op, text] of g.ops.slice(oldLines.length))
          if (op === 'insert') newLines.push(text);
      } else if (g.kind === 'add') {
        newLines = g.old;
      }
      const join = (ls: readonly string[], noEol: boolean): string =>
        ls.length === 0 ? '' : ls.join('\n') + (noEol ? '' : '\n');
      return { g, oldText: join(oldLines, g.oldNoEol), newText: join(newLines, g.newNoEol) };
    })
    .filter(({ oldText, newText }) => oldText !== newText)
    .map(({ g, oldText, newText }): UnifiedDiffCase => {
      const lines = diffTexts(oldText, newText);
      const hunks = buildHunks(lines, context);
      const additions = lines.filter((l) => l.kind === 'add').length;
      const deletions = lines.filter((l) => l.kind === 'del').length;
      const added = oldText === '';
      const deleted = newText === '';
      const status = added ? 'A' : deleted ? 'D' : 'M';
      let header = `diff --git a/${g.path} b/${g.path}\n`;
      if (added) header += 'new file mode 100644\n';
      if (deleted) header += 'deleted file mode 100644\n';
      header += `--- ${added ? '/dev/null' : `a/${g.path}`}\n+++ ${deleted ? '/dev/null' : `b/${g.path}`}\n`;
      const file: FileDiff = {
        path: g.path,
        status,
        binary: false,
        additions,
        deletions,
        ...(added ? {} : { modeOld: '100644' }),
        ...(deleted ? {} : { modeNew: '100644' }),
        hunks,
        eol: eolOf(deleted ? oldText : newText),
        truncated: false,
        noNewlineAtEof: {
          old: oldText !== '' && !oldText.endsWith('\n'),
          new: newText !== '' && !newText.endsWith('\n'),
        },
      };
      return { path: g.path, oldText, newText, text: header + renderHunks(hunks), file };
    });
}

/**
 * Random selections of `fd` for `PatchAlgebra`: each hunk is left out, selected whole (no
 * `lines`) or selected partially (a subset, possibly empty, of its `add`/`del` positions).
 */
export function arbHunkSelection(fd: FileDiff): fc.Arbitrary<HunkSelection> {
  const perHunk = fd.hunks.map((h, index) => {
    const changed = h.lines.flatMap((l, i) => (l.kind === 'context' ? [] : [i]));
    return fc.oneof(
      fc.constant(undefined),
      fc.constant({ index }),
      fc.subarray(changed).map((lines) => ({ index, lines })),
    );
  });
  return fc.tuple(...perHunk).map((picked) => ({
    path: fd.path,
    hunks: picked.filter((x) => x !== undefined),
  }));
}
