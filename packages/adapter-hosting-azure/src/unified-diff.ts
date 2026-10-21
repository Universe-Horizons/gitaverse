/**
 * Unified diff of a changed file, produced locally because Azure DevOps has no endpoint that
 * returns a pull request as a patch (it lists changed items; contents come from the Items API).
 *
 * Line-based Myers diff with a bounded edit distance (a larger change is reported as one
 * replacement hunk, which is always valid). Lines keep their terminators during comparison, so
 * an added final newline or a CRLF/LF change shows up as a change, like in git.
 */

/** What happened to a file between the two versions. */
export type FileChangeKind = 'add' | 'delete' | 'edit' | 'rename';

/** One changed file with both contents (`undefined` on the side that does not exist). */
export interface FileChange {
  readonly kind: FileChangeKind;
  /** Path in the new version (the old one for deletions); repository-relative, `/`-separated. */
  readonly path: string;
  /** Path in the old version of a rename. */
  readonly oldPath?: string;
  readonly oldContent?: Uint8Array;
  readonly newContent?: Uint8Array;
}

/** Context lines around each change. */
export const contextLines = 3;
/** Edit distance above which the whole file is one replacement. */
export const maxEditDistance = 1500;

type Op = 0 | 1 | 2; // 0 equal, 1 delete (old only), 2 add (new only)

/** Splits into lines that keep their terminator; the last one may lack it. */
export function splitLines(text: string): readonly string[] {
  const out: string[] = [];
  let start = 0;
  for (;;) {
    const i = text.indexOf('\n', start);
    if (i < 0) break;
    out.push(text.slice(start, i + 1));
    start = i + 1;
  }
  if (start < text.length) out.push(text.slice(start));
  return out;
}

function intern(lines: readonly string[], table: Map<string, number>): Int32Array {
  const ids = new Int32Array(lines.length);
  lines.forEach((l, i) => {
    let id = table.get(l);
    if (id === undefined) {
      id = table.size;
      table.set(l, id);
    }
    ids[i] = id;
  });
  return ids;
}

/** Myers shortest edit script of the middle part; `undefined` when it needs more than `max` edits. */
function myers(a: Int32Array, b: Int32Array, max: number): Op[] | undefined {
  const n = a.length;
  const m = b.length;
  if (n === 0) return new Array<Op>(m).fill(2);
  if (m === 0) return new Array<Op>(n).fill(1);
  const limit = Math.min(max, n + m);
  const offset = limit + 1;
  const v = new Int32Array(2 * limit + 3);
  const trace: Int32Array[] = [];
  let found = -1;
  for (let d = 0; d <= limit && found < 0; d++) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      const down = k === -d || (k !== d && (v[offset + k - 1] ?? 0) < (v[offset + k + 1] ?? 0));
      if (down) x = v[offset + k + 1] ?? 0;
      else x = (v[offset + k - 1] ?? 0) + 1;
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x++;
        y++;
      }
      v[offset + k] = x;
      if (x >= n && y >= m) {
        found = d;
        break;
      }
    }
  }
  if (found < 0) return undefined;
  // Backtrack through the saved frontiers (trace[d] holds the state before round d).
  const ops: Op[] = [];
  let x = n;
  let y = m;
  for (let d = found; d > 0; d--) {
    const frame = trace[d];
    if (frame === undefined) return undefined;
    const k = x - y;
    const down =
      k === -d || (k !== d && (frame[offset + k - 1] ?? 0) < (frame[offset + k + 1] ?? 0));
    const prevK = down ? k + 1 : k - 1;
    const prevX = frame[offset + prevK] ?? 0;
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) {
      ops.push(0);
      x--;
      y--;
    }
    ops.push(down ? 2 : 1);
    x = prevX;
    y = prevY;
  }
  while (x > 0 && y > 0) {
    ops.push(0);
    x--;
    y--;
  }
  return ops.reverse();
}

/** Edit script of two token sequences (prefix/suffix trimmed first). */
export function editScript(a: Int32Array, b: Int32Array, max = maxEditDistance): readonly Op[] {
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) prefix++;
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix++;
  }
  const ma = a.subarray(prefix, a.length - suffix);
  const mb = b.subarray(prefix, b.length - suffix);
  const middle = myers(ma, mb, max) ?? [
    ...new Array<Op>(ma.length).fill(1),
    ...new Array<Op>(mb.length).fill(2),
  ];
  return [...new Array<Op>(prefix).fill(0), ...middle, ...new Array<Op>(suffix).fill(0)];
}

function range(start: number, count: number): string {
  // Git's convention: an empty range starts at the line before it.
  const s = count === 0 ? Math.max(0, start - 1) : start;
  return count === 1 ? `${s}` : `${s},${count}`;
}

function bodyLines(prefix: string, line: string, out: string[]): void {
  if (line.endsWith('\n')) out.push(`${prefix}${line.slice(0, -1)}`);
  else {
    out.push(`${prefix}${line}`);
    out.push('\\ No newline at end of file');
  }
}

/** Hunks (`@@ … @@` blocks) turning `oldLines` into `newLines`; empty when identical. */
export function hunks(oldLines: readonly string[], newLines: readonly string[]): readonly string[] {
  const table = new Map<string, number>();
  const ops = editScript(intern(oldLines, table), intern(newLines, table));
  // Positions (0-based) in old/new before each op.
  const oldPos: number[] = [];
  const newPos: number[] = [];
  let oi = 0;
  let ni = 0;
  for (const op of ops) {
    oldPos.push(oi);
    newPos.push(ni);
    if (op !== 2) oi++;
    if (op !== 1) ni++;
  }
  const out: string[] = [];
  let i = 0;
  while (i < ops.length) {
    if (ops[i] === 0) {
      i++;
      continue;
    }
    // Start of a change group: extend while the gap of equal ops is within 2 * context.
    const from = Math.max(0, i - contextLines);
    let end = i;
    let j = i;
    while (j < ops.length) {
      if (ops[j] !== 0) {
        end = j;
        j++;
        continue;
      }
      let gap = 0;
      while (j + gap < ops.length && ops[j + gap] === 0) gap++;
      if (j + gap >= ops.length || gap > 2 * contextLines) break;
      j += gap;
    }
    const to = Math.min(ops.length, end + 1 + contextLines);
    const lines: string[] = [];
    let oldCount = 0;
    let newCount = 0;
    for (let p = from; p < to; p++) {
      const op = ops[p];
      if (op === 0) {
        bodyLines(' ', oldLines[oldPos[p] ?? 0] ?? '', lines);
        oldCount++;
        newCount++;
      } else if (op === 1) {
        bodyLines('-', oldLines[oldPos[p] ?? 0] ?? '', lines);
        oldCount++;
      } else {
        bodyLines('+', newLines[newPos[p] ?? 0] ?? '', lines);
        newCount++;
      }
    }
    out.push(
      `@@ -${range((oldPos[from] ?? 0) + 1, oldCount)} +${range((newPos[from] ?? 0) + 1, newCount)} @@`,
      ...lines,
    );
    i = to;
  }
  return out;
}

/** Whether the bytes look binary (a NUL in the first 8000 bytes, as git decides). */
export function isBinary(bytes: Uint8Array | undefined): boolean {
  if (bytes === undefined) return false;
  const n = Math.min(bytes.length, 8000);
  for (let i = 0; i < n; i++) if (bytes[i] === 0) return true;
  return false;
}

/** Quotes a path the way git does for names with control characters, `"` or `\`. */
export function quotePath(path: string): string {
  // eslint-disable-next-line no-control-regex -- git quotes exactly these characters
  if (!/[\u0000-\u001f"\\\u007f]/.test(path)) return path;
  let out = '"';
  for (const ch of path) {
    const c = ch.codePointAt(0) ?? 0;
    if (ch === '"') out += '\\"';
    else if (ch === '\\') out += '\\\\';
    else if (ch === '\n') out += '\\n';
    else if (ch === '\t') out += '\\t';
    else if (c < 0x20 || c === 0x7f) out += `\\${c.toString(8).padStart(3, '0')}`;
    else out += ch;
  }
  return `${out}"`;
}

function labelled(prefix: 'a' | 'b', path: string): string {
  const q = quotePath(`${prefix}/${path}`);
  // Git terminates names containing spaces with a tab so patch readers find the end.
  return path.includes(' ') ? `${q}\t` : q;
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

/** The `diff --git` section of one changed file. */
export function formatFileDiff(change: FileChange): string {
  const oldPath = change.oldPath ?? change.path;
  const lines: string[] = [
    `diff --git ${quotePath(`a/${oldPath}`)} ${quotePath(`b/${change.path}`)}`,
  ];
  if (change.kind === 'add') lines.push('new file mode 100644');
  if (change.kind === 'delete') lines.push('deleted file mode 100644');
  const same =
    change.oldContent !== undefined &&
    change.newContent !== undefined &&
    sameBytes(change.oldContent, change.newContent);
  if (change.kind === 'rename') {
    lines.push(`similarity index ${same ? '100' : '50'}%`);
    lines.push(`rename from ${quotePath(oldPath)}`, `rename to ${quotePath(change.path)}`);
  }
  const oldSide = change.kind === 'add' ? '/dev/null' : labelled('a', oldPath);
  const newSide = change.kind === 'delete' ? '/dev/null' : labelled('b', change.path);
  if (isBinary(change.oldContent) || isBinary(change.newContent)) {
    if (!same) {
      lines.push(
        `Binary files ${oldSide.replace(/\t$/, '')} and ${newSide.replace(/\t$/, '')} differ`,
      );
    }
    return `${lines.join('\n')}\n`;
  }
  const dec = new TextDecoder('utf-8');
  const a = splitLines(change.oldContent === undefined ? '' : dec.decode(change.oldContent));
  const b = splitLines(change.newContent === undefined ? '' : dec.decode(change.newContent));
  const body = hunks(a, b);
  if (body.length > 0) lines.push(`--- ${oldSide}`, `+++ ${newSide}`, ...body);
  return `${lines.join('\n')}\n`;
}
