import type { Oid } from '../model/index.js';

import type { GraphStoreView } from './commit-graph-store.js';
import { readEdge, type Edge, type LaneRows } from './lane-layout.js';
import type { RowLabel } from './ref-decorator.js';
import type { SyntheticRow, WipRow } from './synthetic-rows.js';
import { u16, u32 } from './typed.js';

function edgesOf(rows: LaneRows, r: number): Edge[] {
  const out: Edge[] = [];
  if (r < 0 || r >= rows.lane.length) return out;
  for (let e = u32(rows.edgeOffsets, r); e < u32(rows.edgeOffsets, r + 1); e += 1) {
    out.push(readEdge(rows.edges, e));
  }
  return out;
}

function put(line: string[], at: number, ch: string): void {
  while (line.length <= at) line.push(' ');
  line[at] = ch;
}

function finish(line: readonly string[]): string {
  return line.join('').trimEnd();
}

/**
 * The connector line drawn between row `r` and row `r + 1`. A move by more than one column is
 * drawn as `_` along the band with the slash entering the target column (`/__` leftwards,
 * `__\` rightwards).
 */
function connector(edges: readonly Edge[]): string {
  const line: string[] = [];
  // Horizontal runs first, then slashes, then verticals (verticals win on overlap).
  for (const e of edges) {
    if (e.toLane < e.fromLane)
      for (let x = 2 * e.toLane + 2; x < 2 * e.fromLane; x += 1) put(line, x, '_');
    else for (let x = 2 * e.fromLane + 1; x < 2 * e.toLane - 1; x += 1) put(line, x, '_');
  }
  for (const e of edges) {
    if (e.toLane > e.fromLane) put(line, 2 * e.toLane - 1, '\\');
    else if (e.toLane < e.fromLane) put(line, 2 * e.toLane + 1, '/');
  }
  for (const e of edges) if (e.toLane === e.fromLane) put(line, 2 * e.fromLane, '|');
  return finish(line);
}

function labelText(label: RowLabel): string {
  const base =
    label.kind === 'head'
      ? 'HEAD'
      : label.kind === 'tag'
        ? `tag: ${label.name}`
        : label.isHead
          ? `HEAD -> ${label.name}`
          : label.name;
  const grouped = label.grouped.map((g) => g.replace(/^refs\/remotes\//, ''));
  const badges = label.decorations.map(
    (d) => `[${d.kind}${d.text === undefined ? '' : `:${d.text}`}]`,
  );
  return [base, ...grouped].join(' + ') + (badges.length > 0 ? ` ${badges.join('')}` : '');
}

function wipText(row: WipRow): string {
  const parts = [`WIP ${row.isMain ? 'main worktree' : row.worktreePath}`];
  if (row.branch !== undefined) parts.push(`on ${row.branch.replace(/^refs\/heads\//, '')}`);
  if (row.counts === undefined) parts.push('(status pending)');
  else {
    const c = row.counts;
    parts.push(
      `(${c.staged} staged, ${c.unstaged} unstaged, ${c.untracked} untracked, ${c.conflicted} conflicted)`,
    );
  }
  if (row.operation !== undefined) parts.push(`[${row.operation}]`);
  return parts.join(' ');
}

/**
 * Renders the laid-out graph as text, one line per commit plus a connector line per row band,
 * in the spirit of `git log --graph`; used for golden tests and debugging.
 *
 * Commit lines show `*` at the commit's lane, `|` for lines passing through, the abbreviated
 * OID, the subject and the labels (`HEAD -> main + origin/main, tag: v1`). Connector lines show
 * `|` for straight segments and `\` / `/` (with `_` for multi-column moves) for diagonals. A
 * last line of `:` marks lines continuing to commits that are not loaded.
 *
 * Addition to the plan's signature: `synthetic` rows are drawn too, WIP rows (`+`) above the
 * graph in their HEAD commit's lane and stash rows (`s`) right below their base commit.
 */
export function renderAscii(
  store: GraphStoreView,
  rows: LaneRows,
  labels?: Map<Oid, readonly RowLabel[]>,
  synthetic?: readonly SyntheticRow[],
): string {
  const n = Math.min(rows.lane.length, store.length);
  const out: string[] = [];
  const stashesByRow = new Map<number, string[]>();
  for (const s of synthetic ?? []) {
    if (s.kind === 'wip') {
      const parentRow = s.parent === undefined ? -1 : store.indexOf(s.parent);
      const col = parentRow >= 0 && parentRow < n ? u16(rows.lane, parentRow) : 0;
      const line: string[] = [];
      put(line, 2 * col, '+');
      out.push(`${finish(line)}  ${wipText(s)}`);
    } else {
      const baseRow = store.indexOf(s.parent);
      const text = `stash@{${s.index}}: ${s.message}`;
      if (baseRow < 0 || baseRow >= n) {
        out.push(`s  ${text} (base not loaded)`);
        continue;
      }
      const list = stashesByRow.get(baseRow);
      if (list === undefined) stashesByRow.set(baseRow, [text]);
      else list.push(text);
    }
  }
  for (let r = 0; r < n; r += 1) {
    const line: string[] = [];
    for (const e of edgesOf(rows, r - 1)) if (e.toRow !== r) put(line, 2 * e.toLane, '|');
    const col = u16(rows.lane, r);
    put(line, 2 * col, '*');
    const oid = store.oidAt(r);
    const names = (labels?.get(oid) ?? []).map(labelText);
    const suffix = names.length > 0 ? ` (${names.join(', ')})` : '';
    out.push(`${finish(line)}  ${oid.slice(0, 7)} ${store.subjectAt(r)}${suffix}`.trimEnd());
    const edges = edgesOf(rows, r);
    for (const text of stashesByRow.get(r) ?? []) {
      const s: string[] = [];
      for (const e of edges) put(s, 2 * e.fromLane, '|');
      put(s, 2 * col + 1, 's');
      out.push(`${finish(s)}  ${text}`);
    }
    if (edges.length > 0) out.push(connector(edges));
    if (r === n - 1) {
      const tail: string[] = [];
      for (const e of edges) {
        // Unloaded targets (UNLOADED_ROW) and rows past the rendered ones both continue below.
        if (e.toRow >= n) put(tail, 2 * e.toLane, ':');
      }
      if (tail.length > 0) out.push(finish(tail));
    }
  }
  return `${out.join('\n')}\n`;
}
