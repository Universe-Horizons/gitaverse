/**
 * Myers O(ND) shortest-edit-script over integer token ids. Common prefix and suffix are trimmed first; if the edit
 * distance of the remainder exceeds `maxEdits` the whole remainder is reported as one replacement (coarse but
 * always valid) to bound memory (O(D^2) trace).
 */

export type EditOp = 'equal' | 'del' | 'add';

export interface EditRun {
  readonly op: EditOp;
  /** Start in the first sequence; for an `add` run, the position in `a` where the insertion happens. */
  readonly aStart: number;
  /** Start in the second sequence; for a `del` run, the position in `b` where the deletion happens. */
  readonly bStart: number;
  readonly length: number;
}

export const DEFAULT_MAX_EDITS = 2000;

/** Whether a run of `op` starting at (aStart, bStart) directly continues `last` on the side(s) `op` consumes. */
function continues(last: EditRun, op: EditOp, aStart: number, bStart: number): boolean {
  const aNext = last.aStart + last.length === aStart;
  const bNext = last.bStart + last.length === bStart;
  if (op === 'equal') return aNext && bNext;
  return op === 'del' ? aNext : bNext;
}

function pushRun(
  runs: EditRun[],
  op: EditOp,
  aStart: number,
  bStart: number,
  length: number,
): void {
  if (length <= 0) return;
  const last = runs[runs.length - 1];
  if (last?.op === op && continues(last, op, aStart, bStart)) {
    runs[runs.length - 1] = {
      op,
      aStart: last.aStart,
      bStart: last.bStart,
      length: last.length + length,
    };
    return;
  }
  runs.push({ op, aStart, bStart, length });
}

/** Returns merged runs covering both sequences; dels precede adds inside a changed region. */
export function myersDiff(
  a: Int32Array,
  b: Int32Array,
  maxEdits: number = DEFAULT_MAX_EDITS,
): readonly EditRun[] {
  const n = a.length;
  const m = b.length;
  let prefix = 0;
  while (prefix < n && prefix < m && a[prefix] === b[prefix]) prefix += 1;
  let suffix = 0;
  while (suffix < n - prefix && suffix < m - prefix && a[n - 1 - suffix] === b[m - 1 - suffix])
    suffix += 1;

  const runs: EditRun[] = [];
  pushRun(runs, 'equal', 0, 0, prefix);
  const aEnd = n - suffix;
  const bEnd = m - suffix;
  const middle = middleDiff(a, b, prefix, aEnd, prefix, bEnd, maxEdits);
  for (const r of middle) pushRun(runs, r.op, r.aStart, r.bStart, r.length);
  pushRun(runs, 'equal', aEnd, bEnd, suffix);
  return runs;
}

function middleDiff(
  a: Int32Array,
  b: Int32Array,
  aLo: number,
  aHi: number,
  bLo: number,
  bHi: number,
  maxEdits: number,
): readonly EditRun[] {
  const n = aHi - aLo;
  const m = bHi - bLo;
  if (n === 0 && m === 0) return [];
  if (n === 0) return [{ op: 'add', aStart: aLo, bStart: bLo, length: m }];
  if (m === 0) return [{ op: 'del', aStart: aLo, bStart: bLo, length: n }];

  const max = Math.min(n + m, maxEdits);
  const offset = max + 1;
  const v = new Int32Array(2 * max + 3);
  const trace: Int32Array[] = [];
  let found = -1;
  for (let d = 0; d <= max && found < 0; d += 1) {
    trace.push(v.slice(offset - d - 1, offset + d + 2));
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && (v[offset + k - 1] ?? 0) < (v[offset + k + 1] ?? 0)))
        x = v[offset + k + 1] ?? 0;
      else x = (v[offset + k - 1] ?? 0) + 1;
      let y = x - k;
      while (x < n && y < m && a[aLo + x] === b[bLo + y]) {
        x += 1;
        y += 1;
      }
      v[offset + k] = x;
      if (x >= n && y >= m) {
        found = d;
        break;
      }
    }
  }
  if (found < 0) {
    return [
      { op: 'del', aStart: aLo, bStart: bLo, length: n },
      { op: 'add', aStart: aHi, bStart: bLo, length: m },
    ];
  }

  // Backtrack through the saved frontiers. trace[d] holds v as it was before round d, indexed from k = -d - 1.
  const reversed: EditRun[] = [];
  const emit = (op: EditOp, aStart: number, bStart: number, length: number): void => {
    if (length > 0) reversed.push({ op, aStart, bStart, length });
  };
  let x = n;
  let y = m;
  for (let d = found; d >= 0; d -= 1) {
    const k = x - y;
    if (d === 0) {
      emit('equal', aLo, bLo, x);
      break;
    }
    const prev = trace[d];
    if (prev === undefined) break;
    const at = (kk: number): number => prev[kk + d + 1] ?? 0;
    const down = k === -d || (k !== d && at(k - 1) < at(k + 1));
    const prevK = down ? k + 1 : k - 1;
    const prevX = at(prevK);
    const prevY = prevX - prevK;
    const midX = down ? prevX : prevX + 1;
    const midY = midX - k;
    // Snake from (midX, midY) to (x, y).
    emit('equal', aLo + midX, bLo + midY, x - midX);
    if (down) emit('add', aLo + prevX, bLo + prevY, 1);
    else emit('del', aLo + prevX, bLo + prevY, 1);
    x = prevX;
    y = prevY;
  }
  return reverseRuns(reversed);
}

function reverseRuns(reversed: readonly EditRun[]): EditRun[] {
  // Runs were pushed backwards, so each carries its own start offsets; reorder and re-merge in forward order, with
  // dels before adds inside a changed region (the backtrack can interleave them).
  const forward = [...reversed].reverse();
  const out: EditRun[] = [];
  let i = 0;
  while (i < forward.length) {
    const r = forward[i];
    if (r === undefined) break;
    if (r.op === 'equal') {
      pushRun(out, 'equal', r.aStart, r.bStart, r.length);
      i += 1;
      continue;
    }
    const dels: EditRun[] = [];
    const adds: EditRun[] = [];
    while (i < forward.length) {
      const c = forward[i];
      if (c === undefined || c.op === 'equal') break;
      (c.op === 'del' ? dels : adds).push(c);
      i += 1;
    }
    for (const d of dels) pushRun(out, 'del', d.aStart, d.bStart, d.length);
    for (const a of adds) pushRun(out, 'add', a.aStart, a.bStart, a.length);
  }
  return out;
}
