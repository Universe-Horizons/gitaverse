/**
 * A small line diff (LCS) and unified-hunk builder for the fakes and arbitraries. Correct, not
 * fast: inputs whose line-count product exceeds `maxCells` degrade to "delete all, add all".
 */
import type { DiffLine, Hunk } from '@git-averse/domain';

/**
 * One line of an edit script; `text` excludes the LF but keeps the CR of a CRLF line, as git
 * prints it (and as `PatchAlgebra` expects: patches are written byte for byte).
 */
export interface EditLine {
  readonly kind: 'context' | 'add' | 'del';
  readonly text: string;
  /** This line is the last of its side and has no terminator. */
  readonly noNewline?: boolean;
}

/** Lines of `text`; `last` tells whether the final line lacks a terminator. */
export function splitLines(text: string): {
  readonly lines: readonly string[];
  readonly noNewline: boolean;
} {
  if (text === '') return { lines: [], noNewline: false };
  const parts = text.split('\n');
  const noNewline = parts[parts.length - 1] !== '';
  if (!noNewline) parts.pop();
  return { lines: parts, noNewline };
}

const maxCells = 4_000_000;

/** Edit script turning `a` into `b` (deletions before additions within a change). */
export function editScript(
  a: readonly string[],
  b: readonly string[],
): readonly ('context' | 'add' | 'del')[] {
  const n = a.length;
  const m = b.length;
  if (n * m > maxCells) {
    return [...Array<'del'>(n).fill('del'), ...Array<'add'>(m).fill('add')];
  }
  // lcs[i * (m + 1) + j] = LCS length of a[i..] and b[j..].
  const w = m + 1;
  const lcs = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      lcs[i * w + j] =
        a[i] === b[j]
          ? (lcs[(i + 1) * w + j + 1] ?? 0) + 1
          : Math.max(lcs[(i + 1) * w + j] ?? 0, lcs[i * w + j + 1] ?? 0);
    }
  }
  const ops: ('context' | 'add' | 'del')[] = [];
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) {
      ops.push('context');
      i++;
      j++;
    } else if (j >= m || (i < n && (lcs[(i + 1) * w + j] ?? 0) >= (lcs[i * w + j + 1] ?? 0))) {
      ops.push('del');
      i++;
    } else {
      ops.push('add');
      j++;
    }
  }
  return ops;
}

/**
 * Full-file edit lines from old and new text. `key` maps a line to what is compared (e.g. with
 * whitespace removed for `--ignore-all-space`); the original text is kept in the output.
 */
export function diffTexts(
  oldText: string,
  newText: string,
  key: (line: string) => string = (l) => l,
): readonly EditLine[] {
  const a = splitLines(oldText);
  const b = splitLines(newText);
  // A missing final newline makes the last line differ from the same text with one.
  const keyA = a.lines.map((l, i) =>
    a.noNewline && i === a.lines.length - 1 ? `${key(l)}\u0000` : key(l),
  );
  const keyB = b.lines.map((l, i) =>
    b.noNewline && i === b.lines.length - 1 ? `${key(l)}\u0000` : key(l),
  );
  const ops = editScript(keyA, keyB);
  const out: EditLine[] = [];
  let i = 0;
  let j = 0;
  for (const op of ops) {
    if (op === 'context' || op === 'del') {
      const text = a.lines[i] ?? '';
      const last = i === a.lines.length - 1 && a.noNewline;
      if (op === 'context') j++;
      i++;
      const lastNew = op === 'context' && j === b.lines.length && b.noNewline;
      out.push({ kind: op, text, ...(last || lastNew ? { noNewline: true } : {}) });
    } else {
      const text = b.lines[j] ?? '';
      const last = j === b.lines.length - 1 && b.noNewline;
      j++;
      out.push({ kind: 'add', text, ...(last ? { noNewline: true } : {}) });
    }
  }
  return out;
}

/** Groups an edit script into unified hunks with `context` lines around each change. */
export function buildHunks(lines: readonly EditLine[], context: number): readonly Hunk[] {
  const ctx = Math.max(0, Math.floor(context));
  const changed: number[] = [];
  lines.forEach((l, i) => {
    if (l.kind !== 'context') changed.push(i);
  });
  if (changed.length === 0) return [];
  // Ranges [start, end) of edit lines, merged when the context of two changes overlaps or touches.
  const ranges: [number, number][] = [];
  for (const i of changed) {
    const start = Math.max(0, i - ctx);
    const end = Math.min(lines.length, i + ctx + 1);
    const prev = ranges[ranges.length - 1];
    if (prev !== undefined && start <= prev[1]) prev[1] = Math.max(prev[1], end);
    else ranges.push([start, end]);
  }
  // Line numbers before each edit line.
  const oldBefore: number[] = [];
  const newBefore: number[] = [];
  let o = 0;
  let n = 0;
  for (const l of lines) {
    oldBefore.push(o);
    newBefore.push(n);
    if (l.kind !== 'add') o++;
    if (l.kind !== 'del') n++;
  }
  const hunks: Hunk[] = [];
  for (const [start, end] of ranges) {
    const body: DiffLine[] = [];
    let oldNo = oldBefore[start] ?? 0;
    let newNo = newBefore[start] ?? 0;
    let oldLines = 0;
    let newLines = 0;
    for (let k = start; k < end; k++) {
      const l = lines[k];
      if (l === undefined) continue;
      const extra = l.noNewline === true ? { noNewline: true } : {};
      if (l.kind === 'context') {
        oldNo++;
        newNo++;
        oldLines++;
        newLines++;
        body.push({ kind: 'context', text: l.text, oldNo, newNo, ...extra });
      } else if (l.kind === 'del') {
        oldNo++;
        oldLines++;
        body.push({ kind: 'del', text: l.text, oldNo, ...extra });
      } else {
        newNo++;
        newLines++;
        body.push({ kind: 'add', text: l.text, newNo, ...extra });
      }
    }
    const first = oldBefore[start] ?? 0;
    const firstNew = newBefore[start] ?? 0;
    hunks.push({
      header: {
        // git: a side with no lines starts at the line before the hunk (0 at the top).
        oldStart: oldLines === 0 ? first : first + 1,
        oldLines,
        newStart: newLines === 0 ? firstNew : firstNew + 1,
        newLines,
      },
      lines: body,
    });
  }
  return hunks;
}

/**
 * Renders hunks as unified-diff text (`@@ ... @@` headers, `+`/`-`/space markers). Line texts
 * carry their own CR, so every line ends with LF, as in git's output.
 */
export function renderHunks(hunks: readonly Hunk[]): string {
  let out = '';
  for (const h of hunks) {
    const range = (start: number, count: number): string =>
      count === 1 ? String(start) : `${String(start)},${String(count)}`;
    const section = h.header.section === undefined ? '' : ` ${h.header.section}`;
    out += `@@ -${range(h.header.oldStart, h.header.oldLines)} +${range(h.header.newStart, h.header.newLines)} @@${section}\n`;
    for (const l of h.lines) {
      const marker = l.kind === 'context' ? ' ' : l.kind === 'add' ? '+' : '-';
      out += `${marker}${l.text}\n${l.noNewline === true ? '\\ No newline at end of file\n' : ''}`;
    }
  }
  return out;
}
